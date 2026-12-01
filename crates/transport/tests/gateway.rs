use anyhow::Result;
use simba_transport::{
    client,
    identity::{ClientIdentity, ServerIdentity},
    server,
};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[tokio::test]
async fn verified_device_forwards_full_duplex_and_reconnects() -> Result<()> {
    let state = tempfile::tempdir()?;
    let device = tempfile::tempdir()?;
    let identity = ServerIdentity::load(state.path())?;
    let correct_pin = identity.fingerprint();
    let expected_client = ClientIdentity::load(device.path())?.fingerprint();
    assert_eq!(
        ServerIdentity::load(state.path())?.fingerprint(),
        correct_pin
    );
    let backend = TcpListener::bind("127.0.0.1:0").await?;
    let address = backend.local_addr()?;
    let opened = Arc::new(AtomicUsize::new(0));
    let count = opened.clone();
    let desktop = tokio::spawn(async move {
        for sequence in 0..2u8 {
            let (mut socket, _) = backend.accept().await?;
            count.fetch_add(1, Ordering::SeqCst);
            socket.write_all(&[sequence]).await?;
            let mut input = [0; 5];
            socket.read_exact(&mut input).await?;
            assert_eq!(&input, b"input");
            socket.write_all(b"frame").await?;
            socket.shutdown().await?;
        }
        Ok::<_, anyhow::Error>(())
    });
    let endpoint = server::listen("127.0.0.1:0".parse()?, &identity)?;
    let listen = endpoint.local_addr()?;
    let task = tokio::spawn(server::run(
        endpoint.clone(),
        address,
        Arc::new(move |_, _, key| Ok(key == expected_client)),
    ));
    assert!(
        client::connect_with_state(listen, Some(&"00".repeat(32)), device.path())
            .await
            .is_err()
    );
    let unauthorized = tempfile::tempdir()?;
    let rejected =
        client::connect_with_state(listen, Some(&correct_pin), unauthorized.path()).await?;
    assert!(rejected.authorize().await.is_err());
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    for sequence in 0..2u8 {
        let connection =
            client::connect_with_state(listen, Some(&correct_pin), device.path()).await?;
        assert!(connection.open_rdp().await.is_err());
        tokio::try_join!(connection.authorize(), connection.authorize())?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let local = listener.local_addr()?;
        let proxy = tokio::spawn(async move { connection.serve_local(listener).await });
        let mut viewer = TcpStream::connect(local).await?;
        assert_eq!(
            timeout(Duration::from_secs(5), viewer.read_u8()).await??,
            sequence
        );
        viewer.write_all(b"input").await?;
        viewer.shutdown().await?;
        let mut frame = Vec::new();
        timeout(Duration::from_secs(5), viewer.read_to_end(&mut frame)).await??;
        assert_eq!(frame, b"frame");
        proxy.abort();
    }
    desktop.await??;
    endpoint.close(0u32.into(), b"test done");
    task.await??;
    Ok(())
}

#[tokio::test]
async fn backend_must_be_loopback_and_unavailable_status_reaches_client() -> Result<()> {
    let state = tempfile::tempdir()?;
    let identity = ServerIdentity::load(state.path())?;
    let endpoint = server::listen("127.0.0.1:0".parse()?, &identity)?;
    let listen = endpoint.local_addr()?;
    let policy: server::AccessPolicy = Arc::new(|_, _, _| Ok(true));
    assert!(server::run(
        endpoint.clone(),
        SocketAddr::from(([192, 0, 2, 1], 3389)),
        policy.clone()
    )
    .await
    .is_err());
    let tmp = TcpListener::bind("127.0.0.1:0").await?;
    let unused = tmp.local_addr()?;
    drop(tmp);
    let task = tokio::spawn(server::run(endpoint.clone(), unused, policy));
    let connection =
        client::connect_with_state(listen, Some(&identity.fingerprint()), state.path()).await?;
    connection.authorize().await?;
    let result = connection.open_rdp().await;
    assert!(result.unwrap_err().to_string().contains("unavailable"));
    endpoint.close(0u32.into(), b"test done");
    task.await??;
    Ok(())
}

#[test]
fn concurrent_first_boot_uses_one_identity_and_corruption_is_reported() {
    let state = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| ServerIdentity::load(state.path()).unwrap().fingerprint()))
            .collect();
        let pins: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert!(pins.iter().all(|pin| pin == &pins[0]));
    });
    std::fs::write(state.path().join("server-identity.json"), b"{").unwrap();
    assert!(ServerIdentity::load(state.path()).is_err());
}

#[tokio::test]
async fn gdm_machine_gate_is_available_only_after_device_authorization() -> Result<()> {
    let state = tempfile::tempdir()?;
    let id = ServerIdentity::load(state.path())?;
    let gate = "de".repeat(32);
    for secret in [None, Some(gate.clone())] {
        let endpoint = server::listen("127.0.0.1:0".parse()?, &id)?;
        let addr = endpoint.local_addr()?;
        let worker = tokio::spawn(server::run_with_gdm_gate(
            endpoint.clone(),
            "127.0.0.1:3389".parse()?,
            Arc::new(|_, _, _| Ok(true)),
            secret.clone(),
        ));
        let conn = client::connect_with_state(addr, Some(&id.fingerprint()), state.path()).await?;
        assert!(conn.gdm_prelogin().await.is_err());
        conn.authorize().await?;
        assert_eq!(conn.gdm_prelogin().await?, secret);
        endpoint.close(0u32.into(), b"test done");
        worker.await??;
    }
    Ok(())
}
