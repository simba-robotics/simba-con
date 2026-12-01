//! Scoped grants for post-login session agents. Socket names never reveal their bearer tokens.
use anyhow::Result;
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const SECRET: usize = 32;
#[derive(Copy, Clone)]
pub enum Kind {
    Video,
    Display,
    Units,
}
impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Video => "h264",
            Self::Display => "display",
            Self::Units => "units",
        }
    }
}
fn random() -> Result<[u8; SECRET]> {
    let mut bytes = [0u8; SECRET];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("system randomness unavailable"))?;
    Ok(bytes)
}

fn message(role: u8, a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut data = vec![role];
    data.extend(a);
    data.extend(b);
    data
}

fn key(secret: &[u8]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret)
}
fn address(kind: Kind, secret: &[u8]) -> Result<std::os::unix::net::SocketAddr> {
    use std::os::linux::net::SocketAddrExt;
    let name = format!("simba.{}.{}", kind.label(), super::identity::sha256(secret));
    Ok(std::os::unix::net::SocketAddr::from_abstract_name(
        name.as_bytes(),
    )?)
}

pub struct Grant {
    listener: tokio::net::UnixListener,
    secret: [u8; SECRET],
}

impl Grant {
    pub fn bind(kind: Kind) -> Result<Self> {
        let secret = random()?;
        let listener = std::os::unix::net::UnixListener::bind_addr(&address(kind, &secret)?)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener: tokio::net::UnixListener::from_std(listener)?,
            secret,
        })
    }
    pub fn ticket(&self) -> String {
        hex::encode(self.secret)
    }

    pub async fn accept(self) -> Result<tokio::net::UnixStream> {
        loop {
            let (mut stream, _) = self.listener.accept().await?;
            let auth = async {
                let a = random()?;
                stream.write_all(&a).await?;
                let mut b = [0; SECRET];
                let mut proof = [0; 32];
                stream.read_exact(&mut b).await?;
                stream.read_exact(&mut proof).await?;
                let k = key(&self.secret);
                hmac::verify(&k, &message(1, &a, &b), &proof)
                    .map_err(|_| anyhow::anyhow!("invalid grant"))?;
                stream
                    .write_all(hmac::sign(&k, &message(2, &a, &b)).as_ref())
                    .await?;
                Ok::<_, anyhow::Error>(())
            };
            if matches!(
                tokio::time::timeout(Duration::from_secs(3), auth).await,
                Ok(Ok(()))
            ) {
                return Ok(stream);
            }
        }
    }
}

pub(crate) async fn connect(kind: Kind, secret: &[u8; 32]) -> Result<tokio::net::UnixStream> {
    let addr = address(kind, secret)?;
    let stream =
        tokio::task::spawn_blocking(move || std::os::unix::net::UnixStream::connect_addr(&addr))
            .await??;
    stream.set_nonblocking(true)?;
    let mut stream = tokio::net::UnixStream::from_std(stream)?;
    let mut a = [0; SECRET];
    stream.read_exact(&mut a).await?;
    let b = random()?;
    let k = key(secret);
    stream.write_all(&b).await?;
    stream
        .write_all(hmac::sign(&k, &message(1, &a, &b)).as_ref())
        .await?;
    let mut proof = [0; 32];
    stream.read_exact(&mut proof).await?;
    hmac::verify(&k, &message(2, &a, &b), &proof)
        .map_err(|_| anyhow::anyhow!("invalid session agent"))?;
    Ok(stream)
}
