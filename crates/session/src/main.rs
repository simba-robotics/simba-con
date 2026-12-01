use std::{
    env,
    process::{Command, ExitCode},
};

const HELP: &str = "simba-session doctor
simba-session setup-xrdp [--desktop xfce|plasma-x11|plasma-wayland-nested] [--apply]
simba-session rdp-firewall
simba-session setup-gnome ABSOLUTE_CERT_PEM ABSOLUTE_KEY_PEM
simba-session display list
simba-session display create
simba-session display provision WIDTHxHEIGHT [WIDTHxHEIGHT ...] (GNOME, next login)
simba-session display unprovision (GNOME, next login)
simba-session evdi /dev/dri/cardN WIDTHxHEIGHT (foreground)
simba-session display fixed OUTPUT WIDTHxHEIGHT
simba-session display switch FROM TO WIDTHxHEIGHT

Run display commands as the owner inside the target desktop. Sway creates a
virtual output when its compositor has a headless backend. Xorg uses the
outputs already exposed by RandR. setup-xrdp configures a dedicated distro
xrdp/sesman installation and previews changes unless --apply is supplied.";

fn execute(args: &[String]) -> Result<String, String> {
    match args {
        [] => Ok(HELP.into()),
        [s] if matches!(s.as_str(), "--help" | "-h" | "help") => Ok(HELP.into()),
        [s] if s == "rdp-firewall" => Ok(include_str!("../setup/simba-rdp-loopback.nft")
            .trim_end()
            .into()),
        [s] if s == "doctor" => Ok(simba_session::probe()),
        #[cfg(target_os = "linux")]
        [s, rest @ ..] if s == "evdi" => {
            use std::os::unix::process::CommandExt;
            let error = Command::new("/usr/bin/python3")
                .args(["-I", "-c", include_str!("../setup/evdi.py")])
                .args(rest)
                .exec();
            Err(error.to_string())
        }
        [s, rest @ ..] if s == "display" => simba_session::display::dispatch(rest),
        [s, rest @ ..] if s == "setup-xrdp" => {
            let status = Command::new("/usr/bin/python3")
                .args(["-I", "-c", include_str!("../setup/xrdp.py")])
                .env(
                    "SIMBA_PLASMA_WRAPPER",
                    include_str!("../setup/plasma-wayland.sh"),
                )
                .args(rest)
                .status()
                .map_err(|e| format!("Python 3 is required to configure distro xrdp: {e}"))?;
            if !status.success() {
                return Err(format!("setup failed ({status})"));
            }
            Ok(String::new())
        }
        [s, rest @ ..] if s == "setup-gnome" => {
            let status = Command::new("/bin/sh")
                .args(["-c", include_str!("../setup/gnome.sh"), "simba-session"])
                .args(rest)
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .status()
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("GNOME setup failed ({status})"));
            }
            Ok(String::new())
        }
        _ => Err(format!("unknown command\n{HELP}")),
    }
}
fn main() -> ExitCode {
    match execute(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(output) => {
            if !output.is_empty() {
                println!("{output}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
