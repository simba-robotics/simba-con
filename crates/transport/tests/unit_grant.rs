#![cfg(target_os = "linux")]

use anyhow::Result;
use simba_transport::{
    client, display,
    grant::{Grant, Kind},
    identity::{ClientIdentity, ServerIdentity},
    server,
    units::{Request, UnitControl},
};
use std::{os::fd::OwnedFd, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{process::Command, time::timeout};

#[tokio::test]
async fn authorized_device_uses_a_single_scoped_unit_grant() -> Result<()> {
    let state = tempfile::tempdir()?;
    let device = tempfile::tempdir()?;
    let identity = ServerIdentity::load(state.path())?;
    let client_id = ClientIdentity::load(device.path())?.fingerprint();
    let endpoint = server::listen("127.0.0.1:0".parse()?, &identity)?;
    let addr = endpoint.local_addr()?;
    let gateway = tokio::spawn(server::run(
        endpoint.clone(),
        "127.0.0.1:3389".parse()?,
        Arc::new(move |_, _, peer| Ok(peer == client_id)),
    ));

    let grant = Grant::bind(Kind::Units)?;
    let ticket = grant.ticket();
    let worker = tokio::spawn(async move {
        let socket = grant.accept().await?.into_std()?;
        socket.set_nonblocking(false)?;
        // Exercise the installed protocol handler. Only systemd state is faked,
        // so the test never starts, enables or inspects a host service.
        let fixture = r#"
import sys
from unittest.mock import patch
sys.path.insert(0, sys.argv[1])
import services
name = 'fixture.service'
boot = 'disabled'
def systemctl(*args):
    global boot
    assert args[-2:] == ('--', name), args
    if args[0] == 'show':
        if '--property=NeedDaemonReload' in args:
            return 'no\n'
        return f'Id={name}\nLoadState=loaded\nActiveState=inactive\nUnitFileState={boot}\n'
    if args[0] == 'cat':
        return '[Install]\nWantedBy=multi-user.target\n'
    assert args[0] in ('enable', 'disable') and len(args) == 3, args
    boot = 'enabled' if args[0] == 'enable' else 'disabled'
    return ''
with patch.object(services, 'systemctl', side_effect=systemctl):
    services.serve(sys.stdin.buffer, sys.stdout.buffer, [name])
"#;
        let settings = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/server-settings");
        let status = Command::new("python3")
            .args(["-I", "-B", "-c", fixture])
            .arg(settings)
            .stdin(Stdio::from(OwnedFd::from(socket.try_clone()?)))
            .stdout(Stdio::from(OwnedFd::from(socket)))
            .kill_on_drop(true)
            .status()
            .await?;
        anyhow::ensure!(status.success(), "unit grant test worker failed");
        Ok::<_, anyhow::Error>(())
    });

    let denied_device = tempfile::tempdir()?;
    let denied =
        client::connect_with_state(addr, Some(&identity.fingerprint()), denied_device.path())
            .await?;
    assert!(denied.authorize().await.is_err());
    assert!(UnitControl::attach(&denied, &ticket).await.is_err());

    let conn =
        client::connect_with_state(addr, Some(&identity.fingerprint()), device.path()).await?;
    assert!(UnitControl::attach(&conn, &ticket).await.is_err());
    conn.authorize().await?;
    assert!(UnitControl::attach(&conn, &"00".repeat(32)).await.is_err());
    assert!(display::attach(&conn, &ticket).await.is_err());
    for kind in [Kind::Display, Kind::Video] {
        let other = Grant::bind(kind)?;
        assert!(UnitControl::attach(&conn, &other.ticket()).await.is_err());
    }

    let control = UnitControl::attach(&conn, &ticket).await?;
    let initial = control.request(&Request::List).await?;
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].name, "fixture.service");
    assert_eq!(initial[0].boot, "disabled");
    assert!(control
        .request(&Request::SetBoot {
            name: "outside.service".into(),
            enabled: true,
        })
        .await
        .is_err());
    for enabled in [true, false] {
        let rows = control
            .request(&Request::SetBoot {
                name: "fixture.service".into(),
                enabled,
            })
            .await?;
        assert_eq!(rows[0].boot, if enabled { "enabled" } else { "disabled" });
        assert_eq!(control.request(&Request::List).await?[0].boot, rows[0].boot);
        assert_eq!(rows[0].active, "inactive");
    }
    assert!(UnitControl::attach(&conn, &ticket).await.is_err());
    drop(control);
    drop(conn);
    endpoint.close(0u32.into(), b"test complete");
    timeout(Duration::from_secs(5), worker).await???;
    gateway.await??;
    Ok(())
}
