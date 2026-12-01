//! Length-bounded, session-scoped control streams multiplexed alongside RDP.
use crate::{client::Connection, DISPLAY, NEGOTIATE, OK, UNAVAILABLE, UNITS};
use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Mutex,
    time::timeout,
};

#[derive(Clone, Copy)]
pub(crate) enum Scope {
    Display,
    Units,
}
impl Scope {
    fn opcode(self) -> u8 {
        match self {
            Self::Display => DISPLAY,
            Self::Units => UNITS,
        }
    }
    #[cfg(target_os = "linux")]
    fn kind(self) -> crate::grant::Kind {
        match self {
            Self::Display => crate::grant::Kind::Display,
            Self::Units => crate::grant::Kind::Units,
        }
    }
}
pub async fn write<T: Serialize>(stream: &mut (impl AsyncWrite + Unpin), value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 65_536, "control message too large");
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}
pub async fn read<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let size = stream.read_u32().await? as usize;
    ensure!(
        (1..=65_536).contains(&size),
        "invalid control message length"
    );
    let mut buf = vec![0; size];
    stream.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

#[derive(Clone)]
pub(crate) struct Channel(Arc<Mutex<(quinn::SendStream, quinn::RecvStream)>>);

pub(crate) async fn attach(conn: &Connection, ticket: &str, scope: Scope) -> Result<Channel> {
    ensure!(conn.is_authorized(), "device approval required");
    let secret = hex::decode(ticket.trim()).context("invalid control ticket")?;
    ensure!(secret.len() == 32, "expected a 64-digit control ticket");
    timeout(NEGOTIATE, async {
        let (mut send, mut recv) = conn.raw().open_bi().await?;
        let mut req = vec![scope.opcode()];
        req.extend(secret);
        send.write_all(&req).await?;
        ensure!(
            recv.read_u8().await? == OK,
            "invalid or expired control ticket"
        );
        Ok(Channel(Arc::new(Mutex::new((send, recv)))))
    })
    .await
    .context("control grant handshake timed out")?
}

impl Channel {
    pub(crate) async fn request<T: Serialize, R: DeserializeOwned>(&self, cmd: &T) -> Result<R> {
        let mut pair = self.0.lock().await;
        let (send, recv) = &mut *pair;
        match timeout(Duration::from_secs(25), async {
            write(send, cmd).await?;
            let result: std::result::Result<R, String> = read(recv).await?;
            result.map_err(anyhow::Error::msg)
        })
        .await
        {
            Ok(r) => r,
            Err(_) => {
                let _ = send.reset(1u32.into());
                let _ = recv.stop(1u32.into());
                anyhow::bail!("control operation timed out; reconnect with a new ticket")
            }
        }
    }
}

pub(crate) async fn forward(
    mut send: quinn::SendStream,
    receive: quinn::RecvStream,
    scope: Scope,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let mut recv = receive;
        let mut secret = [0; 32];
        timeout(NEGOTIATE, recv.read_exact(&mut secret)).await??;
        if let Ok(Ok(mut agent)) =
            timeout(NEGOTIATE, crate::grant::connect(scope.kind(), &secret)).await
        {
            send.write_all(&[OK]).await?;
            let mut streams = tokio::io::join(recv, send);
            tokio::io::copy_bidirectional(&mut agent, &mut streams).await?;
            return Ok(());
        }
    }
    #[cfg(not(target_os = "linux"))]
    drop((receive, scope));
    send.write_all(&[UNAVAILABLE]).await?;
    send.finish()?;
    Ok(())
}
