use super::{
    challenge, forward,
    identity::{sha256, ServerIdentity},
    transport_config, ALPN, AUTH, DENIED, DESKTOP, MEDIA, NEGOTIATE, OK, UNAVAILABLE,
};
use anyhow::{bail, ensure, Context, Result};
use quinn::crypto::rustls::QuicServerConfig;
use ring::signature::{UnparsedPublicKey, ED25519};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpStream, time::timeout};

/// Device policy receives the actual destination address, peer address, and verified device fingerprint.
pub type AccessPolicy = Arc<dyn Fn(Option<IpAddr>, SocketAddr, &str) -> Result<bool> + Send + Sync>;

pub fn listen(bind: SocketAddr, identity: &ServerIdentity) -> Result<quinn::Endpoint> {
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(identity.certificate.clone())],
        PrivatePkcs8KeyDer::from(identity.private_key.clone()).into(),
    )?;
    tls.alpn_protocols = vec![ALPN.into()];
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    cfg.transport_config(Arc::new(transport_config()));
    // A physical-link enrollment must never migrate to another network.
    cfg.migration(false);
    Ok(quinn::Endpoint::server(cfg, bind)?)
}

pub async fn run(
    endpoint: quinn::Endpoint,
    backend: SocketAddr,
    policy: AccessPolicy,
) -> Result<()> {
    run_with_gdm_gate(endpoint, backend, policy, None).await
}

pub async fn run_with_gdm_gate(
    endpoint: quinn::Endpoint,
    backend: SocketAddr,
    policy: AccessPolicy,
    gate: Option<String>,
) -> Result<()> {
    if let Some(value) = &gate {
        ensure!(
            value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid generated GDM gate token"
        );
    }
    let gate = gate.map(Arc::new);
    ensure!(
        backend.ip().is_loopback() && backend.port() != 0,
        "RDP backend must be a fixed loopback address"
    );
    let mut sessions = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(result) = sessions.join_next(), if !sessions.is_empty() => {
                match result {
                    Ok(Err(error)) => eprintln!("connection ended: {error:#}"),
                    Err(error) => eprintln!("connection worker failed: {error}"),
                    _ => {}
                }
            }
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break; };
                if sessions.len() >= 64 { incoming.refuse(); continue; }
                let local = incoming.local_ip().or(Some(endpoint.local_addr()?.ip()));
                let policy = policy.clone();
                let gate = gate.clone();
                sessions.spawn(async move {
                    let connection = timeout(NEGOTIATE, incoming).await.context("handshake timed out")??;
                    serve_connection(connection, local, backend, policy,gate).await
                });
            }
        }
    }
    Ok(())
}

async fn serve_connection(
    conn: quinn::Connection,
    local: Option<IpAddr>,
    backend: SocketAddr,
    policy: AccessPolicy,
    gate: Option<Arc<String>>,
) -> Result<()> {
    let mut send = timeout(Duration::from_secs(90), async {
        let (mut send, mut recv) = conn.accept_bi().await?;
        let proof = timeout(NEGOTIATE, recv.read_to_end(97)).await??;
        ensure!(
            proof.len() == 97 && proof[0] == AUTH,
            "device proof required"
        );
        let key = &proof[1..33];
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&challenge(&conn)?, &proof[33..])
            .map_err(|_| anyhow::anyhow!("invalid device proof"))?;
        if !policy(local, conn.remote_address(), &sha256(key))? {
            send.write_all(&[DENIED]).await?;
            send.finish()?;
            let _ = timeout(Duration::from_secs(1), send.stopped()).await;
            bail!("device was denied");
        }
        send.write_all(&[OK]).await?;
        Ok::<_, anyhow::Error>(send)
    })
    .await
    .context("device approval expired")??;
    send.finish()?;
    let mut streams = tokio::task::JoinSet::new();
    let video_slot = Arc::new(tokio::sync::Semaphore::new(1));
    loop {
        tokio::select! {
            Some(_) = streams.join_next(), if !streams.is_empty() => {}
            stream = conn.accept_bi(), if streams.len() < 8 => {
                let (mut send, mut recv) = match stream { Ok(s) => s, Err(_) => break };
                let media_conn = conn.clone();
                let gate=gate.clone();
                let slot = video_slot.clone();
                streams.spawn(async move {
                    let mut request = [0; 1];
                    timeout(NEGOTIATE, recv.read_exact(&mut request)).await??;
                    if request[0] == super::GDM_PRELOGIN {
                        if let Some(secret)=gate {
                            let mut reply=vec![OK]; reply.extend_from_slice(secret.as_bytes());
                            send.write_all(&reply).await?;
                        } else {send.write_all(&[UNAVAILABLE]).await?;}
                        send.finish()?; return Ok(());
                    }
                    if request[0] == super::DISPLAY {
                        return super::control::forward(send,recv,super::control::Scope::Display).await;
                    }
                    if request[0] == super::UNITS {
                        return super::control::forward(send,recv,super::control::Scope::Units).await;
                    }
                    if request[0] == MEDIA {
                        if let Ok(_permit) = slot.try_acquire() {
                            return super::media::forward_stream(&media_conn, &mut send, &mut recv).await;
                        }
                    }
                    if request[0] != DESKTOP {
                        send.write_all(&[DENIED]).await?;
                        send.finish()?;
                        return Ok(());
                    }
                    match timeout(Duration::from_secs(5), TcpStream::connect(backend)).await {
                        Ok(Ok(tcp)) => {
                            send.write_all(&[OK]).await?;
                            forward(tcp, send, recv).await
                        }
                        _ => {
                            send.write_all(&[UNAVAILABLE]).await?;
                            send.finish()?;
                            Ok(())
                        }
                    }
                });
            }
        }
    }
    Ok(())
}
