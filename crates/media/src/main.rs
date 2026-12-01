//! Capture only the graphical session of the user who launched this program.
#[cfg(target_os = "linux")]
mod linux {
    use anyhow::{bail, ensure, Context, Result};
    use clap::{Parser, Subcommand, ValueEnum};
    use simba_transport::media::{valid_size, Source};
    use std::{io::Write, process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        process::{Child, ChildStdin, ChildStdout, Command},
        time::timeout,
    };

    #[derive(Parser)]
    #[command(
        version,
        about = "Share an H.264 stream from your logged-in desktop session"
    )]
    struct Args {
        #[command(subcommand)]
        command: Action,
    }
    #[derive(Subcommand)]
    enum Action {
        Share(Capture),
    }
    #[derive(Clone, Copy, ValueEnum)]
    enum Input {
        Auto,
        Portal,
        X11,
        Pipewire,
        Test,
    }
    #[derive(clap::Args)]
    struct Capture {
        /// Auto uses the system screen chooser on Wayland and X11 capture on Xorg.
        #[arg(long, value_enum, default_value = "auto")]
        source: Input,
        /// Node for an explicitly pre-authorized PipeWire connection.
        #[arg(long)]
        node: Option<u32>,
        #[arg(long, default_value_t = 1280)]
        width: u32,
        #[arg(long, default_value_t = 720)]
        height: u32,
        #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u32).range(1..=120))]
        fps: u32,
        /// Target rate in kilobits/second.
        #[arg(long,default_value_t=6000,value_parser=clap::value_parser!(u32).range(256..=100000))]
        bitrate: u32,
        #[arg(long, value_enum, default_value = "auto")]
        encoder: Encoder,
    }
    #[derive(Clone, Copy, ValueEnum, Debug)]
    enum Encoder {
        Auto,
        Va,
        Rockchip,
        Jetson,
        X264,
        Openh264,
    }

    impl Capture {
        fn pipeline(&self, encoder: Encoder, probe: bool) -> Result<Vec<String>> {
            let mut args = vec!["-q".to_owned()];
            if probe {
                args.extend(["videotestsrc".into(), "num-buffers=2".into()]);
            } else {
                match self.source {
                    Input::Auto => bail!("unresolved capture source"),
                    Input::Portal => {
                        args.extend(["pipewiresrc", "do-timestamp=true"].map(str::to_owned))
                    }
                    Input::Test => args.extend([
                        "videotestsrc".into(),
                        "is-live=true".into(),
                        "pattern=ball".into(),
                    ]),
                    Input::X11 => {
                        ensure!(
                            std::env::var_os("DISPLAY").is_some(),
                            "run in the X11 desktop to capture"
                        );
                        args.extend([
                            "ximagesrc".into(),
                            "use-damage=true".into(),
                            "show-pointer=true".into(),
                        ]);
                    }
                    Input::Pipewire => {
                        let node = self
                            .node
                            .context("--node is required for a PipeWire source")?;
                        args.extend([
                            "pipewiresrc".into(),
                            format!("path={node}"),
                            "do-timestamp=true".into(),
                        ]);
                    }
                }
            }
            args.extend(
                [
                    "!",
                    "queue",
                    "max-size-buffers=1",
                    "leaky=downstream",
                    "!",
                    "videorate",
                    "drop-only=true",
                    "!",
                    "videoscale",
                    "!",
                    "videoconvert",
                    "!",
                ]
                .map(str::to_owned),
            );
            args.push(format!(
                "video/x-raw,width={},height={},framerate={}/1",
                self.width, self.height, self.fps
            ));
            args.push("!".into());
            let rate = self.bitrate;
            let gop = self.fps;
            let props: Vec<String> = match encoder {
                Encoder::Va => vec![
                    "vah264enc".into(),
                    format!("bitrate={rate}"),
                    format!("key-int-max={gop}"),
                    "b-frames=0".into(),
                ],
                Encoder::Rockchip => vec![
                    "mpph264enc".into(),
                    format!("bps={}", rate * 1000),
                    format!("gop={gop}"),
                ],
                Encoder::Jetson => vec![
                    "nvvidconv".into(),
                    "!".into(),
                    "video/x-raw(memory:NVMM),format=NV12".into(),
                    "!".into(),
                    "nvv4l2h264enc".into(),
                    format!("bitrate={}", rate * 1000),
                    format!("iframeinterval={gop}"),
                    "insert-sps-pps=true".into(),
                ],
                Encoder::X264 => vec![
                    "x264enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
                    format!("bitrate={rate}"),
                    format!("key-int-max={gop}"),
                ],
                Encoder::Openh264 => vec![
                    "openh264enc".into(),
                    format!("bitrate={}", rate * 1000),
                    format!("gop-size={gop}"),
                ],
                Encoder::Auto => unreachable!(),
            };
            args.extend(props);
            args.extend(
                [
                    "!",
                    "h264parse",
                    "!",
                    "rtph264pay",
                    "pt=96",
                    "mtu=1040",
                    "config-interval=-1",
                    "!",
                    "rtpstreampay",
                    "!",
                ]
                .map(str::to_owned),
            );
            if probe {
                args.push("fakesink".into());
            } else {
                args.extend(["fdsink", "fd=1", "sync=false"].map(str::to_owned));
            }
            Ok(args)
        }
        async fn select(&self) -> Result<Encoder> {
            let candidates = match self.encoder {
                Encoder::Auto => vec![
                    Encoder::Va,
                    Encoder::Rockchip,
                    Encoder::Jetson,
                    Encoder::X264,
                    Encoder::Openh264,
                ],
                other => vec![other],
            };
            for encoder in candidates {
                let child = Command::new("gst-launch-1.0")
                    .args(self.pipeline(encoder, true)?)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .context("install GStreamer tools and the appropriate H.264 encoding plugin")?;
                if matches!(timeout(Duration::from_secs(5), child.wait_with_output()).await,Ok(Ok(output)) if output.status.success())
                {
                    return Ok(encoder);
                }
            }
            bail!("no encoder completed a trial at the requested resolution and frame rate")
        }
    }
    fn resolve_source(
        requested: Input,
        session: Option<&str>,
        wayland: bool,
        display: bool,
    ) -> Result<Input> {
        if !matches!(requested, Input::Auto) {
            return Ok(requested);
        }
        match session {
            Some("wayland") => Ok(Input::Portal),
            Some("x11") if display => Ok(Input::X11),
            _ if wayland => Ok(Input::Portal),
            _ if display => Ok(Input::X11),
            _ => bail!("run inside a Wayland or X11 desktop session, or select an explicit source"),
        }
    }

    struct CaptureProcess {
        child: Child,
        stream: ChildStdout,
        portal_control: Option<ChildStdin>,
    }

    async fn stop_capture(child: &mut Child, control: Option<ChildStdin>) {
        // Closing the control pipe releases the portal's session before reaping
        // the helper. Ordinary gst-launch captures have no control pipe.
        if let Some(control) = control {
            drop(control);
            if timeout(Duration::from_secs(2), child.wait()).await.is_ok() {
                return;
            }
        }
        let _ = child.kill().await;
    }

    async fn prepare_portal(args: &[String]) -> Result<CaptureProcess> {
        const READY: &[u8] = b"SIMBA-PORTAL-READY\n";
        let mut child = Command::new("python3")
            .arg("-c")
            .arg(include_str!("portal.py"))
            .args(&args[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context(
                "start the Wayland portal helper (requires python3-gi and GStreamer introspection)",
            )?;
        let mut stream = child.stdout.take().context("portal output unavailable")?;
        // Child::wait closes its built-in stdin even when a select! branch loses.
        // Own the control pipe separately throughout the grant and streaming phases.
        let portal_control = child.stdin.take();
        let mut marker = [0; READY.len()];
        let ready = tokio::select! {
            result=timeout(Duration::from_secs(180),stream.read_exact(&mut marker))=>
                result.context("Wayland screen chooser timed out")
                    .and_then(|r|r.context("screen selection canceled or unavailable; check the desktop portal and GStreamer"))
                    .map(|_|()),
            _=tokio::signal::ctrl_c()=>Err(anyhow::anyhow!("screen selection interrupted")),
        };
        if let Err(error) = ready {
            stop_capture(&mut child, portal_control).await;
            return Err(error);
        }
        ensure!(marker == READY, "unexpected Wayland portal helper response");
        Ok(CaptureProcess {
            child,
            stream,
            portal_control,
        })
    }

    pub async fn run() -> Result<()> {
        let Action::Share(mut options) = Args::parse().command;
        ensure!(
            valid_size(options.width, options.height),
            "use even dimensions within 4096×4096 and 8.8 megapixels"
        );
        options.source = resolve_source(
            options.source,
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var_os("WAYLAND_DISPLAY").is_some(),
            std::env::var_os("DISPLAY").is_some(),
        )?;
        ensure!(
            options.node.is_none() || matches!(options.source, Input::Pipewire),
            "--node requires --source pipewire"
        );
        let encoder = options.select().await?;
        let args = options.pipeline(encoder, false)?;
        let mut portal = if matches!(options.source, Input::Portal) {
            Some(prepare_portal(&args).await?)
        } else {
            None
        };
        let grant = Source::bind()?;
        println!("{}", grant.ticket());
        std::io::stdout().flush()?;
        eprintln!("Paste the one-use ticket into the authenticated desktop's video control. Encoder {encoder:?}, {}x{} at {} fps.",options.width,options.height,options.fps);
        let accept = timeout(
            Duration::from_secs(120),
            grant.accept(options.width, options.height),
        );
        let socket = if let Some(live) = portal.as_mut() {
            let result = tokio::select! {
                result = accept => result.context("video grant expired").and_then(|s|s).map(Some),
                status = live.child.wait() => Err(anyhow::anyhow!("Wayland capture closed before the ticket was used: {}",status?)),
                _ = tokio::signal::ctrl_c() => Ok(None),
            };
            match result {
                Ok(Some(socket)) => socket,
                other => {
                    stop_capture(&mut live.child, live.portal_control.take()).await;
                    return other.map(|_| ());
                }
            }
        } else {
            accept.await.context("video grant expired")??
        };
        let CaptureProcess {
            mut child,
            mut stream,
            portal_control,
        } = if let Some(mut live) = portal {
            // Keep this pipe open. Its EOF also closes a portal when the Rust parent exits.
            live.portal_control
                .as_mut()
                .context("portal control unavailable")?
                .write_all(b"START\n")
                .await?;
            live
        } else {
            let mut child = Command::new("gst-launch-1.0")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            let stream = child.stdout.take().context("encoder has no output")?;
            CaptureProcess {
                child,
                stream,
                portal_control: None,
            }
        };
        let (mut control, mut outbound) = socket.into_split();
        let mut closed = [0; 1];
        let copied = tokio::select! {
            result = tokio::io::copy(&mut stream,&mut outbound) => Some(result),
            _ = tokio::io::AsyncReadExt::read(&mut control, &mut closed) => None,
            _ = tokio::signal::ctrl_c() => None,
        };
        if let Some(copied) = copied {
            copied?;
            let result = child.wait().await?;
            ensure!(result.success(), "video capture exited with {result}");
        } else {
            stop_capture(&mut child, portal_control).await;
        }
        let _ = outbound.shutdown().await;
        Ok(())
    }
}
#[cfg(target_os = "linux")]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    linux::run().await
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("simba-media share requires a Linux desktop. Receive video in simba-client.");
}
