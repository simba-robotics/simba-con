//! FreeRDP uses this connection-scoped CONNECT proxy for both initial login and redirection.
//! Every accepted tunnel terminates at the same authenticated Simba server and fixed backend.
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{rngs::OsRng, RngCore};
use simba_transport::client::Connection;
use std::{env, net::SocketAddr, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    process::Command,
    task::JoinSet,
    time::timeout,
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Default, Debug)]
pub struct Options {
    pub user: String,
    pub share: Option<PathBuf>,
    pub size: Option<String>,
    pub dynamic: bool,
    pub no_audio: bool,
    pub no_clipboard: bool,
}

pub fn resolution(raw: &str) -> Result<String> {
    let parsed = raw
        .split_once('x')
        .and_then(|(x, y)| Some((x.parse::<u16>().ok()?, y.parse::<u16>().ok()?)));
    match parsed {
        Some((w, h)) if (200..=16384).contains(&w) && (200..=16384).contains(&h) => {
            Ok(format!("{w}x{h}"))
        }
        _ => bail!("resolution must be WIDTHxHEIGHT with each dimension between 200 and 16384"),
    }
}

fn find_viewer() -> Result<PathBuf> {
    if let Some(path) = env::var_os("SIMBA_RDP_VIEWER") {
        return Ok(path.into());
    }
    #[cfg(target_os = "windows")]
    let names = ["sdl-freerdp3.exe", "sdl-freerdp.exe", "wfreerdp.exe"];
    #[cfg(target_os = "macos")]
    let names = ["sdl-freerdp3", "sdl-freerdp", "MacFreeRDP"];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let names = [
        "sdl-freerdp3",
        "sdl-freerdp",
        "xfreerdp3",
        "xfreerdp",
        "wlfreerdp3",
        "wlfreerdp",
    ];
    let mut dirs = env::current_exe()?
        .parent()
        .map(PathBuf::from)
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path));
    }
    #[cfg(target_os = "macos")]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    for name in names {
        for dir in &dirs {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!("FreeRDP 3 viewer missing. Install a FreeRDP SDL or X11 desktop client, or set SIMBA_RDP_VIEWER to its executable");
}

pub struct Route {
    args: Zeroizing<Vec<String>>,
    proxy: tokio::task::JoinHandle<Result<()>>,
    failure: tokio::sync::watch::Receiver<Option<String>>,
}

impl Drop for Route {
    fn drop(&mut self) {
        self.proxy.abort();
    }
}

