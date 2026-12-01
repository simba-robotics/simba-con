//! Link-local DNS-SD and physically identified point-to-point USB links.
mod topology;
use if_addrs::get_if_addrs;
use mdns_sd::{instance_name_unescaped, ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::{
    collections::BTreeMap,
    io,
    net::{Ipv6Addr, SocketAddr, SocketAddrV6},
    time::{Duration, Instant},
};
pub use topology::{diagnostics, direct_peer, is_direct};

pub const DEFAULT_PORT: u16 = 47918;
pub const SERVICE_TYPE: &str = "_simba-con._udp.local.";
const SERVER_LL: Ipv6Addr = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Peer {
    pub name: String,
    /// An unverified DNS-SD hint. Empty for directly discovered fixed endpoints.
    pub id: String,
    pub addr: SocketAddr,
    pub direct: bool,
}

struct Daemon(ServiceDaemon);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub struct Advertisement {
    daemon: Daemon,
    fullname: String,
}
impl Drop for Advertisement {
    fn drop(&mut self) {
        if let Ok(rx) = self.daemon.0.unregister(&self.fullname) {
            let _ = rx.recv_timeout(Duration::from_millis(300));
        }
    }
}

pub fn advertise(name: &str, id: &str, port: u16) -> io::Result<Advertisement> {
    let label: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(24)
        .collect();
    if label.is_empty() || name.is_empty() || name.len() > 63 || port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid mDNS device ID, name or port",
        ));
    }
    let hostname = format!("simba-{label}.local.");
    let properties = [("id", id), ("v", "1")];
    let info = ServiceInfo::new(SERVICE_TYPE, name, &hostname, (), port, &properties[..])
        .map_err(io::Error::other)?
        .enable_addr_auto();
    let fullname = info.get_fullname().to_owned();
    let daemon = Daemon(ServiceDaemon::new().map_err(io::Error::other)?);
    daemon
        .0
        .set_ip_check_interval(1)
        .map_err(io::Error::other)?;
    daemon.0.register(info).map_err(io::Error::other)?;
    Ok(Advertisement { daemon, fullname })
}

fn socket_addr(addr: &ScopedIp, port: u16) -> Option<SocketAddr> {
    match addr {
        ScopedIp::V4(a) if !a.addr().is_unspecified() && !a.addr().is_multicast() => {
            Some(SocketAddr::new((*a.addr()).into(), port))
        }
        ScopedIp::V6(a) if !a.addr().is_unspecified() && !a.addr().is_multicast() => {
            let index = if a.addr().is_unicast_link_local() {
                let index = a.scope_id().index;
                if index == 0 {
                    return None;
                }
                index
            } else {
                0
            };
            Some(SocketAddr::V6(SocketAddrV6::new(*a.addr(), port, 0, index)))
        }
        _ => None,
    }
}

/// Bounded browse. Repeating this call reflects additions, removals and replugged ports.
/// The returned name/ID are hints until the transport authenticates the peer.
pub fn discover(timeout: Duration) -> io::Result<Vec<Peer>> {
    let net = get_if_addrs()?;
    let links = topology::client_links(&net);
    let mut found = BTreeMap::new();
    let start = Instant::now();
    let mut browse = || -> io::Result<()> {
        let daemon = Daemon(ServiceDaemon::new().map_err(io::Error::other)?);
        let events = daemon.0.browse(SERVICE_TYPE).map_err(io::Error::other)?;
        while let Some(left) = timeout.checked_sub(start.elapsed()) {
            let event = match events.recv_timeout(left) {
                Ok(e) => e,
                Err(_) => break,
            };
            match event {
                ServiceEvent::ServiceResolved(info) => {
                    if info.get_port() == 0 || info.get_property_val_str("v") != Some("1") {
                        continue;
                    }
                    let name = instance_name_unescaped(info.get_fullname());
                    let id = info.get_property_val_str("id").unwrap_or_default();
                    let mut candidates: Vec<_> = info
                        .get_addresses()
                        .iter()
                        .filter_map(|a| socket_addr(a, info.get_port()))
                        .filter(|addr| !addr.ip().is_loopback())
                        .map(|addr| Peer {
                            direct: topology::scope(addr).is_some_and(|i| links.contains_key(&i)),
                            addr,
                            name: name.clone(),
                            id: id.to_owned(),
                        })
                        .collect();
                    // One row per service, preferring a scoped dedicated link, then LAN IPv4.
                    candidates.sort_by_key(|p| (!p.direct, p.addr.is_ipv6(), p.addr));
                    if let Some(peer) = candidates.into_iter().next() {
                        found.insert(info.get_fullname().to_owned(), peer);
                    }
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    found.remove(&fullname);
                }
                _ => (),
            }
        }
        Ok(())
    };
    let result = browse();
    let mut peers: Vec<_> = found.into_values().collect();
    // Point-to-point PPP commonly lacks multicast. The Simba NCM setup and both
    // PPP profiles reserve this address for the SBC. Never guess on a LAN.
    for (index, (name, fixed_endpoint)) in links {
        if !fixed_endpoint || peers.iter().any(|p| topology::scope(p.addr) == Some(index)) {
            continue;
        }
        peers.push(Peer {
            name: format!("USB ({name})"),
            id: String::new(),
            addr: SocketAddr::V6(SocketAddrV6::new(SERVER_LL, DEFAULT_PORT, 0, index)),
            direct: true,
        });
    }
    if peers.is_empty() {
        result?;
    }
    peers.sort_by_key(|p| (!p.direct, p.name.clone(), p.addr));
    Ok(peers)
}
