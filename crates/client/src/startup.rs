//! Per-user login registration for the installed native client.
use anyhow::Result;
use clap::ValueEnum;
use std::fs;

#[derive(Clone, Copy, ValueEnum)]
pub enum Setting {
    Enable,
    Disable,
    Status,
}

// The first GUI launch registers only once. Later launches preserve OS-level removals.
pub fn registration(setting: Option<Setting>) -> Result<bool> {
    use fs2::FileExt;
    let dir = simba_transport::identity::state_dir()?;
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("login-registration.lock"))?;
    lock.lock_exclusive()?;
    let marker = dir.join("login-registration-initialized");
    let registered = platform::registered()?;
    let requested = match setting {
        Some(Setting::Enable) => true,
        Some(Setting::Disable) => false,
        Some(Setting::Status) => return Ok(registered),
        None if marker.try_exists()? => return Ok(registered),
        None => true,
    };
    if requested != registered {
        platform::set(requested)?;
    }
    fs::write(marker, b"1\n")?;
    Ok(requested)
}

#[cfg(windows)]
mod platform {
    use anyhow::{ensure, Context, Result};
    use std::{ffi::OsString, os::windows::process::CommandExt, path::PathBuf, process::Command};

    fn registry() -> Result<Command> {
        let system = std::env::var_os("SystemRoot").context("missing Windows system directory")?;
        let mut cmd = Command::new(PathBuf::from(system).join(r"System32\reg.exe"));
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        Ok(cmd)
    }
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Simba Connect";
    pub fn registered() -> Result<bool> {
        Ok(registry()?
            .args(["query", KEY, "/v", NAME])
            .output()?
            .status
            .success())
    }
    pub fn set(enabled: bool) -> Result<()> {
        let output = if enabled {
            let mut command = OsString::from("\"");
            command.push(std::env::current_exe()?);
            command.push("\" gui");
            registry()?
                .args(["add", KEY, "/v", NAME, "/t", "REG_SZ", "/d"])
                .arg(command)
                .arg("/f")
                .output()?
        } else if registered()? {
            registry()?
                .args(["delete", KEY, "/v", NAME, "/f"])
                .output()?
        } else {
            return Ok(());
        };
        ensure!(
            output.status.success(),
            "could not update Windows login setting: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::{Context, Result};
    use std::{fs, io::Write, path::PathBuf};
    fn plist() -> Result<PathBuf> {
        let home = std::env::var_os("HOME").context("missing macOS home directory")?;
        Ok(PathBuf::from(home).join("Library/LaunchAgents/org.simba.connect.plist"))
    }
    pub fn registered() -> Result<bool> {
        Ok(plist()?.try_exists()?)
    }
    pub fn set(enabled: bool) -> Result<()> {
        let path = plist()?;
        if !enabled {
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
            return Ok(());
        }
        let exe = std::env::current_exe()?;
        let text = exe
            .to_str()
            .context("invalid application path")?
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let dir = path.parent().context("invalid LaunchAgents directory")?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        writeln!(
            file,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>org.simba.connect</string>
<key>ProgramArguments</key><array><string>{text}</string><string>gui</string></array>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>RunAtLoad</key><true/>
</dict></plist>"#
        )?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}
