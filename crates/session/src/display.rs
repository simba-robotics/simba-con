//! Session-scoped display switching. Commands are constructed from validated
//! identifiers because swaymsg parses its arguments as compositor IPC syntax.
use serde_json::Value;
use std::{env, fmt, process::Command, str::FromStr, thread, time::Duration};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl FromStr for Size {
    type Err = String;
    fn from_str(s: &str) -> Result<Size> {
        let (w, h) = s.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
        let (width, height) = (
            w.parse().map_err(|_| "invalid width")?,
            h.parse().map_err(|_| "invalid height")?,
        );
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return Err("mode outside 1..16384 pixels".into());
        }
        Ok(Self { width, height })
    }
}
impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mode {
    size: Size,
    mhz: u32,
}
#[derive(Clone, Debug)]
struct Output {
    name: String,
    current: Option<Mode>,
    pos: (i32, i32),
    available: Vec<Mode>,
    scale: Option<String>,
    transform: Option<String>,
}
impl Output {
    fn choose(&self, size: Size, virtual_sway: bool) -> Result<Mode> {
        self.available
            .iter()
            .filter(|m| m.size == size)
            .min_by_key(|m| m.mhz.abs_diff(60_000))
            .cloned()
            .or_else(|| virtual_sway.then_some(Mode { size, mhz: 60_000 }))
            .ok_or_else(|| {
                format!(
                    "{} does not advertise {size}; list available modes first",
                    self.name
                )
            })
    }
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
fn run(tool: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(tool)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("{tool}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{tool} {}: {} {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim(),
            String::from_utf8_lossy(&out.stdout).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}
fn sway_command(args: &[&str]) -> Result<()> {
    let reply = run("swaymsg", args)?;
    let statuses: Value =
        serde_json::from_str(&reply).map_err(|e| format!("invalid sway reply: {e}"))?;
    let statuses = statuses.as_array().ok_or("expected sway command reply")?;
    if !statuses.is_empty() && statuses.iter().all(|v| v["success"] == true) {
        Ok(())
    } else {
        Err(format!("sway command failed: {reply}"))
    }
}

fn sway_mode(v: &Value) -> Option<Mode> {
    Some(Mode {
        size: Size {
            width: v["width"].as_u64()?.try_into().ok()?,
            height: v["height"].as_u64()?.try_into().ok()?,
        },
        mhz: v["refresh"].as_u64()?.try_into().ok()?,
    })
}
fn sway_outputs(json: &str) -> Result<Vec<Output>> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("invalid sway outputs: {e}"))?;
    v.as_array()
        .ok_or("expected sway output list")?
        .iter()
        .map(|item| {
            let name = item["name"]
                .as_str()
                .ok_or("missing output name")?
                .to_owned();
            let active = item["active"].as_bool().ok_or("missing active flag")?;
            let current = if active {
                Some(sway_mode(&item["current_mode"]).ok_or("missing active mode")?)
            } else {
                None
            };
            Ok(Output {
                name,
                current,
                pos: (
                    item["rect"]["x"].as_i64().unwrap_or_default() as i32,
                    item["rect"]["y"].as_i64().unwrap_or_default() as i32,
                ),
                scale: item["scale"]
                    .as_f64()
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .map(|n| n.to_string()),
                transform: item["transform"]
                    .as_str()
                    .filter(|v| {
                        matches!(
                            *v,
                            "normal"
                                | "90"
                                | "180"
                                | "270"
                                | "flipped"
                                | "flipped-90"
                                | "flipped-180"
                                | "flipped-270"
                        )
                    })
                    .map(str::to_owned),
                available: item["modes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(sway_mode)
                    .collect(),
            })
        })
        .collect()
}

fn geometry(s: &str) -> Option<(i32, i32)> {
    let i = s.find(['+', '-'])?;
    s[..i].parse::<Size>().ok()?;
    let j = s[i + 1..].find(['+', '-'])? + i + 1;
    Some((s[i..j].parse().ok()?, s[j..].parse().ok()?))
}
fn randr_outputs(report: &str) -> Result<Vec<Output>> {
    let mut outputs: Vec<Output> = Vec::new();
    let mut reading = false;
    for line in report.lines() {
        let mut parts = line.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        if !line.starts_with(char::is_whitespace) {
            reading = parts.next() == Some("connected");
            if reading {
                let pos = parts.find_map(geometry).unwrap_or((0, 0));
                outputs.push(Output {
                    name: first.into(),
                    current: None,
                    pos,
                    available: vec![],
                    scale: None,
                    transform: None,
                });
            }
        } else if reading {
            let Ok(size) = first.parse::<Size>() else {
                continue;
            };
            let output = outputs.last_mut().expect("connected output");
            for entry in parts {
                let Ok(hz) = entry.trim_end_matches(['+', '*']).parse::<f64>() else {
                    continue;
                };
                if !hz.is_finite() || !(0.0..=1000.0).contains(&hz) {
                    continue;
                }
                let mode = Mode {
                    size,
                    mhz: (hz * 1000.0).round() as u32,
                };
                if entry.contains('*') {
                    output.current = Some(mode.clone());
                }
                output.available.push(mode);
            }
        }
    }
    Ok(outputs)
}

trait Controller {
    fn list(&self) -> Result<Vec<Output>>;
    fn configure(&self, output: &Output, mode: Option<&Mode>, pos: (i32, i32)) -> Result<()>;
    fn virtual_mode(&self, _name: &str) -> bool {
        false
    }
    fn observed(&self, name: &str, expected: Option<&Mode>) -> Result<()> {
        for i in 0..10 {
            let outputs = self.list()?;
            let output = outputs
                .iter()
                .find(|o| o.name == name)
                .ok_or_else(|| format!("output {name} disappeared"))?;
            if output.current.as_ref().map(|m| m.size) == expected.map(|m| m.size) {
                return Ok(());
            }
            if i < 9 {
                thread::sleep(Duration::from_millis(60));
            }
        }
        Err(format!(
            "compositor did not confirm requested mode on {name}"
        ))
    }
}

#[derive(Clone, Copy)]
enum Backend {
    Sway,
    X11,
}
impl Backend {
    fn detect() -> Result<Self> {
        if env::var_os("SWAYSOCK").is_some() {
            Ok(Self::Sway)
        } else if env::var_os("WAYLAND_DISPLAY").is_some()
            || env::var("XDG_SESSION_TYPE").unwrap_or_default() == "wayland"
        {
            Err("this Wayland compositor has no hot-switch adapter; use the desktop display settings".into())
        } else if env::var_os("DISPLAY").is_some() {
            Ok(Self::X11)
        } else {
            Err("run inside the target Xorg or Sway desktop session".into())
        }
    }
}
impl Controller for Backend {
    fn list(&self) -> Result<Vec<Output>> {
        match self {
            Self::X11 => randr_outputs(&run("xrandr", &["--query"])?),
            Self::Sway => sway_outputs(&run("swaymsg", &["-r", "-t", "get_outputs"])?),
        }
    }
    fn virtual_mode(&self, name: &str) -> bool {
        matches!(self, Self::Sway) && name.starts_with("HEADLESS-")
    }
    fn configure(&self, output: &Output, mode: Option<&Mode>, pos: (i32, i32)) -> Result<()> {
        let name = output.name.as_str();
        if !valid_name(name) {
            return Err("unsupported output name".into());
        }
        match (self, mode) {
            (Self::Sway, None) => sway_command(&["-r", "output", name, "disable"]),
            (Self::X11, None) => run("xrandr", &["--output", name, "--off"]).map(drop),
            (Self::Sway, Some(m)) => {
                let mode = format!("{}@{:.3}Hz", m.size, m.mhz as f64 / 1000.0);
                let (x, y) = (pos.0.to_string(), pos.1.to_string());
                let mut args = vec!["-r", "--", "output", name, "enable", "mode"];
                if self.virtual_mode(name) {
                    args.push("--custom");
                }
                args.extend([mode.as_str(), "position", x.as_str(), y.as_str()]);
                if let Some(scale) = output.scale.as_deref() {
                    args.extend(["scale", scale]);
                }
                if let Some(transform) = output.transform.as_deref() {
                    args.extend(["transform", transform]);
                }
                sway_command(&args)
            }
            (Self::X11, Some(m)) => {
                let size = m.size.to_string();
                let position = format!("{}x{}", pos.0, pos.1);
                let rate = format!("{:.3}", m.mhz as f64 / 1000.0);
                let mut args = vec!["--output", name, "--mode", &size, "--pos", &position];
                // Xvfb and some virtual outputs report an unspecified refresh.
                if m.mhz != 0 {
                    args.extend(["--rate", rate.as_str()]);
                }
                run("xrandr", &args).map(drop)
            }
        }
    }
}

fn find<'a>(outputs: &'a [Output], name: &str) -> Result<&'a Output> {
    if !valid_name(name) {
        return Err("invalid output identifier".into());
    }
    outputs
        .iter()
        .find(|o| o.name == name)
        .ok_or_else(|| format!("unknown connected output {name}"))
}
fn set(
    controller: &dyn Controller,
    output: &Output,
    mode: Option<&Mode>,
    pos: (i32, i32),
) -> Result<()> {
    controller.configure(output, mode, pos)?;
    controller.observed(&output.name, mode)
}

