use super::{
    challenge, forward, identity, transport_config, ALPN, AUTH, DENIED, DESKTOP, NEGOTIATE, OK,
    UNAVAILABLE,
};
use anyhow::{bail, ensure, Context, Result};
use quinn::crypto::rustls::QuicClientConfig;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use std::{
    net::{SocketAddr, UdpSocket},
    path::Path,
    sync::Arc,
};
use tokio::{net::TcpListener, time::timeout};

/// The certificate is authenticated by its SHA-256 fingerprint, after TLS proves
/// possession of the corresponding key. No device proof or desktop traffic is
/// sent by connect(); the caller must check its trust policy before authorize().
#[derive(Debug)]
struct PinVerifier(Arc<CryptoProvider>);

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        _leaf: &CertificateDer<'_>,
        _chain: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            msg,
            cert,
            sig,
            &self.0.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &self.0.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[derive(Clone)]
pub struct Connection {
    _endpoint: quinn::Endpoint,
    inner: quinn::Connection,
    fingerprint: String,
    identity: Arc<identity::ClientIdentity>,
    authorized: Arc<tokio::sync::OnceCell<()>>,
    local: SocketAddr,
}

pub async fn connect(addr: SocketAddr, expected_pin: Option<&str>) -> Result<Connection> {
    connect_with_state(addr, expected_pin, &identity::state_dir()?).await
}

pub async fn connect_with_state(
    addr: SocketAddr,
    expected_pin: Option<&str>,
    state: &Path,
) -> Result<Connection> {
    let expected_pin = expected_pin.map(identity::normalize_pin).transpose()?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinVerifier(provider)))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.into()];
    let mut config = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(Arc::new(transport_config()));

    let probe = UdpSocket::bind(if addr.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    probe.connect(addr).context("no route to robot")?;
    let mut local = probe.local_addr()?;
    local.set_port(0);
    drop(probe);
    let endpoint = quinn::Endpoint::client(local);
    // Some Winsock providers reject Quinn's IPV6_V6ONLY query on an IPv4 socket.
    // A dual-stack socket bound to the exact mapped address uses the same route.
    #[cfg(windows)]
    let endpoint = match (endpoint, local) {
        (Err(err), SocketAddr::V4(v4)) if matches!(err.raw_os_error(), Some(10042 | 10045)) => {
            quinn::Endpoint::client(SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port()))
        }
        (result, _) => result,
    };
    let endpoint = endpoint?;
    let conn = timeout(
        NEGOTIATE,
        endpoint.connect_with(config, addr, "simba.local")?,
    )
    .await
    .context("robot TLS handshake timed out")??;
    let certs = conn
        .peer_identity()
        .context("robot supplied no identity")?
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| anyhow::anyhow!("invalid robot identity"))?;
    let fingerprint =
        identity::sha256(certs.first().context("missing robot certificate")?.as_ref());
    if expected_pin
        .as_ref()
        .is_some_and(|expected| *expected != fingerprint)
    {
        conn.close(1u32.into(), b"identity changed");
        bail!("robot fingerprint does not match the trusted fingerprint");
    }
    let local = endpoint.local_addr()?;
    Ok(Connection {
        _endpoint: endpoint,
        inner: conn,
        local,
        fingerprint,
        identity: Arc::new(identity::ClientIdentity::load(state)?),
        authorized: Arc::new(tokio::sync::OnceCell::new()),
    })
}

impl Connection {
    pub(crate) fn raw(&self) -> &quinn::Connection {
        &self.inner
    }
    pub(crate) fn is_authorized(&self) -> bool {
        self.authorized.initialized()
    }
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    pub async fn authorize(&self) -> Result<()> {
        self.authorized
            .get_or_try_init(|| async {
                timeout(NEGOTIATE, async {
                    let (mut send, mut recv) = self.inner.open_bi().await?;
                    let mut proof = Vec::with_capacity(97);
                    proof.push(AUTH);
                    proof.extend_from_slice(self.identity.public_key());
                    proof.extend(self.identity.sign(&challenge(&self.inner)?));
                    send.write_all(&proof).await?;
                    send.finish()?;
                    let reply = recv.read_to_end(1).await?;
                    ensure!(reply == [OK], "device access denied by robot");
                    Ok::<_, anyhow::Error>(())
                })
                .await
                .context("device authorization timed out")?
            })
            .await?;
        Ok(())
    }

    /// A dedicated machine credential only opens the GDM greeter. The individual
    /// user subsequently authenticates in GDM. Backends without a gate return None.
    pub async fn gdm_prelogin(&self) -> Result<Option<String>> {
        ensure!(self.is_authorized(), "device approval required");
        timeout(NEGOTIATE, async {
            let (mut send, mut recv) = self.inner.open_bi().await?;
            send.write_all(&[super::GDM_PRELOGIN]).await?;
            send.finish()?;
            let reply = recv.read_to_end(65).await?;
            if reply == [UNAVAILABLE] || reply == [DENIED] {
                return Ok(None);
            }
            ensure!(
                reply.first() == Some(&OK)
                    && reply.len() == 65
                    && reply[1..].iter().all(|b| b.is_ascii_hexdigit()),
                "invalid GDM gate response"
            );
            Ok(Some(String::from_utf8(reply[1..].to_vec())?))
        })
        .await
        .context("GDM gate request timed out")?
    }

    pub async fn open_rdp(&self) -> Result<(quinn::SendStream, quinn::RecvStream)> {
        ensure!(
            self.authorized.initialized(),
            "verify robot identity and authorize first"
        );
        timeout(NEGOTIATE, async {
            let (mut send, mut recv) = self.inner.open_bi().await?;
            send.write_all(&[DESKTOP]).await?;
            let mut reply = [0; 1];
            recv.read_exact(&mut reply).await?;
            match reply[0] {
                OK => Ok((send, recv)),
                UNAVAILABLE => bail!("remote desktop backend is unavailable on the robot"),
                DENIED => bail!("desktop access denied"),
                _ => bail!("unsupported desktop gateway response"),
            }
        })
        .await
        .context("desktop backend open timed out")?
    }

    pub async fn serve_local(&self, listener: TcpListener) -> Result<()> {
        ensure!(
            listener.local_addr()?.ip().is_loopback(),
            "viewer socket must bind to localhost"
        );
        ensure!(
            self.authorized.initialized(),
            "verify robot identity and authorize first"
        );
        let mut clients = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                reason = self.inner.closed() => bail!("robot link closed: {reason}"),
                Some(result) = clients.join_next(), if !clients.is_empty() => { result??; }
                accept = listener.accept(), if clients.len() < 4 => {
                    let (tcp, addr) = accept?;
                    if addr.ip().is_loopback() {
                        let connection = self.clone();
                        clients.spawn(async move {
                            let (send, recv) = connection.open_rdp().await?;
                            forward(tcp, send, recv).await
                        });
                    }
                }
            }
        }
    }
}