impl Route {
    pub async fn new(
        connection: Connection,
        mut options: Options,
        mut password: Option<Zeroizing<String>>,
    ) -> Result<Self> {
        if let Some(gate) = connection.gdm_prelogin().await? {
            // GDM authenticates the personal account in its own graphical greeter.
            options.user = "simba-gdm-gate".into();
            password = Some(Zeroizing::new(gate));
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        let token: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        // FreeRDP 3.32 drops the final byte when encoding proxy credentials.
        // A fixed suffix lets both encodings carry the entire random token.
        let expected = proxy_credentials(&token);
        let mut args = Zeroizing::new(vec![
            format!("/v:simba-{}.invalid:3389", &connection.fingerprint()[..24]),
            format!("/proxy:http://simba:{token}x@{}", listener.local_addr()?),
            "/cert:ignore".into(),
            "/gfx".into(),
            "/rfx".into(),
            "/nsc".into(),
            "/network:auto".into(),
            "-multitransport".into(),
            format!(
                "/size:{}",
                resolution(options.size.as_deref().unwrap_or("1920x1080"))?
            ),
            if options.no_audio {
                "/audio-mode:2".into()
            } else {
                "/sound".into()
            },
            if options.no_clipboard {
                "-clipboard".into()
            } else {
                "/clipboard:files-to:off".into()
            },
        ]);
        if options.dynamic {
            args.push("+dynamic-resolution".into());
        }
        if !options.user.is_empty() {
            args.push(format!("/u:{}", options.user));
        }
        if let Some(password) = password {
            ensure!(
                !options.user.is_empty(),
                "enter the RDP user together with the password"
            );
            args.push(format!("/p:{}", password.as_str()));
        } else if options.user.is_empty() {
            // xrdp authenticates at its own desktop login screen. The empty
            // password switch suppresses a separate FreeRDP terminal prompt.
            args.push("/p".into());
        }
        if let Some(share) = options.share {
            let path = share
                .canonicalize()
                .context("could not open the shared folder")?;
            ensure!(path.is_dir(), "shared path must be a directory");
            let s = path.to_str().context("shared path must be valid Unicode")?;
            ensure!(
                !s.contains(','),
                "FreeRDP cannot share a path containing a comma"
            );
            args.push(format!("/drive:Simba,{s}"));
        }
        ensure!(
            args.iter().all(|a| !a.contains(['\n', '\r', '\0'])),
            "viewer settings and passwords must be single-line"
        );
        let (failure_tx, failure) = tokio::sync::watch::channel(None);
        let proxy = tokio::spawn(async move {
            let result = serve_proxy(listener, expected, connection).await;
            if let Err(e) = &result {
                failure_tx.send_replace(Some(format!("{e:#}")));
            }
            result
        });
        Ok(Self {
            args,
            proxy,
            failure,
        })
    }

    pub fn start_embedded(&mut self) -> Result<simba_presenter::Desktop> {
        simba_presenter::Desktop::start(std::mem::take(&mut *self.args))
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.borrow().clone().or_else(|| {
            self.proxy
                .is_finished()
                .then(|| "Desktop gateway closed".into())
        })
    }
}

fn proxy_credentials(token: &str) -> [String; 2] {
    ["x", ""].map(|suffix| {
        format!(
            "Basic {}",
            STANDARD.encode(format!("simba:{token}{suffix}"))
        )
    })
}

async fn serve_proxy(
    listener: TcpListener,
    expected: [String; 2],
    connection: Connection,
) -> Result<()> {
    let mut workers = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept(), if workers.len() < 8 => {
                let (stream, addr) = accepted?;
                if !addr.ip().is_loopback() { continue; }
                let conn = connection.clone();
                let credential = expected.clone();
                workers.spawn(async move { serve_viewer(stream, &credential, conn).await });
            }
            Some(outcome) = workers.join_next(), if !workers.is_empty() => { outcome??; }
        }
    }
}

pub async fn run(
    connection: Connection,
    options: Options,
    password: Option<Zeroizing<String>>,
) -> Result<()> {
    let viewer = find_viewer()?;
    let mut route = Route::new(connection, options, password).await?;
    // Pass all settings over an anonymous pipe so the per-session proxy secret and
    // any supplied system credentials never appear in the OS process table.
    let mut child = Command::new(viewer)
        .kill_on_drop(true)
        .arg("/args-from:stdin")
        .stdin(Stdio::piped())
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .spawn()
        .context("could not start the native FreeRDP viewer")?;
    {
        let mut stdin = child.stdin.take().context("viewer input unavailable")?;
        for arg in route.args.iter() {
            stdin.write_all(arg.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
        }
        stdin.shutdown().await?;
    }
    route.args.zeroize();
    tokio::select! {
        status=child.wait() => { let status=status?; ensure!(status.success(), "native FreeRDP viewer exited with {status}"); Ok(()) },
        result=&mut route.proxy => result?,
        _=viewer_shutdown()=> {child.kill().await?;Ok(())}
    }
}

#[cfg(unix)]
async fn viewer_shutdown() {
    use tokio::signal::unix::{signal, SignalKind};
    if let Ok(mut terminated) = signal(SignalKind::terminate()) {
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=terminated.recv()=>{}}
    } else {
        let _ = tokio::signal::ctrl_c().await;
    }
}
#[cfg(not(unix))]
async fn viewer_shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn authenticated(stream: &mut TcpStream, expected: &[String; 2]) -> Result<bool> {
    // Bound pre-authentication memory and time. Read exactly the headers to preserve
    // any immediately following RDP bytes on the same socket.
    let mut header = Vec::new();
    while header.len() < 4096 && !header.ends_with(b"\r\n\r\n") {
        header.push(stream.read_u8().await?);
    }
    if !header.ends_with(b"\r\n\r\n") {
        return Ok(false);
    }
    let header = std::str::from_utf8(&header)?;
    let mut lines = header.lines();
    let request = lines
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>();
    // All redirect hosts, even aliases from GDM, lead to the same pinned gateway's
    // fixed local RDP backend. There is no outbound connect or DNS lookup here.
    let valid =
        matches!(request.as_slice(), ["CONNECT", host, "HTTP/1.1"] if host.ends_with(":3389"));
    Ok(valid
        && lines.any(|line| {
            line.split_once(':').is_some_and(|(key, value)| {
                key.eq_ignore_ascii_case("Proxy-Authorization")
                    && expected.iter().any(|credential| value.trim() == credential)
            })
        }))
}

