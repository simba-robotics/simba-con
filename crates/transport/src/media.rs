//! A logged-in Linux user grants access to exactly one capture stream.
//! Local Unix socket names are hashes, never bearer secrets. Both ends prove
//! possession of the grant before capture starts.
use super::{client::Connection, DENIED, MEDIA, NEGOTIATE, OK, UNAVAILABLE};
use anyhow::{bail, ensure, Context, Result};
use ring::hmac;

use tokio::io::AsyncReadExt;
#[cfg(target_os = "linux")]
use tokio::io::AsyncWriteExt;

const SECRET: usize = 32;
const TAG: usize = 8;
pub const MAX_PACKET: usize = 1100;

pub fn valid_size(w: u32, h: u32) -> bool {
    w >= 64
        && h >= 64
        && w <= 4096
        && h <= 4096
        && w.is_multiple_of(2)
        && h.is_multiple_of(2)
        && u64::from(w) * u64::from(h) <= 8_847_360
}

fn packet_tag(secret: &[u8]) -> [u8; TAG] {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), b"simba-rtp-v1").as_ref()[..TAG]
        .try_into()
        .unwrap()
}

#[cfg(target_os = "linux")]
pub struct Source(super::grant::Grant);
#[cfg(target_os = "linux")]
impl Source {
    pub fn bind() -> Result<Self> {
        Ok(Self(super::grant::Grant::bind(super::grant::Kind::Video)?))
    }
    pub fn ticket(&self) -> String {
        self.0.ticket()
    }
    pub async fn accept(self, w: u32, h: u32) -> Result<tokio::net::UnixStream> {
        ensure!(valid_size(w, h), "unsupported video dimensions");
        let mut stream = self.0.accept().await?;
        stream.write_u32(w).await?;
        stream.write_u32(h).await?;
        Ok(stream)
    }
}
#[cfg(target_os = "linux")]
pub(crate) async fn forward_stream(
    conn: &quinn::Connection,
    send: &mut quinn::SendStream,
    recv: &mut quinn::RecvStream,
) -> Result<()> {
    let mut secret = [0; SECRET];
    tokio::time::timeout(NEGOTIATE, recv.read_exact(&mut secret)).await??;
    let open = async {
        let mut stream = super::grant::connect(super::grant::Kind::Video, &secret).await?;
        let (w, h) = (stream.read_u32().await?, stream.read_u32().await?);
        ensure!(valid_size(w, h), "invalid video size");
        Ok::<_, anyhow::Error>((stream, w, h))
    };
    let (mut source, w, h) = match tokio::time::timeout(NEGOTIATE, open).await {
        Ok(Ok(value)) => value,
        _ => {
            send.write_all(&[UNAVAILABLE]).await?;
            send.finish()?;
            return Ok(());
        }
    };
    let mut header = vec![OK];
    header.extend(w.to_be_bytes());
    header.extend(h.to_be_bytes());
    send.write_all(&header).await?;
    let tag = packet_tag(&secret);
    let max_size = conn
        .max_datagram_size()
        .context("peer has disabled QUIC datagrams")?;
    let mut packet = vec![0; MAX_PACKET + TAG];
    packet[..TAG].copy_from_slice(&tag);
    let forward = async {
        loop {
            let size = usize::from(source.read_u16().await?);
            ensure!(
                (12..=MAX_PACKET).contains(&size) && size + TAG <= max_size,
                "RTP packet exceeds negotiated MTU"
            );
            source.read_exact(&mut packet[TAG..TAG + size]).await?;
            conn.send_datagram(packet[..TAG + size].to_vec().into())?;
        }
        #[allow(unreachable_code)]
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! {
        result = forward => result?,
        _ = recv.read_u8() => (),
        _ = send.stopped() => (),
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn forward_stream(
    _: &quinn::Connection,
    send: &mut quinn::SendStream,
    _: &mut quinn::RecvStream,
) -> Result<()> {
    send.write_all(&[UNAVAILABLE]).await?;
    send.finish()?;
    Ok(())
}

pub struct VideoChannel {
    conn: quinn::Connection,
    _control: quinn::SendStream,
    life: quinn::RecvStream,
    tag: [u8; TAG],
    pub width: u32,
    pub height: u32,
}

impl VideoChannel {
    pub async fn next_packet(&mut self) -> Result<Vec<u8>> {
        loop {
            tokio::select! {
                _ = self.life.read_u8() => bail!("capture source closed"),
                data = self.conn.read_datagram() => {
                    let data = data?;
                    if data.len() > TAG && data[..TAG] == self.tag { return Ok(data[TAG..].to_vec()); }
                }
            }
        }
    }
}

pub async fn subscribe(connection: &Connection, ticket: &str) -> Result<VideoChannel> {
    ensure!(
        connection.is_authorized(),
        "verify robot identity and authorize first"
    );
    let secret: [u8; SECRET] = hex::decode(ticket.trim())
        .context("invalid video ticket")?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected a 64-digit video ticket"))?;
    let conn = connection.raw().clone();
    let handshake = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        let mut request = vec![MEDIA];
        request.extend(secret);
        send.write_all(&request).await?;
        match recv.read_u8().await? {
            OK => (),
            DENIED => bail!("a video stream is already active"),
            _ => bail!("video ticket is invalid, expired, or unavailable on this robot"),
        }
        let (w, h) = (recv.read_u32().await?, recv.read_u32().await?);
        ensure!(valid_size(w, h), "unexpected video dimensions");
        Ok(VideoChannel {
            conn: conn.clone(),
            _control: send,
            life: recv,
            tag: packet_tag(&secret),
            width: w,
            height: h,
        })
    };
    tokio::time::timeout(NEGOTIATE, handshake)
        .await
        .context("video negotiation timed out")?
}