fn apply(controller: &dyn Controller, source: Option<&str>, dest: &str, size: Size) -> Result<()> {
    let list = controller.list()?;
    let target = find(&list, dest)?;
    let old = source.map(|s| find(&list, s)).transpose()?;
    if let Some(old) = old {
        if old.name == dest || old.current.is_none() {
            return Err("source must be active and distinct from destination".into());
        }
    }
    let mode = target.choose(size, controller.virtual_mode(dest))?;
    let position = old.map_or(target.pos, |o| o.pos);
    if let Err(e) = set(controller, target, Some(&mode), position) {
        let rollback = set(controller, target, target.current.as_ref(), target.pos);
        return Err(format!("{e}; restoring destination: {rollback:?}"));
    }
    if let Some(old) = old {
        if let Err(e) = set(controller, old, None, old.pos) {
            // Keep the newly enabled display usable if restoring the source fails.
            set(controller, old, old.current.as_ref(), old.pos)
                .map_err(|r| format!("{e}; could not restore source: {r}; destination retained"))?;
            let rollback = set(controller, target, target.current.as_ref(), target.pos);
            return Err(format!("{e}; restoring destination: {rollback:?}"));
        }
    }
    Ok(())
}

fn describe(output: &Output) -> String {
    let mut sizes: Vec<_> = output
        .available
        .iter()
        .map(|m| m.size.to_string())
        .collect();
    sizes.sort();
    sizes.dedup();
    let current = output
        .current
        .as_ref()
        .map_or_else(|| "inactive".into(), |m| m.size.to_string());
    format!("{}  {}  modes {}", output.name, current, sizes.join(", "))
}