async fn serve_viewer(
    mut stream: TcpStream,
    expected: &[String; 2],
    conn: Connection,
) -> Result<()> {
    let permitted = matches!(
        timeout(Duration::from_secs(4), authenticated(&mut stream, expected)).await,
        Ok(Ok(true))
    );
    if !permitted {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    let (sender, receiver) = conn.open_rdp().await?;
    stream.set_nodelay(true)?;
    stream
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    let mut tunnel = tokio::io::join(receiver, sender);
    // A viewer closes its previous TCP session when GDM hands it to another
    // session. Its next CONNECT opens a fresh stream on this same QUIC connection.
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tunnel).await;
    Ok(())
}

pub async fn tunnel(connection: Connection) -> Result<()> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    println!("{}", listener.local_addr()?);
    std::io::Write::flush(&mut std::io::stdout())?;
    tokio::select! {
        result = connection.serve_local(listener) => result,
        signal = tokio::signal::ctrl_c() => Ok(signal?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires an authenticated Simba gateway backed by a real RDP server"]
    async fn native_frame_through_pinned_gateway() {
        let addr = env::var("SIMBA_TEST_GATEWAY").unwrap().parse().unwrap();
        let pin = env::var("SIMBA_TEST_GATEWAY_PIN").unwrap();
        let connection = simba_transport::client::connect(addr, Some(&pin))
            .await
            .unwrap();
        connection.authorize().await.unwrap();
        let mut route = Route::new(
            connection,
            Options {
                size: Some("1024x768".into()),
                ..Options::default()
            },
            None,
        )
        .await
        .unwrap();
        let view = route.start_embedded().unwrap();
        timeout(Duration::from_secs(15), async {
            loop {
                if let Some(f) = view.latest_frame() {
                    assert!(
                        f.width > 0
                            && f.height > 0
                            && f.rgba.len() == f.width as usize * f.height as usize * 4
                    );
                    view.pointer(50, 50, 0x0800);
                    view.key(0x1e, false, true);
                    view.key(0x1e, false, false);
                    return;
                }
                assert!(
                    view.status().is_none(),
                    "native session terminated: {:?}",
                    view.status()
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("desktop did not produce a frame");
    }
    #[tokio::test]
    async fn proxy_requires_exact_credential_and_fixed_port() {
        let credentials = proxy_credentials("complete-token");
        for (host, plain, expected) in [
            ("remote:3389", "simba:complete-tokenx", true),
            ("remote:3389", "simba:complete-token", true),
            ("remote:80", "simba:complete-tokenx", false),
            ("remote:3389", "simba:complete-toke", false),
            ("remote:3389", "simba:wrong", false),
        ] {
            let header = format!("Basic {}", STANDARD.encode(plain));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut sender = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (mut receiver, _) = listener.accept().await.unwrap();
            sender
                .write_all(
                    format!("CONNECT {host} HTTP/1.1\r\nProxy-Authorization: {header}\r\n\r\nRDP")
                        .as_bytes(),
                )
                .await
                .unwrap();
            assert_eq!(
                authenticated(&mut receiver, &credentials).await.unwrap(),
                expected
            );
            let mut next = [0; 3];
            receiver.read_exact(&mut next).await.unwrap();
            assert_eq!(&next, b"RDP");
        }
    }
}
