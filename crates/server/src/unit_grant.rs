//! A local administrator grants one desktop connection control of selected boot flags.
use anyhow::{ensure, Context, Result};
use simba_transport::grant::{Grant, Kind};
use std::{
    io::{Read, Write},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{copy, AsyncWriteExt},
    process::Command,
    time::timeout,
};

pub async fn run(names: Vec<String>, watch_input: bool) -> Result<()> {
    // geteuid has no arguments or pointer validity requirements.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "administrator authorization required"
    );
    ensure!(
        (1..=24).contains(&names.len()),
        "select 1 to 24 service units"
    );
    // The installed helper also validates full unit names and applies this exact scope per request.
    let grant = Grant::bind(Kind::Units)?;
    println!("{}", grant.ticket());
    std::io::stdout().flush()?;

    let session = async {
        let socket = timeout(Duration::from_secs(120), grant.accept())
            .await
            .context("unit ticket expired")??;
        let mut worker = Command::new("/usr/lib/simba-connect/server-settings/admin.py")
            .arg("serve-units")
            .arg("--")
            .args(names)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        // Keep the client socket in this process. If the grant is killed or the
        // GUI goes away, even a worker in a systemctl call loses its client.
        let (mut requests, mut replies) = socket.into_split();
        let mut input = worker.stdin.take().context("missing worker input")?;
        let mut output = worker.stdout.take().context("missing worker output")?;
        let status = timeout(Duration::from_secs(30 * 60), async {
            let to_worker = async move { copy(&mut requests, &mut input).await };
            let to_client = async move {
                copy(&mut output, &mut replies).await?;
                replies.shutdown().await
            };
            tokio::try_join!(to_worker, to_client)?;
            worker.wait().await
        })
        .await
        .context("unit grant expired")??;
        ensure!(status.success(), "unit control worker ended: {status}");
        Ok(())
    };
    // The unprivileged GUI owns the write end of this pipe. Closing the GUI or
    // revoking the ticket closes it even though the grant runs as an administrator.
    let (end, revoked) = tokio::sync::oneshot::channel();
    if watch_input {
        std::thread::spawn(move || {
            let _ = std::io::stdin().read(&mut [0; 1]);
            let _ = end.send(());
        });
    }
    tokio::select! {
        result = session => result,
        _ = revoked, if watch_input => Ok(()),
        result = tokio::signal::ctrl_c() => { result?; Ok(()) }
    }
}
