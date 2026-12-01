use if_addrs::{get_if_addrs, Interface};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
};

// Linux alone can be the robot endpoint. Other operating systems produce
// only the port variants their native topology APIs can identify.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Port {
    GadgetServer,
    GadgetClient,
    ManagedClient,
    ManagedServer,
    UsbBridge,
    Thunderbolt,
    DbcServer,
    DbcClient,
}

pub(crate) fn scope(addr: SocketAddr) -> Option<u32> {
    match addr {
        SocketAddr::V6(a) if a.ip().is_unicast_link_local() && a.scope_id() != 0 => {
            Some(a.scope_id())
        }
        _ => None,
    }
}

pub(crate) fn client_links(net: &[Interface]) -> BTreeMap<u32, (String, bool)> {
    let mut links = BTreeMap::new();
    let mut seen = HashSet::new();
    for iface in net.iter().filter(|i| i.ip().is_ipv6() && i.is_link_local()) {
        let Some(idx) = iface.index else { continue };
        if !seen.insert(idx) {
            continue;
        }
        if let Some(
            port @ (Port::GadgetClient
            | Port::ManagedClient
            | Port::UsbBridge
            | Port::Thunderbolt
            | Port::DbcClient),
        ) = platform::port(&iface.name, idx)
        {
            let fixed_endpoint = matches!(port, Port::GadgetClient | Port::DbcClient);
            links.insert(idx, (iface.name.clone(), fixed_endpoint));
        }
    }
    links
}

/// Classify the selected route using OS-owned interface topology. Scope ID is
/// mandatory so an identically named device on Wi-Fi cannot trigger USB trust.
pub fn is_direct(remote: SocketAddr) -> bool {
    let Some(index) = scope(remote) else {
        return false;
    };
    let Ok(sock) = UdpSocket::bind("[::]:0") else {
        return false;
    };
    if sock.connect(remote).is_err() {
        return false;
    }
    let Ok(local) = sock.local_addr() else {
        return false;
    };
    get_if_addrs().unwrap_or_default().iter().any(|iface| {
        iface.index == Some(index)
            && iface.ip() == local.ip()
            && matches!(
                platform::port(&iface.name, index),
                Some(
                    Port::GadgetClient
                        | Port::ManagedClient
                        | Port::UsbBridge
                        | Port::Thunderbolt
                        | Port::DbcClient
                )
            )
    })
}

/// Authorize a *specific* server connection. Require the local destination,
/// remote link-local scope and operating system's dedicated port to agree.
pub fn direct_peer(local: IpAddr, remote: SocketAddr) -> bool {
    let Some(index) = scope(remote) else {
        return false;
    };
    if !matches!(local, IpAddr::V6(ip) if ip.is_unicast_link_local()) {
        return false;
    }
    get_if_addrs().unwrap_or_default().iter().any(|iface| {
        iface.index == Some(index)
            && iface.ip() == local
            && matches!(
                platform::port(&iface.name, index),
                Some(
                    Port::GadgetServer
                        | Port::ManagedServer
                        | Port::UsbBridge
                        | Port::Thunderbolt
                        | Port::DbcServer
                )
            )
    })
}

