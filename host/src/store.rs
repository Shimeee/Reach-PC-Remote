//! What the PC remembers: its TLS identity and the phones allowed to connect.
//! The folder is readable by SYSTEM and administrators only (see setup.rs).

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// SHA-256 of the phone's 32-byte key; the key itself stays on the phone.
    key_hash: String,
}

pub struct Store {
    dir: PathBuf,
    pub phones: Vec<Phone>,
}

pub struct Identity {
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    /// What the phone pins: SHA-256 of the certificate, base64url.
    pub fingerprint: String,
}

pub fn random(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    SystemRandom::new().fill(&mut b).map_err(|_| anyhow!("no random source"))?;
    Ok(B64.encode(b))
}

fn hash(s: &[u8]) -> String {
    B64.encode(digest(&SHA256, s))
}

/// Compares without stopping at the first difference.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let phones = match std::fs::read(dir.join("phones.json")) {
            Ok(b) => serde_json::from_slice(&b).context("phones.json is damaged")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).context("phones.json"),
        };
        Ok(Store { dir: dir.into(), phones })
    }

    pub fn identity(&self) -> Result<Identity> {
        let (cp, kp) = (self.dir.join("cert.der"), self.dir.join("private.key"));
        if !(cp.exists() && kp.exists()) {
            let made = rcgen::generate_simple_self_signed(vec!["reach.local".into()])?;
            write(&kp, &made.signing_key.serialize_der())?;
            write(&cp, made.cert.der())?;
        }
        let cert = std::fs::read(cp)?;
        Ok(Identity {
            fingerprint: hash(&cert),
            cert: cert.into(),
            key: PrivatePkcs8KeyDer::from(std::fs::read(kp)?).into(),
        })
    }

    /// Adds a phone and returns its (id, key).
    pub fn add(&mut self, name: &str) -> Result<(String, String)> {
        let (id, key) = (random(9)?, random(32)?);
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let phone = Phone {
            id: id.clone(),
            name: if name.trim().is_empty() { "Phone".into() } else { name },
            key_hash: hash(key.as_bytes()),
        };
        self.phones.push(phone);
        self.save()?;
        Ok((id, key))
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        self.phones.retain(|p| p.id != id);
        self.save()
    }

    pub fn check(&self, id: &str, key: &str) -> Option<&Phone> {
        let h = hash(key.as_bytes());
        self.phones.iter().find(|p| p.id == id && same(&p.key_hash, &h))
    }

    fn save(&self) -> Result<()> {
        write(&self.dir.join("phones.json"), &serde_json::to_vec_pretty(&self.phones)?)
    }
}

/// Writes through a temporary file, so a power cut cannot leave half a file.
fn write(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).with_context(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_survive_a_restart_and_can_be_removed() {
        let dir = std::env::temp_dir().join(format!("reach-test-{}", random(6).unwrap()));
        let mut s = Store::open(&dir).unwrap();
        let (id, key) = s.add("Pixel\n7").unwrap();
        let print = s.identity().unwrap().fingerprint;

        let mut s = Store::open(&dir).unwrap();
        assert_eq!(s.identity().unwrap().fingerprint, print);
        assert_eq!(s.check(&id, &key).unwrap().name, "Pixel7");
        assert!(s.check(&id, "wrong").is_none());
        assert!(s.check("other", &key).is_none());
        assert!(!std::fs::read_to_string(dir.join("phones.json")).unwrap().contains(&key));

        s.remove(&id).unwrap();
        assert!(Store::open(&dir).unwrap().check(&id, &key).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
