//! Physical-seat display operations in an authenticated robot desktop.
pub use crate::control::{read, write};
use crate::{
    client::Connection,
    control::{self, Channel, Scope},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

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

#[derive(Clone)]
pub struct DisplayControl(Channel);

pub async fn attach(conn: &Connection, ticket: &str) -> Result<DisplayControl> {
    Ok(DisplayControl(
        control::attach(conn, ticket, Scope::Display).await?,
    ))
}

impl DisplayControl {
    pub async fn request(&self, cmd: Command) -> Result<String> {
        cmd.args()?;
        self.0.request(&cmd).await
    }
}
