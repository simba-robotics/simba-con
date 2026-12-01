#![cfg(target_os = "linux")]
use anyhow::{ensure, Context, Result};
use simba_transport::{
    client,
    display::{self, Command as Operation},
    identity::ServerIdentity,
    server,
};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::{sleep, timeout},
};

#[tokio::test]
#[ignore = "use scripts/smoke-seat.sh to create an isolated network namespace and Sway seat"]
async fn control_sway_seat_through_pinned_gateway() -> Result<()> {
    ensure!(
        std::env::var("SIMBA_TEST_PRIVATE_SEAT").as_deref() == Ok("1"),
        "run scripts/smoke-seat.sh to create a private seat"
    );
    let state = tempfile::tempdir()?;
    let id = ServerIdentity::load(state.path())?;
    let gateway = server::listen("127.0.0.1:0".parse()?, &id)?;
    let addr = gateway.local_addr()?;
    let running = tokio::spawn(server::run(
        gateway.clone(),
        "127.0.0.1:3389".parse()?,
        Arc::new(|_, _, _| Ok(true)),
    ));
    let seat = env!("CARGO_BIN_EXE_simba-seat");
    let mut host = Command::new(seat).arg("host").kill_on_drop(true).spawn()?;
    let (mut grant, ticket) = timeout(Duration::from_secs(5), async {
        loop {
            ensure!(
                host.try_wait()?.is_none(),
                "isolated seat host failed to start"
            );
            let mut grant = Command::new(seat)
                .arg("grant")
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()?;
            let mut ticket = String::new();
            let line = BufReader::new(grant.stdout.take().unwrap())
                .read_line(&mut ticket)
                .await?;
            if line > 0 {
                return Ok::<_, anyhow::Error>((grant, ticket.trim().to_owned()));
            }
            grant.wait().await?;
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("grant did not start")??;
    let conn = client::connect_with_state(addr, Some(&id.fingerprint()), state.path()).await?;
    assert!(display::attach(&conn, &ticket).await.is_err());
    conn.authorize().await?;
    assert!(display::attach(&conn, &"00".repeat(32)).await.is_err());
    let control = display::attach(&conn, &ticket).await?;
    assert!(control
        .request(Operation::List)
        .await?
        .contains("HEADLESS-1"));
    let new = control.request(Operation::Create).await?.trim().to_string();
    assert_eq!(new, "HEADLESS-2");
    for (from, to, size) in [
        ("HEADLESS-1", new.as_str(), "1280x720"),
        (new.as_str(), "HEADLESS-1", "1920x1080"),
    ] {
        control
            .request(Operation::Switch {
                from: from.into(),
                to: to.into(),
                size: size.into(),
            })
            .await?;
        let actual = control.request(Operation::List).await?;
        let mode = |output: &str| {
            actual.lines().find_map(|line| {
                let mut fields = line.split_whitespace();
                (fields.next()? == output).then(|| fields.next()).flatten()
            })
        };
        assert_eq!(mode(to), Some(size), "{actual}");
        assert_eq!(mode(from), Some("inactive"), "{actual}");
    }
    assert!(display::attach(&conn, &ticket).await.is_err());
    drop(control);
    drop(conn);
    timeout(Duration::from_secs(5), grant.wait()).await??;
    host.kill().await?;
    gateway.close(0u32.into(), b"complete");
    running.await??;
    Ok(())
}