fn lock_switch() -> Result<std::fs::File> {
    let directory = if let Some(path) = env::var_os("XDG_RUNTIME_DIR") {
        std::path::PathBuf::from(path)
    } else {
        let home = env::var_os("HOME").ok_or("session runtime directory unavailable")?;
        std::path::PathBuf::from(home).join(".cache")
    };
    let directory = directory.join("simba-session");
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("display.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|e| format!("display controller busy or unavailable: {e}"))?;
    Ok(file)
}

pub fn dispatch(args: &[String]) -> Result<String> {
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let compositor = desktops.split(':').find_map(|name| {
        if name.eq_ignore_ascii_case("GNOME") {
            Some(include_str!("../setup/mutter.py"))
        } else if name.eq_ignore_ascii_case("KDE") {
            Some(include_str!("../setup/kscreen.py"))
        } else {
            None
        }
    });
    let wayland = match env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("wayland") => true,
        Ok("x11") => false,
        _ => env::var_os("WAYLAND_DISPLAY").is_some(),
    };
    if let Some(script) = compositor.filter(|_| wayland && env::var_os("SWAYSOCK").is_none()) {
        let _guard = if matches!(args, [s] if s == "list") {
            None
        } else {
            Some(lock_switch()?)
        };
        let mut python = vec!["-I", "-c", script];
        python.extend(args.iter().map(String::as_str));
        return run("/usr/bin/python3", &python);
    }
    let backend = Backend::detect()?;
    if matches!(args, [op] if op == "list") {
        return Ok(backend
            .list()?
            .iter()
            .map(describe)
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let _guard = lock_switch()?;
    match args {
        [op] if op == "create" && matches!(backend, Backend::Sway) => {
            let before = backend.list()?;
            sway_command(&["-r", "create_output"])?;
            let after = backend.list()?;
            let added: Vec<_> = after.iter()
                .filter(|o| !before.iter().any(|old| old.name == o.name))
                .map(|o| o.name.as_str())
                .collect();
            if added.is_empty() {
                Err("compositor accepted creation but reported no new output".into())
            } else {
                Ok(added.join("\n"))
            }
        }
        [op, dest, size] if op == "fixed" => {
            apply(&backend, None, dest, size.parse()?)?;
            Ok(format!("{dest} {size}"))
        }
        [op, source, dest, size] if op == "switch" => {
            apply(&backend, Some(source), dest, size.parse()?)?;
            Ok(format!("{source} → {dest} {size}"))
        }
        _ => Err("display commands: list | create (Sway) | fixed OUTPUT WIDTHxHEIGHT | switch FROM TO WIDTHxHEIGHT".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn outputs() -> Vec<Output> {
        randr_outputs("Screen 0: minimum 8 x 8\nDP-1 connected primary 1920x1080+1920+0 (normal left inverted right x axis y axis)\n   1920x1080  60.00*+ 59.94\nVIRTUAL-1 connected (normal)\n   1280x720  59.94+\nDP-4 disconnected\n   800x600  60.00\n").unwrap()
    }

    struct Fake {
        state: RefCell<Vec<Output>>,
        calls: RefCell<Vec<String>>,
        fail_after_disabling: bool,
    }
    impl Controller for Fake {
        fn list(&self) -> Result<Vec<Output>> {
            Ok(self.state.borrow().clone())
        }
        fn configure(&self, output: &Output, mode: Option<&Mode>, pos: (i32, i32)) -> Result<()> {
            let name = output.name.as_str();
            self.calls
                .borrow_mut()
                .push(format!("{name}:{}", mode.is_some()));
            let mut all = self.state.borrow_mut();
            let out = all.iter_mut().find(|o| o.name == name).unwrap();
            out.current = mode.cloned();
            out.pos = pos;
            if self.fail_after_disabling && name == "DP-1" && mode.is_none() {
                Err("simulated partial modeset".into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn switches_only_after_enabling_destination_and_rolls_back_partial_failure() {
        let backend = Fake {
            state: RefCell::new(outputs()),
            calls: Default::default(),
            fail_after_disabling: true,
        };
        assert!(apply(
            &backend,
            Some("DP-1"),
            "VIRTUAL-1",
            "1280x720".parse().unwrap()
        )
        .is_err());
        assert_eq!(
            *backend.calls.borrow(),
            [
                "VIRTUAL-1:true",
                "DP-1:false",
                "DP-1:true",
                "VIRTUAL-1:false"
            ]
        );
        let old = backend.list().unwrap();
        assert!(old[0].current.is_some() && old[1].current.is_none());
        assert_eq!(old[0].pos, (1920, 0));
    }
    #[test]
    fn fixed_and_switch_verify_mode_on_server_output() {
        let backend = Fake {
            state: RefCell::new(outputs()),
            calls: Default::default(),
            fail_after_disabling: false,
        };
        apply(
            &backend,
            Some("DP-1"),
            "VIRTUAL-1",
            "1280x720".parse().unwrap(),
        )
        .unwrap();
        let state = backend.list().unwrap();
        assert!(state[0].current.is_none());
        assert_eq!(state[1].current.as_ref().unwrap().mhz, 59940);
        assert_eq!(state[1].pos, (1920, 0));
        assert!(apply(&backend, None, "VIRTUAL-1", "999x888".parse().unwrap()).is_err());
    }
    #[test]
    fn parses_sway_modes_and_refuses_output_command_syntax() {
        let state=sway_outputs(r#"[{"name":"HEADLESS-2","active":true,"current_mode":{"width":1280,"height":720,"refresh":60000},"rect":{"x":-1280,"y":0},"modes":[]}]"#).unwrap();
        assert_eq!(
            state[0].current.as_ref().unwrap().size.to_string(),
            "1280x720"
        );
        assert_eq!(state[0].pos, (-1280, 0));
        for name in ["-r", "*", "DP-1;reload", "x,evil", ""] {
            assert!(find(&state, name).is_err());
        }
        assert!("0x720".parse::<Size>().is_err());
    }
}
