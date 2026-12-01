//! Simba protocol v1. Device trust permits a connection to the desktop login screen;
//! the desktop backend remains responsible for authenticating the operating-system user.
pub mod client;
mod control;
pub mod display;
#[cfg(target_os = "linux")]
pub mod grant;
pub mod identity;
pub mod media;
pub mod server;
pub mod units;

use std::time::Duration;
pub const DEFAULT_PORT: u16 = 47918;
const ALPN: &[u8] = b"simba-desktop/1";
const AUTH: u8 = 1;
const DESKTOP: u8 = 2;
const MEDIA: u8 = 3;
const DISPLAY: u8 = 4;
const GDM_PRELOGIN: u8 = 5;
const UNITS: u8 = 6;
const OK: u8 = 0;
const DENIED: u8 = 1;
const UNAVAILABLE: u8 = 2;
const NEGOTIATE: Duration = Duration::from_secs(10);

fn transport_config() -> quinn::TransportConfig {
    let mut transport = quinn::TransportConfig::default();
    transport.max_concurrent_uni_streams(0u32.into());
    transport.max_concurrent_bidi_streams(8u32.into());
    transport.datagram_receive_buffer_size(Some(256 * 1024));
    transport.datagram_send_buffer_size(256 * 1024);
    transport.keep_alive_interval(Some(Duration::from_secs(5)));
    transport.max_idle_timeout(Some(Duration::from_secs(25).try_into().unwrap()));
    transport
}

fn challenge(connection: &quinn::Connection) -> anyhow::Result<[u8; 32]> {
    let mut challenge = [0u8; 32];
    connection
        .export_keying_material(&mut challenge, b"simba-client-identity-v1", b"rdp")
        .map_err(|_| anyhow::anyhow!("TLS identity binding unavailable"))?;
    Ok(challenge)
}

async fn forward(
    tcp: tokio::net::TcpStream,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
) -> anyhow::Result<()> {
    tcp.set_nodelay(true)?;
    let mut streams = tokio::io::join(recv, send);
    let mut tcp = tcp;
    tokio::io::copy_bidirectional(&mut tcp, &mut streams).await?;
    Ok(())
}
