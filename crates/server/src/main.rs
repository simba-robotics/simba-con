#[cfg(target_os = "linux")]
mod unit_grant;
use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use simba_transport::{
    identity::{normalize_pin, state_dir, ServerIdentity},
    server, DEFAULT_PORT,
};
use std::{
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Parser)]
#[command(version, about = "Simba Connect robot desktop gateway")]
struct Args {
    /// Persistent device identity and physically enrolled client keys.
    #[arg(long, global = true, env = "SIMBA_STATE_DIR")]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Listen for direct and LAN connections.
    Serve(Serve),
    /// Grant one desktop connection control of the named system services' boot flags.
    #[cfg(target_os = "linux")]
    GrantUnits {
        #[arg(long, hide = true)]
        watch_input: bool,
        #[arg(required = true, num_args = 1..=24)]
        units: Vec<String>,
    },
    /// Print the SHA-256 fingerprint clients must check on their first LAN connection.
    Fingerprint,
    /// List physically enrolled or explicitly approved client identities.
    Clients,
    /// Permit a client to connect with --lan paired.
    AllowClient { fingerprint: String },
    /// Remove a client from the paired list.
    ForgetClient { fingerprint: String },
}

#[derive(clap::Args)]
struct Serve {
    /// UDP address for the authenticated QUIC endpoint.
    #[arg(long, default_value = "[::]:47918")]
    listen: SocketAddr,
    /// Only loopback addresses are accepted. The backend supplies the system login screen.
    #[arg(long, default_value = "127.0.0.1:3389")]
    backend: SocketAddr,
    /// Name shown in LAN discovery.
    #[arg(long)]
    name: Option<String>,
    /// LAN access to the desktop login screen.
    #[arg(long, value_enum, default_value = "login")]
    lan: LanPolicy,
    /// Allow manually addressed connections without publishing mDNS.
    #[arg(long)]
    no_discovery: bool,
}

impl Default for Serve {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([0u16; 8], DEFAULT_PORT)),
            backend: "127.0.0.1:3389".parse().unwrap(),
            name: None,
            lan: LanPolicy::Login,
            no_discovery: false,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum LanPolicy {
    Login,
    Paired,
    Off,
}

fn peer_path(dir: &Path, fingerprint: &str) -> Result<PathBuf> {
    Ok(dir.join("clients").join(normalize_pin(fingerprint)?))
}

fn enroll(dir: &Path, fingerprint: &str) -> Result<()> {
    let path = peer_path(dir, fingerprint)?;
    fs::create_dir_all(path.parent().unwrap())?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn canonical(addr: SocketAddr) -> SocketAddr {
    if let SocketAddr::V6(v6) = addr {
        if let Some(v4) = v6.ip().to_ipv4_mapped() {
            return SocketAddr::new(v4.into(), v6.port());
        }
    }
    addr
}

fn device_policy(dir: PathBuf, lan: LanPolicy) -> server::AccessPolicy {
    Arc::new(move |local, remote, fingerprint| {
        let remote = canonical(remote);
        let direct = local
            .map(|ip| ip.to_canonical())
            .is_some_and(|ip| simba_link::direct_peer(ip, remote));
        if direct {
            enroll(&dir, fingerprint)?;
            return Ok(true);
        }
        Ok(match lan {
            LanPolicy::Login => true,
            LanPolicy::Paired => peer_path(&dir, fingerprint)?.try_exists()?,
            LanPolicy::Off => false,
        })
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let state = match args.state_dir {
        Some(dir) => dir,
        None => state_dir()?,
    };
    let action = args
        .action
        .unwrap_or_else(|| Action::Serve(Serve::default()));
    match action {
        #[cfg(target_os = "linux")]
        Action::GrantUnits { units, watch_input } => unit_grant::run(units, watch_input).await?,
        Action::Fingerprint => println!("{}", ServerIdentity::load(&state)?.fingerprint()),
        Action::AllowClient { fingerprint } => enroll(&state, &fingerprint)?,
        Action::ForgetClient { fingerprint } => {
            let path = peer_path(&state, &fingerprint)?;
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        Action::Clients => {
            let path = state.join("clients");
            if path.try_exists()? {
                let mut clients: Vec<_> = fs::read_dir(path)?.collect::<io::Result<_>>()?;
                clients.sort_by_key(|entry| entry.file_name());
                for client in clients {
                    println!("{}", client.file_name().to_string_lossy());
                }
            }
        }
        Action::Serve(opts) => {
            ensure!(
                opts.backend.ip().is_loopback() && opts.backend.port() > 0,
                "backend must be a fixed localhost port"
            );
            let id = ServerIdentity::load(&state)?;
            let fingerprint = id.fingerprint();
            let endpoint = server::listen(opts.listen, &id)?;
            let addr = endpoint.local_addr()?;
            let name = opts.name.unwrap_or_else(|| {
                fs::read_to_string("/etc/hostname")
                    .map(|n| n.trim().to_owned())
                    .unwrap_or("Simba robot".into())
            });
            let _advertisement = if opts.no_discovery {
                None
            } else {
                match simba_link::advertise(&name, &fingerprint, addr.port()) {
                    Ok(guard) => Some(guard),
                    Err(e) => {
                        eprintln!("mDNS unavailable ({e}); use the robot address");
                        None
                    }
                }
            };
            println!("Simba {addr} -> {}\nSHA-256 {fingerprint}", opts.backend);
            let gate_path = std::env::var_os("CREDENTIALS_DIRECTORY")
                .map(PathBuf::from)
                .map(|p| p.join("simba-gdm-gate"));
            let gate = match gate_path {
                Some(path) if path.try_exists()? => {
                    Some(fs::read_to_string(path)?.trim().to_owned())
                }
                _ => None,
            };
            let serving = server::run_with_gdm_gate(
                endpoint.clone(),
                opts.backend,
                device_policy(state, opts.lan),
                gate,
            );
            tokio::select! {
                result = serving => result?,
                result = tokio::signal::ctrl_c() => result.context("signal handler")?,
            }
            endpoint.close(0u32.into(), b"server stopped");
        }
    }
    Ok(())
}
