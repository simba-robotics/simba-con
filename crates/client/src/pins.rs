//! Keep identity pins across interface changes and serialize concurrent enrollments.
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
struct Database {
    trusted: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
}

pub struct Pins(PathBuf);

impl Pins {
    pub fn open() -> Result<Self> {
        Ok(Self(simba_transport::identity::state_dir()?))
    }

    fn locked<T>(&self, action: impl FnOnce(&mut Database) -> Result<(T, bool)>) -> Result<T> {
        fs::create_dir_all(&self.0)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join("trusted-robots.lock"))?;
        lock.lock_exclusive()?;
        let path = self.0.join("trusted-robots.json");
        let mut db = match File::open(&path) {
            Ok(file) => serde_json::from_reader(file).context("invalid robot trust database")?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Database::default(),
            Err(e) => return Err(e.into()),
        };
        let (result, changed) = action(&mut db)?;
        if changed {
            let mut tmp = NamedTempFile::new_in(&self.0)?;
            serde_json::to_writer_pretty(&mut tmp, &db)?;
            tmp.flush()?;
            tmp.as_file().sync_all()?;
            tmp.persist(&path)?;
            sync_directory(&self.0)?;
        }
        Ok(result)
    }

    pub fn expected(&self, alias: &str) -> Result<Option<String>> {
        self.locked(|db| Ok((db.aliases.get(alias).cloned(), false)))
    }

    pub fn known(&self, pin: &str) -> Result<bool> {
        self.locked(|db| Ok((db.trusted.contains(pin), false)))
    }

    pub fn remember(&self, alias: Option<&str>, pin: &str) -> Result<()> {
        let pin = simba_transport::identity::normalize_pin(pin)?;
        self.locked(|db| {
            let mut changed = db.trusted.insert(pin.clone());
            if let Some(alias) = alias {
                if let Some(old) = db.aliases.get(alias) {
                    ensure!(old == &pin, "robot identity changed for {alias}. Verify the new identity before forgetting the old fingerprint");
                } else {
                    db.aliases.insert(alias.into(), pin);
                    changed = true;
                }
            }
            Ok(((), changed))
        })
    }

    pub fn forget(&self, pin: &str) -> Result<()> {
        let pin = simba_transport::identity::normalize_pin(pin)?;
        self.locked(|db| {
            let changed = db.trusted.remove(&pin);
            db.aliases.retain(|_, value| value != &pin);
            Ok(((), changed))
        })
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}
#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflicting_concurrent_enrollments_never_replace_a_pin() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_owned();
        let jobs: Vec<_> = ['a', 'b']
            .into_iter()
            .map(|ch| {
                let path = path.clone();
                std::thread::spawn(move || {
                    Pins(path).remember(Some("robot.local"), &ch.to_string().repeat(64))
                })
            })
            .collect();
        let accepted = jobs
            .into_iter()
            .map(|j| j.join().unwrap())
            .filter(Result::is_ok)
            .count();
        assert_eq!(accepted, 1);
        let pins = Pins(path);
        let old = pins.expected("robot.local").unwrap().unwrap();
        assert!(pins.known(&old).unwrap());
        pins.forget(&old).unwrap();
        assert_eq!(pins.expected("robot.local").unwrap(), None);
    }
}
