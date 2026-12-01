//! Tools operating inside the logged-in desktop. The network broker never
//! passes display commands or credentials to this process.
pub mod display;

use std::{env, fs, path::Path, process::Command};

fn installed(name: &str) -> bool {
    let mut dirs = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
    dirs.extend(["/usr/sbin".into(), "/usr/bin".into()]);
    dirs.iter().any(|dir| dir.join(name).is_file())
}

fn service(name: &str) -> String {
    Command::new("systemctl")
        .args(["is-active", name])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| "unknown".to_owned(), |s| s.trim().to_owned())
}

/// Inspect installed capabilities without changing the host or reading secrets.
pub fn probe() -> String {
    let mut rows = vec![format!(
        "session type: {}",
        env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "not provided".into())
    )];
    for name in [
        "xrdp",
        "Xorg",
        "grdctl",
        "startplasma-x11",
        "startplasma-wayland",
        "kwin_wayland",
        "swaymsg",
        "xrandr",
    ] {
        rows.push(format!(
            "{name}: {}",
            if installed(name) {
                "installed"
            } else {
                "unavailable"
            }
        ));
    }
    for name in ["xrdp", "xrdp-sesman", "gnome-remote-desktop"] {
        rows.push(format!("{name}.service: {}", service(name)));
    }
    rows.push(format!(
        "xrdp PipeWire module autostart: {}",
        if Path::new("/etc/xdg/autostart/pipewire-xrdp.desktop").is_file() {
            "installed"
        } else {
            "not found in system XDG autostart"
        }
    ));
    rows.push(format!(
        "xorgxrdp config: {}",
        if Path::new("/etc/X11/xrdp/xorg.conf").is_file() {
            "installed"
        } else {
            "not found"
        }
    ));
    if let Ok(config) = fs::read_to_string("/etc/xrdp/xrdp.ini") {
        let listener = config
            .lines()
            .skip_while(|l| !l.trim().eq_ignore_ascii_case("[Globals]"))
            .skip(1)
            .take_while(|l| !l.trim().starts_with('['))
            .find_map(|l| {
                l.split_once('=')
                    .filter(|(k, _)| k.trim().eq_ignore_ascii_case("port"))
                    .map(|(_, v)| v.trim())
            });
        rows.push(format!(
            "xrdp configured IPv4 loopback listener: {}",
            if matches!(listener, Some("tcp://127.0.0.1:3389" | "tcp://.:3389")) {
                "yes"
            } else {
                "no / unknown; configure the backend"
            }
        ));
    }
    if let Ok(output) = Command::new("ss")
        .args(["-lHnt", "sport", "=", ":3389"])
        .output()
    {
        if output.status.success() {
            let rendered = String::from_utf8_lossy(&output.stdout);
            let endpoints: Vec<_> = rendered
                .lines()
                .filter_map(|s| s.split_whitespace().nth(3))
                .collect();
            rows.push(format!(
                "actual RDP TCP listeners: {}",
                if endpoints.is_empty() {
                    "none".into()
                } else {
                    endpoints.join(", ")
                }
            ));
        }
    }
    rows.join("\n")
}
