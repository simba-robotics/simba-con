//! Native FreeRDP renderer. GUI threads consume only the newest decoded frame.
//! A small platform SDK plugin isolates the FreeRDP 3 ABI from the Rust UI.
use anyhow::{bail, Context, Result};
use libloading::Library;
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void, CStr},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use zeroize::Zeroizing;

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct Event {
    kind: u16,
    a: u16,
    b: u16,
    c: u16,
}

#[derive(Default)]
struct State {
    frame: Mutex<Option<Frame>>,
    input: Mutex<VecDeque<Event>>,
    status: Mutex<Option<std::result::Result<(), String>>>,
    stopped: AtomicBool,
    local_clip: Mutex<Vec<u8>>,
    remote_clip: Mutex<Option<String>>,
}

pub struct Desktop {
    state: Arc<State>,
    worker: Option<std::thread::JoinHandle<()>>,
}
const ENTRY: &[u8] = b"simba_desktop_run_v2\0";
type Paint = extern "C" fn(*mut c_void, *const u8, u32, u32, u32);
type Poll = extern "C" fn(*mut c_void, *mut Event) -> c_int;
type ReadClip = extern "C" fn(*mut c_void, *mut u8, usize) -> usize;
type WriteClip = extern "C" fn(*mut c_void, *const u8, usize);
type Run = unsafe extern "C" fn(
    c_int,
    *mut *mut c_char,
    *mut c_void,
    Paint,
    Poll,
    ReadClip,
    WriteClip,
    *mut c_char,
    usize,
) -> c_int;

fn load_library() -> Result<Library> {
    let name = libloading::library_filename("simba_rdp_view");
    let mut paths = Vec::new();
    if let Some(custom) = std::env::var_os("SIMBA_PRESENTER_LIBRARY") {
        paths.push(PathBuf::from(custom));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(&name));
            #[cfg(target_os = "macos")]
            paths.push(dir.join("../Frameworks").join(&name));
        }
    }
    #[cfg(target_os = "linux")]
    paths.push(PathBuf::from("/usr/lib/simba-connect").join(&name));
    for path in paths {
        if path.is_absolute() && path.is_file() {
            // Only load the installed SDK helper or an explicit absolute override.
            let lib = unsafe { Library::new(&path) }
                .with_context(|| format!("load {}", path.display()))?;
            unsafe {
                lib.get::<Run>(ENTRY)?;
            }
            return Ok(lib);
        }
    }
    bail!("native FreeRDP presenter was not installed")
}

fn library() -> Result<&'static Library> {
    // FreeRDP and its codec plugins register process-global OpenSSL and WinPR callbacks.
    // Keep their code loaded until process exit, including after the last window closes.
    static LIB: OnceLock<Result<Library, String>> = OnceLock::new();
    LIB.get_or_init(|| load_library().map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
}
pub fn available() -> bool {
    library().is_ok()
}

// The SDK owns pixels until this synchronous callback returns. Validate all dimensions
// before building a Rust slice. Copy visible rows only (strides may include padding).
extern "C" fn paint(user: *mut c_void, pixels: *const u8, w: u32, h: u32, stride: u32) {
    if user.is_null()
        || pixels.is_null()
        || w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || stride < w * 4
        || stride > 65536
        || u64::from(stride) * u64::from(h) > 128 * 1024 * 1024
    {
        return;
    }
    let state = unsafe { &*user.cast::<State>() };
    let width = (w * 4) as usize;
    let raw = unsafe { std::slice::from_raw_parts(pixels, stride as usize * h as usize) };
    let mut guard = state.frame.lock().unwrap_or_else(|e| e.into_inner());
    let mut rgba = guard.take().map(|f| f.rgba).unwrap_or_default();
    rgba.clear();
    if stride as usize == width {
        rgba.extend_from_slice(raw);
    } else {
        for row in raw.chunks_exact(stride as usize) {
            rgba.extend_from_slice(&row[..width]);
        }
    }
    *guard = Some(Frame {
        width: w,
        height: h,
        rgba,
    });
}

extern "C" fn poll(user: *mut c_void, event: *mut Event) -> c_int {
    let state = unsafe { &*user.cast::<State>() };
    if state.stopped.load(Ordering::Acquire) {
        return -1;
    }
    if let Some(next) = state
        .input
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_front()
    {
        unsafe { event.write(next) };
        return 1;
    }
    0
}

