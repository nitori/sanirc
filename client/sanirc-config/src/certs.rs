//! `certs.toml`: the client certificate library. Networks pick one by id
//! (`client_cert` in `networks.toml`); the server knows it by its
//! fingerprint (CertFP, SASL EXTERNAL).
//!
//! Two kinds: **generated** ones, whose PEM (certificate and private key)
//! lives in the password store like a password ([`SecretKind::ClientCert`]),
//! and **files** the user added, referenced by path and never copied. This
//! file only holds the index: names, kinds, paths and fingerprints.

use std::path::{Path, PathBuf};

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};

use crate::secret_store::{SecretKind, Secrets};

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertsFile {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub cert: Vec<CertEntry>,
}

fn version() -> u32 {
    VERSION
}

impl Default for CertsFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            cert: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertEntry {
    /// Stable, unique: the first 16 hex digits of the fingerprint.
    pub id: String,
    /// Shown in lists.
    pub name: String,
    pub kind: CertKind,
    /// The PEM file, for `kind = "file"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// SHA-256 of the certificate, lowercase hex: what servers see.
    pub fingerprint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CertKind {
    /// Made by sanirc; kept in the password store.
    Generated,
    /// A PEM file of the user's.
    File,
}

impl CertsFile {
    pub fn find(&self, id: &str) -> Option<&CertEntry> {
        self.cert.iter().find(|c| c.id == id)
    }

    /// The ids of generated certificates: their PEMs are in the password
    /// store, and move with the passwords.
    pub fn generated_ids(&self) -> impl Iterator<Item = &str> {
        self.cert
            .iter()
            .filter(|c| c.kind == CertKind::Generated)
            .map(|c| c.id.as_str())
    }

    /// Add an entry. Refused if one with the same certificate is there.
    pub fn add(&mut self, entry: CertEntry) -> Result<(), String> {
        if let Some(old) = self.find(&entry.id) {
            return Err(format!(
                "This certificate is in the list already, as {}.",
                old.name
            ));
        }
        self.cert.push(entry);
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Option<CertEntry> {
        let index = self.cert.iter().position(|c| c.id == id)?;
        Some(self.cert.remove(index))
    }

    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        match self.cert.iter_mut().find(|c| c.id == id) {
            Some(entry) => {
                entry.name = name.to_string();
                true
            }
            None => false,
        }
    }

