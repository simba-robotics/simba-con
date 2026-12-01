//! A physical-seat grant exposes four typed display operations to the authenticated desktop client.
use super::{client::Connection, DISPLAY, NEGOTIATE, OK, UNAVAILABLE};
use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Mutex,
    time::timeout,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    List,
    Create,
    Fixed {
        output: String,
        size: String,
    },
    Switch {
        from: String,
        to: String,
        size: String,
    },
}

impl Command {
    pub fn args(&self) -> Result<Vec<String>> {
        fn name(s: &str) -> Result<String> {
            ensure!(
                !s.is_empty()
                    && s.len() <= 128
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                "invalid output name"
            );
            Ok(s.into())
        }
        fn mode(s: &str) -> Result<String> {
            let (w, h) = s
                .split_once('x')
                .context("resolution must be WIDTHxHEIGHT")?;
            let (w, h) = (w.parse::<u32>()?, h.parse::<u32>()?);
            ensure!(
                (1..=16384).contains(&w) && (1..=16384).contains(&h),
                "invalid resolution"
            );
            Ok(format!("{w}x{h}"))
        }
        Ok(match self {
            Self::List => vec!["list".into()],
            Self::Create => vec!["create".into()],
            Self::Fixed { output, size } => vec!["fixed".into(), name(output)?, mode(size)?],
            Self::Switch { from, to, size } => {
                vec!["switch".into(), name(from)?, name(to)?, mode(size)?]
            }
        })
    }
}

pub async fn write<T: Serialize>(stream: &mut (impl AsyncWrite + Unpin), value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 65_536, "display message too large");
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}
pub async fn read<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let size = stream.read_u32().await? as usize;
    ensure!(
        (1..=65_536).contains(&size),
        "invalid display message length"
    );
    let mut buf = vec![0; size];
    stream.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

#[derive(Clone)]
pub struct DisplayControl(Arc<Mutex<(quinn::SendStream, quinn::RecvStream)>>);

pub async fn attach(conn: &Connection, ticket: &str) -> Result<DisplayControl> {
    ensure!(conn.is_authorized(), "device approval required");
    let secret = hex::decode(ticket.trim()).context("invalid display ticket")?;
    ensure!(secret.len() == 32, "expected a 64-digit display ticket");
    timeout(NEGOTIATE, async {
        let (mut send, mut recv) = conn.raw().open_bi().await?;
        let mut req = vec![DISPLAY];
        req.extend(secret);
        send.write_all(&req).await?;
        ensure!(
            recv.read_u8().await? == OK,
            "invalid or expired display grant"
        );
        Ok(DisplayControl(Arc::new(Mutex::new((send, recv)))))
    })
    .await
    .context("display grant handshake timed out")?
}

impl DisplayControl {
    pub async fn request(&self, cmd: Command) -> Result<String> {
        cmd.args()?;
        let mut pair = self.0.lock().await;
        let (send, recv) = &mut *pair;
        match timeout(Duration::from_secs(25), async {
            write(send, &cmd).await?;
            let result: std::result::Result<String, String> = read(recv).await?;
            result.map_err(anyhow::Error::msg)
        })
        .await
        {
            Ok(r) => r,
            Err(_) => {
                let _ = send.reset(1u32.into());
                let _ = recv.stop(1u32.into());
                anyhow::bail!("seat operation timed out; reconnect the display grant")
            }
        }
    }
}

pub(crate) async fn forward(mut send: quinn::SendStream, receive: quinn::RecvStream) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let mut recv = receive;
        let mut secret = [0; 32];
        timeout(NEGOTIATE, recv.read_exact(&mut secret)).await??;
        if let Ok(Ok(mut agent)) = timeout(
            NEGOTIATE,
            crate::grant::connect(crate::grant::Kind::Display, &secret),
        )
        .await
        {
            send.write_all(&[OK]).await?;
            let mut streams = tokio::io::join(recv, send);
            tokio::io::copy_bidirectional(&mut agent, &mut streams).await?;
            return Ok(());
        }
    }
    #[cfg(not(target_os = "linux"))]
    drop(receive);
    send.write_all(&[UNAVAILABLE]).await?;
    send.finish()?;
    Ok(())
}