pub fn diagnostics() -> io::Result<Vec<String>> {
    let mut lines = platform::diagnostics();
    let mut net = get_if_addrs()?;
    net.sort_by_key(|i| (i.index, i.ip()));
    let mut ports = BTreeMap::new();
    for iface in net.iter().filter(|i| !i.is_loopback()) {
        let idx = iface.index.unwrap_or_default();
        let port = ports
            .entry(idx)
            .or_insert_with(|| platform::port(&iface.name, idx));
        lines.push(format!(
            "{} (index {}) {}  {}",
            iface.name,
            idx,
            iface.ip(),
            port.map(|p| format!("{p:?}"))
                .unwrap_or_else(|| "LAN".into())
        ));
    }
    Ok(lines)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::Port;
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    fn read(path: impl AsRef<Path>) -> String {
        fs::read_to_string(path)
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    fn entries(path: impl AsRef<Path>) -> Vec<PathBuf> {
        fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| d.path())
            .collect()
    }

    // configfs records which gadget actually owns this netdev. A function
    // directory alone might exist even though its controller is unbound.
    fn active_ncm(name: &str) -> bool {
        // This project creates this specific gadget. Vendor composite gadgets
        // might attach their network interface to a bridge; those are LAN.
        let root = Path::new("/sys/kernel/config/usb_gadget/simba");
        let udc = read(root.join("UDC"));
        !udc.is_empty()
            && read(Path::new("/sys/class/udc").join(udc).join("state")) == "configured"
            && root.join("configs/c.1/ncm.simba").is_symlink()
            && read(root.join("functions/ncm.simba/ifname")) == name
    }

    pub fn port(name: &str, index: u32) -> Option<Port> {
        let net = Path::new("/sys/class/net").join(name);
        if net.join("master").exists()
            || net.join("bridge").exists()
            || read(net.join("ifindex")).parse::<u32>().ok() != Some(index)
            || read(net.join("carrier")) != "1"
        {
            return None;
        }
        // Read-only evidence supplied by root-run systemd helpers. The index
        // changes on device recreation, and the live carrier/master checks
        // above also apply to these paths.
        let runtime = Path::new("/run/simba-link");
        let marker = read(runtime.join(format!("managed-{index}")));
        let registered = Path::new("/etc/simba-connect/dedicated-links");
        if marker == format!("server {name}") && registered.join(format!("server-{name}")).is_file()
        {
            return Some(Port::ManagedServer);
        }
        if marker == format!("client {name}") && registered.join(format!("client-{name}")).is_file()
        {
            return Some(Port::ManagedClient);
        }
        let ncm = read(runtime.join("ncm"));
        let mut fields = ncm.split_whitespace();
        let ncm_index = fields.next().and_then(|i| i.parse::<u32>().ok());
        let ncm_name = fields.next();
        let udc = fields.next();
        let bound = udc
            .filter(|s| !s.contains('/') && *s != "." && *s != "..")
            .is_some_and(|s| {
                read(Path::new("/sys/class/udc").join(s).join("state")) == "configured"
            });
        if (ncm_index == Some(index) && ncm_name == Some(name) && bound) || active_ncm(name) {
            return Some(Port::GadgetServer);
        }
        if read(net.join("type")) == "512" {
            // A root-run pppd hook writes the live ifindex only for the verified
            // DbC TTY. A recycled pppN name without a matching index fails closed.
            let stamp = read(Path::new("/run/simba-link").join(format!("dbc-{index}")));
            return match stamp.as_str() {
                "server" => Some(Port::DbcServer),
                "client" => Some(Port::DbcClient),
                _ => None,
            };
        }
        let device = fs::canonicalize(net.join("device")).ok()?;
        let driver = fs::canonicalize(device.join("driver")).ok()?;
        let driver = driver.file_name()?.to_str()?;
        if matches!(driver, "thunderbolt-net" | "thunderbolt_net") {
            return Some(Port::Thunderbolt);
        }
        let usb = device.ancestors().find(|p| p.join("idVendor").exists())?;
        if read(usb.join("idVendor")) == "067b"
            && read(usb.join("idProduct")) == "27a5"
            && driver == "rndis_host"
        {
            return Some(Port::UsbBridge);
        }
        if driver == "cdc_ncm" && read(usb.join("product")) == "Simba Direct NCM" {
            return Some(Port::GadgetClient);
        }
        None
    }

    pub fn diagnostics() -> Vec<String> {
        let mut lines = Vec::new();
        for udc in entries("/sys/class/udc") {
            lines.push(format!(
                "UDC {}  {}",
                udc.display(),
                read(udc.join("state"))
            ));
        }
        if lines.is_empty() {
            lines.push("UDC unavailable; check board device role and data connector".into());
        }
        let mut dbcs = 0;
        for dev in entries("/sys/bus/pci/devices") {
            if dev.join("dbc").is_file() {
                dbcs += 1;
                lines.push(format!(
                    "xHCI DbC {}  {}",
                    dev.display(),
                    read(dev.join("dbc"))
                ));
            }
        }
        if dbcs == 0 {
            lines.push("No runtime xHCI DbC control found on PCI".into());
        }
        lines
    }
}

#[cfg(windows)]
mod platform {
    use super::Port;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    pub fn port(_name: &str, index: u32) -> Option<Port> {
        // ifIndex comes from GetAdaptersAddresses, not from a discovery record.
        let script = include_str!("../deploy/windows-topology.ps1")
            .replace("SIMBA_IFINDEX", &index.to_string());
        let system = std::env::var_os("SystemRoot")?;
        let shell = std::path::PathBuf::from(system)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let out = Command::new(shell)
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x08000000)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        match std::str::from_utf8(&out.stdout).ok()?.trim() {
            "gadget" => Some(Port::GadgetClient),
            "bridge" => Some(Port::UsbBridge),
            "usb4" => Some(Port::Thunderbolt),
            _ => None,
        }
    }
    pub fn diagnostics() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::Port;
    use plist::{Dictionary, Value};
    use std::process::Command;
    // Start at USB devices and walk their interface children. A marketing
    // name from networksetup or from a different USB device is insufficient.
    fn search(nodes: &[Value], name: &str, mut matched: bool) -> bool {
        for node in nodes {
            let Some(d) = node.as_dictionary() else {
                continue;
            };
            let saved = matched;
            if d.contains_key("idVendor") && d.contains_key("idProduct") {
                // USB interfaces may repeat the parent's IDs without its device
                // string. Start a new match at a physical device boundary.
                if let Some(product) = text(d, "USB Product Name") {
                    matched = product == "Simba Direct NCM";
                } else if text(d, "IOObjectClass").is_some_and(|c| c.contains("HostDevice")) {
                    matched = false;
                }
            }
            if matched && text(d, "BSD Name") == Some(name) {
                return true;
            }
            if let Some(children) = d.get("IORegistryEntryChildren").and_then(Value::as_array) {
                if search(children, name, matched) {
                    return true;
                }
            }
            matched = saved;
        }
        false
    }
    fn text<'a>(d: &'a Dictionary, key: &str) -> Option<&'a str> {
        d.get(key)?.as_string()
    }
    pub fn port(name: &str, _index: u32) -> Option<Port> {
        let out = Command::new("/usr/sbin/ioreg")
            .args(["-a", "-r", "-c", "IOUSBHostDevice", "-l"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let tree = Value::from_reader_xml(&out.stdout[..]).ok()?;
        search(tree.as_array()?, name, false).then_some(Port::GadgetClient)
    }
    pub fn diagnostics() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::Port;
    pub fn port(_: &str, _: u32) -> Option<Port> {
        None
    }
    pub fn diagnostics() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unscoped_and_lan_addresses_are_never_direct() {
        for s in ["127.0.0.1:1", "[fe80::1]:1", "[::1]:1", "[2001:db8::1%2]:1"] {
            let remote = s.parse().unwrap();
            assert!(scope(remote).is_none());
            assert!(!is_direct(remote));
            assert!(!direct_peer("fe80::1".parse().unwrap(), remote));
        }
    }
}