    /// Write the whole file (machine-managed, like the state files).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        let text = format!("{HEADER}{body}");
        crate::write_atomic(path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

const HEADER: &str = "\
# sanirc's client certificates (Settings → Certificates). Generated ones are
# kept in the password store; files stay where they are.
";

/// A new self-signed certificate: ECDSA P-256, `name` as its common name,
/// valid for a very long time (servers match it by fingerprint, not by
/// date). Returns the PEM (certificate, then private key) and its entry.
pub fn generate(name: &str) -> Result<(String, CertEntry), String> {
    let key =
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
    let mut params =
        rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, name);
    params.distinguished_name = dn;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    let fingerprint = fingerprint_der(cert.der());
    let pem = format!("{}{}", cert.pem(), key.serialize_pem());
    let entry = CertEntry {
        id: id_for(&fingerprint),
        name: name.to_string(),
        kind: CertKind::Generated,
        path: None,
        fingerprint,
    };
    Ok((pem, entry))
}

/// The fingerprint of the first certificate in `pem`, which must also hold
/// a private key. (Whether the key belongs to the certificate is checked by
/// the TLS driver, `sanirc_net::ClientCert::from_pem`.)
pub fn inspect(pem: &[u8]) -> Result<String, String> {
    let first = CertificateDer::pem_slice_iter(pem)
        .next()
        .ok_or("There is no certificate in it.")?
        .map_err(|e| format!("The certificate can't be read: {e}"))?;
    PrivateKeyDer::from_pem_slice(pem).map_err(|_| {
        "There is no private key in it (the certificate and its key must be in one PEM file)."
            .to_string()
    })?;
    Ok(fingerprint_der(&first))
}

/// An entry for a PEM file of the user's, read now to take its fingerprint.
pub fn file_entry(path: &Path, name: &str) -> Result<CertEntry, String> {
    let pem = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let fingerprint = inspect(&pem).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(CertEntry {
        id: id_for(&fingerprint),
        name: name.to_string(),
        kind: CertKind::File,
        path: Some(path.to_path_buf()),
        fingerprint,
    })
}

/// The PEM to present in the TLS handshake: from the password store (while
/// it is locked, an error) or the file.
pub fn load_pem(entry: &CertEntry, secrets: &Secrets) -> Result<Vec<u8>, String> {
    match entry.kind {
        CertKind::Generated => match secrets.get(&entry.id, SecretKind::ClientCert)? {
            Some(pem) => Ok(pem.into_bytes()),
            None => Err(format!(
                "the client certificate {} is missing from the password store",
                entry.name
            )),
        },
        CertKind::File => {
            let path = entry.path.as_deref().ok_or("no file")?;
            std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
        }
    }
}

/// SHA-256 of a DER certificate, lowercase hex.
pub fn fingerprint_der(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// `aa:bb:…` in upper case, the way most tools show a fingerprint.
pub fn fingerprint_colons(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

fn id_for(fingerprint: &str) -> String {
    fingerprint.chars().take(16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_store::{MemoryStore, SecretStore};

    #[test]
    fn generated_certificates() {
        let (pem, entry) = generate("alice").unwrap();
        assert_eq!(entry.kind, CertKind::Generated);
        assert_eq!(entry.fingerprint.len(), 64);
        assert_eq!(entry.id, entry.fingerprint[..16]);
        assert_eq!(inspect(pem.as_bytes()).unwrap(), entry.fingerprint);
        let (_, other) = generate("alice").unwrap();
        assert_ne!(other.fingerprint, entry.fingerprint, "a new key each time");

        let store = MemoryStore::default();
        let secrets = Secrets::new(Some(&store));
        assert!(load_pem(&entry, &secrets).is_err(), "not stored yet");
        store.set(&entry.id, SecretKind::ClientCert, &pem).unwrap();
        assert_eq!(load_pem(&entry, &secrets).unwrap(), pem.as_bytes());
        assert!(load_pem(&entry, &Secrets::new(None)).is_err(), "locked");
    }

    #[test]
    fn files() {
        let dir = std::env::temp_dir().join(format!("sanirc-certs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pem, generated) = generate("me").unwrap();
        let path = dir.join("me.pem");
        std::fs::write(&path, &pem).unwrap();
        let entry = file_entry(&path, "From a file").unwrap();
        assert_eq!(entry.fingerprint, generated.fingerprint);
        assert_eq!(entry.kind, CertKind::File);
        assert_eq!(
            load_pem(&entry, &Secrets::new(None)).unwrap(),
            pem.as_bytes()
        );

        // A certificate alone is not enough.
        let cert_only: String = pem
            .split_inclusive('\n')
            .take_while(|l| !l.contains("PRIVATE"))
            .collect();
        std::fs::write(&path, cert_only).unwrap();
        assert!(file_entry(&path, "x").unwrap_err().contains("private key"));
        std::fs::write(&path, "nothing").unwrap();
        assert!(
            file_entry(&path, "x")
                .unwrap_err()
                .contains("no certificate")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_list() {
        let (_, a) = generate("a").unwrap();
        let mut file = CertsFile::default();
        file.add(a.clone()).unwrap();
        assert!(file.add(a.clone()).unwrap_err().contains("already"));
        assert!(file.rename(&a.id, "renamed"));
        assert_eq!(
            file.generated_ids().collect::<Vec<_>>(),
            vec![a.id.as_str()]
        );
        let text = toml::to_string(&file).unwrap();
        let back: CertsFile = toml::from_str(&text).unwrap();
        assert_eq!(back, file);
        assert_eq!(file.remove(&a.id).unwrap().name, "renamed");
        assert!(file.find(&a.id).is_none());
    }

    #[test]
    fn colons() {
        assert_eq!(fingerprint_colons("ab01ff"), "AB:01:FF");
    }
}
