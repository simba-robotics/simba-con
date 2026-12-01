use anyhow::{bail, Context, Result};
use directories::ProjectDirs;
use rcgen::{generate_simple_self_signed, CertifiedKey};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub fn state_dir() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("SIMBA_STATE_DIR") {
        return Ok(path.into());
    }
    let project = ProjectDirs::from("org", "Simba", "Simba Connect")
        .context("missing user data directory")?;
    Ok(project.data_local_dir().into())
}

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn normalize_pin(pin: &str) -> Result<String> {
    let pin = pin.trim().replace(':', "").to_ascii_lowercase();
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("expected a 64-digit SHA-256 fingerprint");
    }
    Ok(pin)
}

/// An identity must never change on concurrent first starts, a partial write, or a parse error.
fn load_or_create<T: for<'a> Deserialize<'a> + Serialize>(
    path: &Path,
    create: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let read = || -> Result<T> {
        let file = fs::File::open(path)?;
        serde_json::from_reader(file).context("invalid stored identity; restore the original file")
    };
    match fs::metadata(path) {
        Ok(_) => return read(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let parent = path.parent().context("identity has no parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let value = create()?;
    serde_json::to_writer(&mut temp, &value)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(path) {
        Ok(_) => Ok(value),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => read(),
        Err(error) => Err(error.error.into()),
    }
}

#[derive(Serialize, Deserialize)]
pub struct ServerIdentity {
    pub(crate) certificate: Vec<u8>,
    pub(crate) private_key: Vec<u8>,
}

impl ServerIdentity {
    pub fn load(dir: &Path) -> Result<Self> {
        load_or_create(&dir.join("server-identity.json"), || {
            let CertifiedKey { cert, key_pair } =
                generate_simple_self_signed(vec!["simba.local".into()])?;
            Ok(Self {
                certificate: cert.der().to_vec(),
                private_key: key_pair.serialize_der(),
            })
        })
    }

    pub fn fingerprint(&self) -> String {
        sha256(&self.certificate)
    }
}

pub struct ClientIdentity(Ed25519KeyPair);

impl ClientIdentity {
    pub fn load(dir: &Path) -> Result<Self> {
        let encoded: Vec<u8> = load_or_create(&dir.join("client-device-key.json"), || {
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .map(|key| key.as_ref().to_vec())
                .map_err(|_| anyhow::anyhow!("unable to generate device key"))
        })?;
        Ok(Self(Ed25519KeyPair::from_pkcs8(&encoded).map_err(
            |_| anyhow::anyhow!("invalid stored device key"),
        )?))
    }
    pub(crate) fn sign(&self, bytes: &[u8]) -> Vec<u8> {
        self.0.sign(bytes).as_ref().into()
    }
    pub fn public_key(&self) -> &[u8] {
        self.0.public_key().as_ref()
    }
    pub fn fingerprint(&self) -> String {
        sha256(self.public_key())
    }
}
