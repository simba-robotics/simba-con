#![cfg(target_os = "linux")]
use anyhow::Result;
use simba_media::Receiver;
use simba_transport::{client::connect_with_state, identity::ServerIdentity, server};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
#[ignore = "requires GStreamer RTP, H.264 tools and plugins"]
async fn real_h264_over_authenticated_quic() -> Result<()> {
    // Optional sustained decode run at a known source rate, in addition to the short smoke test.
    let bench = std::env::var("SIMBA_MEDIA_BENCH_SECONDS")
        .ok()
        .map(|v| v.parse::<u64>())
        .transpose()?;
    if let Some(seconds) = bench {
        anyhow::ensure!(
            (5..=300).contains(&seconds),
            "choose a benchmark duration of 5..300 s"
        );
    }
    let (w, h, fps) = if bench.is_some() {
        (1920u32, 1080u32, 60u32)
    } else {
        (320, 240, 15)
    };
    let state = tempfile::tempdir()?;
    let id = ServerIdentity::load(state.path())?;
    let gateway = server::listen("127.0.0.1:0".parse()?, &id)?;
    let addr = gateway.local_addr()?;
    let serving = tokio::spawn(server::run(
        gateway.clone(),
        "127.0.0.1:3389".parse()?,
        Arc::new(|_, _, _| Ok(true)),
    ));
    // portal_fixture.py provides a private D-Bus chooser and PipeWire instance in this mode.
    let source = if std::env::var_os("SIMBA_TEST_WAYLAND_PORTAL").is_some() {
        "auto"
    } else {
        "test"
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_simba-media"))
        .args([
            "share",
            "--source",
            source,
            "--width",
            &w.to_string(),
            "--height",
            &h.to_string(),
            "--fps",
            &fps.to_string(),
            "--encoder",
            "x264",
        ])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut ticket = String::new();
    timeout(
        Duration::from_secs(12),
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut ticket),
    )
    .await??;
    let conn = connect_with_state(addr, Some(&id.fingerprint()), state.path()).await?;
    assert!(Receiver::start(conn.clone(), &ticket).await.is_err());
    conn.authorize().await?;
    assert!(Receiver::start(conn.clone(), &"aa".repeat(32))
        .await
        .is_err());
    let video = Receiver::start(conn.clone(), ticket.trim()).await?;
    timeout(Duration::from_secs(12), async {
        loop {
            if let Some(f) = video.latest_frame() {
                assert_eq!((f.width, f.height), (w, h));
                assert_eq!(f.rgba.len(), (w * h * 4) as usize);
                assert!(f.rgba.windows(2).any(|p| p[0] != p[1]));
                break;
            }
            assert!(video.status().is_none(), "decoder: {:?}", video.status());
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await?;
    if let Some(seconds) = bench {
        let start = std::time::Instant::now();
        let mut frames = 0;
        let mut poll = tokio::time::interval(Duration::from_millis(2));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        while start.elapsed() < Duration::from_secs(seconds) {
            poll.tick().await;
            if video.latest_frame().is_some() {
                frames += 1;
            }
            assert!(video.status().is_none(), "decoder: {:?}", video.status());
        }
        let elapsed = start.elapsed().as_secs_f64();
        println!("loopback x264 {w}x{h} source {fps} fps, {frames} decoded frames in {elapsed:.3}s, {:.2} decoded fps", f64::from(frames)/elapsed);
        assert!(frames > 0, "no decoded frames during the measurement");
    }
    assert!(Receiver::start(conn.clone(), ticket.trim()).await.is_err());
    drop(video);
    timeout(Duration::from_secs(5), child.wait()).await??;
    assert!(Receiver::start(conn, ticket.trim()).await.is_err());
    gateway.close(0u32.into(), b"done");
    serving.await??;
    Ok(())
}
