#[cfg(target_os = "linux")]
mod linux {
    use anyhow::{ensure, Context, Result};
    use clap::{Parser, Subcommand};
    use simba_transport::{
        display,
        grant::{Grant, Kind},
    };
    use std::{
        io::Write,
        os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixListener, UnixStream},
        },
        time::Duration,
    };
    use tokio::{net::UnixStream as AsyncStream, process::Command, time::timeout};

    #[derive(Parser)]
    #[command(
        version,
        about = "Manage the physical graphical seat from an authenticated remote desktop"
    )]
    struct Cli {
        #[command(subcommand)]
        action: Action,
    }
    #[derive(Subcommand)]
    enum Action {
        /// Start in the physical graphical login. XDG Autostart runs this automatically.
        Host,
        /// Authorize one client to list or change this user's physical displays for this connection.
        Grant,
    }
    fn uid() -> u32 {
        unsafe { libc::geteuid() }
    }
    fn addr() -> Result<SocketAddr> {
        Ok(SocketAddr::from_abstract_name(
            format!("simba.seat0.uid-{}", uid()).as_bytes(),
        )?)
    }
    async fn is_physical() -> bool {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        if let Ok(seat) = std::env::var("XDG_SEAT") {
            return seat == "seat0";
        }
        let id = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "self".into());
        matches!(Command::new("loginctl").args(["show-session",&id,"--property=Seat","--value"]).output().await,
                 Ok(o) if o.status.success() && o.stdout.trim_ascii()==b"seat0")
    }
    async fn serve(mut stream: AsyncStream) -> Result<()> {
        ensure!(
            stream.peer_cred()?.uid() == uid(),
            "the physical seat belongs to another account"
        );
        let session = std::env::current_exe()?.with_file_name("simba-session");
        loop {
            let request: display::Command = display::read(&mut stream).await?;
            let reply: Result<String> = async {
                let args = request.args()?;
                let out = timeout(
                    Duration::from_secs(20),
                    Command::new(&session)
                        .arg("display")
                        .args(args)
                        .kill_on_drop(true)
                        .output(),
                )
                .await??;
                ensure!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                ensure!(out.stdout.len() < 60_000, "display listing too large");
                Ok(String::from_utf8(out.stdout)?)
            }
            .await;
            display::write(&mut stream, &reply.map_err(|e| e.to_string())).await?;
        }
    }
    pub async fn run() -> Result<()> {
        match Cli::parse().action {
            Action::Host => {
                if !is_physical().await {
                    return Ok(());
                }
                let listener = UnixListener::bind_addr(&addr()?)
                    .context("physical-seat agent already running or unavailable")?;
                listener.set_nonblocking(true)?;
                let listener = tokio::net::UnixListener::from_std(listener)?;
                let mut links = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        accepted=listener.accept(),if links.len()<4 => {let (s,_)=accepted?;links.spawn(serve(s));},
                        Some(_)=links.join_next(),if !links.is_empty()=>{},
                        _=tokio::signal::ctrl_c()=>break,
                    }
                }
            }
            Action::Grant => {
                let seat=UnixStream::connect_addr(&addr()?).context("no physical graphical session for this account; start simba-seat host in seat0")?;
                seat.set_nonblocking(true)?;
                let mut seat = AsyncStream::from_std(seat)?;
                ensure!(
                    seat.peer_cred()?.uid() == uid(),
                    "unexpected physical-seat owner"
                );
                let grant = Grant::bind(Kind::Display)?;
                println!("{}", grant.ticket());
                std::io::stdout().flush()?;
                eprintln!("Paste this one-use ticket into Robot displays within two minutes. Ctrl+C revokes access.");
                let mut client = timeout(Duration::from_secs(120), grant.accept())
                    .await
                    .context("display grant expired")??;
                tokio::select! {
                    result=tokio::io::copy_bidirectional(&mut seat,&mut client)=>{result?;},
                    _=tokio::signal::ctrl_c()=>{},
                }
            }
        }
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
    eprintln!("Physical seats are managed on the Linux robot.");
}
