use crate::pins::Pins;
use anyhow::{anyhow, ensure, Context, Result};
use simba_link::Peer;
use simba_transport::{
    client::{self, Connection},
    identity::normalize_pin,
    DEFAULT_PORT,
};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub addr: SocketAddr,
    alias: String,
    advertised: Option<String>,
}

impl From<&Peer> for Target {
    fn from(p: &Peer) -> Self {
        Self {
            name: p.name.clone(),
            addr: p.addr,
            alias: p.addr.to_string(),
            advertised: normalize_pin(&p.id).ok(),
        }
    }
}

pub async fn resolve(input: &str) -> Result<Target> {
    let name = input.trim();
    ensure!(!name.is_empty(), "enter a robot address");
    let addr = if let Ok(socket) = name.parse::<SocketAddr>() {
        socket
    } else if let Ok(ip) = name.parse::<IpAddr>() {
        SocketAddr::new(ip, DEFAULT_PORT)
    } else {
        let destination = if name.contains(':') {
            name.to_owned()
        } else {
            format!("{name}:{DEFAULT_PORT}")
        };
        tokio::net::lookup_host(destination)
            .await
            .context("invalid robot address")?
            .next()
            .ok_or_else(|| anyhow!("no address found for {name}"))?
    };
    ensure!(
        addr.port() != 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast(),
        "invalid destination address"
    );
    Ok(Target {
        name: name.into(),
        addr,
        alias: name.to_lowercase(),
        advertised: None,
    })
}

pub async fn scan(seconds: Duration) -> Result<Vec<Peer>> {
    Ok(tokio::task::spawn_blocking(move || simba_link::discover(seconds)).await??)
}

pub enum Approval {
    Ready(Connection),
    Confirm(String),
}

pub async fn prepare(target: &Target, supplied: Option<&str>) -> Result<Approval> {
    let pins = Pins::open()?;
    let supplied = supplied.map(normalize_pin).transpose()?;
    // A USB port can serve a different robot on each insertion. Its address is not an identity.
    let may_be_usb = simba_link::is_direct(target.addr);
    let saved = if may_be_usb {
        None
    } else {
        pins.expected(&target.alias)?
    };
    if let (Some(old), Some(new)) = (&saved, &supplied) {
        ensure!(
            old == new,
            "the specified fingerprint conflicts with the saved robot identity"
        );
    }
    let expected = saved.as_deref().or(supplied.as_deref());
    let connection = client::connect(target.addr, expected).await?;
    let actual = connection.fingerprint();
    if let Some(advertised) = &target.advertised {
        ensure!(
            advertised == actual,
            "discovery identity does not match the connected robot"
        );
    }

    let direct = may_be_usb
        && match (connection.local_addr(), target.addr) {
            (SocketAddr::V6(local), SocketAddr::V6(remote)) => {
                local.ip().is_unicast_link_local()
                    && remote.scope_id() != 0
                    && (local.scope_id() == 0 || local.scope_id() == remote.scope_id())
                    && simba_link::is_direct(target.addr)
            }
            _ => false,
        };
    if !direct && expected.is_none() && !pins.known(actual)? {
        return Ok(Approval::Confirm(actual.to_owned()));
    }
    // Serialize trust before sending any device proof, including simultaneous GUI/CLI use.
    pins.remember((!direct).then_some(target.alias.as_str()), actual)?;
    connection.authorize().await?;
    Ok(Approval::Ready(connection))
}