extern "C" fn read_clip(user: *mut c_void, out: *mut u8, cap: usize) -> usize {
    let state = unsafe { &*user.cast::<State>() };
    let text = state.local_clip.lock().unwrap_or_else(|e| e.into_inner());
    if !out.is_null() && cap >= text.len() {
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), out, text.len());
        }
    }
    text.len()
}
extern "C" fn write_clip(user: *mut c_void, data: *const u8, size: usize) {
    if data.is_null() || size > 2_097_152 || !size.is_multiple_of(2) {
        return;
    }
    let state = unsafe { &*user.cast::<State>() };
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .take_while(|n| *n != 0)
        .collect();
    let value = String::from_utf16_lossy(&units).replace("\r\n", "\n");
    *state.remote_clip.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
}

impl Desktop {
    /// All arguments stay in process memory, including transient proxy credentials.
    pub fn start(args: Vec<String>) -> Result<Self> {
        let lib = library()?;
        let state = Arc::new(State::default());
        let shared = state.clone();
        let mut argv = Vec::new();
        for arg in std::iter::once(String::from("simba-rdp")).chain(args) {
            let mut bytes = Zeroizing::new(arg.into_bytes());
            if bytes.contains(&0) {
                bail!("invalid native viewer argument");
            }
            bytes.push(0);
            argv.push(bytes);
        }
        let worker = std::thread::Builder::new()
            .name("simba-rdp".into())
            .spawn(move || {
                let mut ptrs: Vec<*mut c_char> =
                    argv.iter_mut().map(|s| s.as_mut_ptr().cast()).collect();
                let argc = ptrs.len() as c_int;
                ptrs.push(std::ptr::null_mut());
                let mut error = [0 as c_char; 256];
                // The worker holds lib, arguments and shared state for the full C call.
                let result = unsafe {
                    let run = lib
                        .get::<Run>(ENTRY)
                        .expect("validated presenter entry point");
                    run(
                        argc,
                        ptrs.as_mut_ptr(),
                        Arc::as_ptr(&shared).cast_mut().cast(),
                        paint,
                        poll,
                        read_clip,
                        write_clip,
                        error.as_mut_ptr(),
                        error.len(),
                    )
                };
                let status = if result == 0 {
                    Ok(())
                } else {
                    let reason = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
                    Err(format!("FreeRDP: {reason}"))
                };
                *shared.status.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
            })?;
        Ok(Self {
            state,
            worker: Some(worker),
        })
    }

    pub fn latest_frame(&self) -> Option<Frame> {
        self.state.frame.lock().ok()?.take()
    }
    pub fn status(&self) -> Option<std::result::Result<(), String>> {
        self.state.status.lock().ok()?.clone()
    }
    pub fn take_clipboard(&self) -> Option<String> {
        self.take_clipboard_if(|_| true)
    }
    pub fn take_clipboard_if(&self, accept: impl FnOnce(&str) -> bool) -> Option<String> {
        self.state.remote_clip.lock().ok()?.take_if(|s| accept(s))
    }
    pub fn offer_clipboard(&self, text: &str) {
        if text.len() > 1_048_574 {
            return;
        }
        let canonical = text.replace("\r\n", "\n").replace('\n', "\r\n");
        let bytes: Vec<u8> = canonical
            .encode_utf16()
            .take_while(|v| *v != 0)
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        if bytes.len() > 2_097_152 {
            return;
        }
        let mut old = self
            .state
            .local_clip
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *old == bytes {
            return;
        }
        *old = bytes;
        drop(old);
        self.send(Event {
            kind: 4,
            a: 0,
            b: 0,
            c: 0,
        });
    }
    pub fn video_override(&self, active: bool) {
        self.send(Event {
            kind: 5,
            a: u16::from(active),
            b: 0,
            c: 0,
        });
    }
    fn send(&self, event: Event) {
        let mut events = self.state.input.lock().unwrap_or_else(|e| e.into_inner());
        if event.kind == 1 && event.c == 0x0800 {
            if let Some(last) = events.back_mut() {
                if last.kind == 1 && last.c == event.c {
                    *last = event;
                    return;
                }
            }
        }
        if events.len() >= 4096 {
            self.state.stopped.store(true, Ordering::Release);
        } else {
            events.push_back(event);
        }
    }
    pub fn pointer(&self, x: u16, y: u16, flags: u16) {
        self.send(Event {
            kind: 1,
            a: x,
            b: y,
            c: flags,
        });
    }
    pub fn key(&self, scancode: u16, extended: bool, down: bool) {
        self.send(Event {
            kind: 2,
            a: scancode,
            b: if extended { 0x0100 } else { 0 } | if down { 0 } else { 0x8000 },
            c: 0,
        });
    }
    pub fn text(&self, ch: char) {
        for &mut unit in ch.encode_utf16(&mut [0; 2]) {
            self.send(Event {
                kind: 3,
                a: unit,
                b: 0,
                c: 0,
            });
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.state.stopped.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
