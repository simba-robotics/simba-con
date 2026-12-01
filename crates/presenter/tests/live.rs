use simba_presenter::Desktop;
use std::time::{Duration, Instant};

/// Run against a local disposable backend or a Simba client tunnel using scripts/smoke-rdp.py.
#[test]
#[ignore = "requires a real RDP backend and the installed native presenter"]
fn real_rdp_frame_and_input() {
    let endpoint = std::env::var("SIMBA_TEST_RDP_ADDR").expect("set the RDP test endpoint");
    let desktop = Desktop::start(vec![
        format!("/v:{endpoint}"),
        "/size:1024x768".into(),
        "/cert:ignore".into(),
        "/sec:tls".into(),
        "/log-level:ERROR".into(),
    ])
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(frame) = desktop.latest_frame() {
            assert!(frame.width > 0 && frame.height > 0);
            assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
            desktop.pointer(40, 50, 0x0800);
            desktop.key(0x1e, false, true);
            desktop.key(0x1e, false, false);
            desktop.text('界');
            eprintln!("received native RDP frame {}×{}", frame.width, frame.height);
            break;
        }
        assert!(
            desktop.status().is_none(),
            "RDP worker ended: {:?}",
            desktop.status()
        );
        assert!(Instant::now() < deadline, "no decoded frame arrived");
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// In the disposable test session, reply to "host-text-check" with "robot-text-check" in CLIPBOARD.
#[test]
#[ignore = "requires the clipboard responder in a disposable PAM-authenticated Xorg session"]
fn embedded_clipboard_round_trip() {
    let endpoint = std::env::var("SIMBA_TEST_RDP_ADDR").unwrap();
    let password =
        std::fs::read_to_string(std::env::var("SIMBA_TEST_PASSWORD_FILE").unwrap()).unwrap();
    let view = Desktop::start(vec![
        format!("/v:{endpoint}"),
        "/sec:tls".into(),
        "/cert:ignore".into(),
        "/u:simbarobot".into(),
        format!("/p:{}", password.trim_end()),
        "/size:1024x768".into(),
        "/clipboard:files-to:off".into(),
        "/log-level:ERROR".into(),
    ])
    .unwrap();
    view.offer_clipboard("host-text-check");
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if view.take_clipboard().as_deref() == Some("robot-text-check") {
            return;
        }
        assert!(view.status().is_none(), "viewer ended: {:?}", view.status());
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("no reply from the remote clipboard responder");
}
