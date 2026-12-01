//! Optional low-latency video. The original RDP channel continues to own input and login.
use anyhow::{ensure, Context, Result};
use simba_presenter::Frame;
use simba_transport::{client::Connection, media};
use std::{
    process::Stdio,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    task::JoinHandle,
};

#[derive(Default)]
struct View {
    frame: Mutex<Option<Frame>>,
    status: Mutex<Option<String>>,
}
pub struct Receiver {
    state: Arc<View>,
    worker: JoinHandle<()>,
}

impl Receiver {
    pub async fn start(connection: Connection, ticket: &str) -> Result<Self> {
        let mut channel = media::subscribe(&connection, ticket).await?;
        let (width, height) = (channel.width, channel.height);
        let mut gst = Command::new("gst-launch-1.0");
        gst.args([
            "-q",
            "fdsrc",
            "fd=0",
            "!",
            "application/x-rtp-stream",
            "!",
            "rtpstreamdepay",
            "!",
            "application/x-rtp,media=video,encoding-name=H264,payload=96,clock-rate=90000",
            "!",
            "rtpjitterbuffer",
            "latency=20",
            "drop-on-latency=true",
            "!",
            "rtph264depay",
            "wait-for-keyframe=true",
            "!",
            "h264parse",
            "!",
            "decodebin",
            "!",
            "queue",
            "leaky=downstream",
            "max-size-buffers=1",
            "!",
            "videoconvert",
            "!",
            &format!("video/x-raw,format=RGBA,width={width},height={height}"),
            "!",
            "fdsink",
            "fd=1",
            "sync=false",
        ]);
        let mut child = gst
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context(
                "start native GStreamer decoder; install GStreamer tools, RTP and H.264 codecs",
            )?;
        let mut input = child.stdin.take().context("missing decoder input")?;
        let mut frames = child.stdout.take().context("missing decoder output")?;
        let state = Arc::new(View::default());
        let shared = state.clone();
        let worker = tokio::spawn(async move {
            let write = async {
                loop {
                    let packet = channel.next_packet().await?;
                    ensure!(packet.len() <= media::MAX_PACKET, "oversized RTP packet");
                    input.write_u16(packet.len() as u16).await?;
                    input.write_all(&packet).await?;
                }
                #[allow(unreachable_code)]
                Ok::<(), anyhow::Error>(())
            };
            let read = async {
                loop {
                    let mut rgba = vec![0; (width * height * 4) as usize];
                    frames
                        .read_exact(&mut rgba)
                        .await
                        .context("H.264 decoder ended")?;
                    *shared.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(Frame {
                        width,
                        height,
                        rgba,
                    });
                }
                #[allow(unreachable_code)]
                Ok::<(), anyhow::Error>(())
            };
            let end = tokio::select! {
                result = write => result,
                result = read => result,
                result = child.wait() => result.map_err(anyhow::Error::from).and_then(|exit| { ensure!(exit.success(),"video decoder exited with {exit}"); Ok(()) }),
            };
            let reason = end
                .err()
                .map(|e| format!("{e:#}"))
                .unwrap_or_else(|| "Video ended".into());
            *shared.status.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason);
        });
        Ok(Self { state, worker })
    }
    pub fn latest_frame(&self) -> Option<Frame> {
        self.state.frame.lock().ok()?.take()
    }
    pub fn status(&self) -> Option<String> {
        self.state.status.lock().ok()?.clone()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.worker.abort();
    }
}
