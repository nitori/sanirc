//! `secrets.encrypted.toml`: the password store unlocked with a master
//! password (`docs/client/configuration/storage.md#encrypted-file`).
//!
//! The file is TOML: the key derivation's parameters and the salt in clear,
//! the passwords as a `secrets.toml` document encrypted with
//! XChaCha20-Poly1305 under a key that argon2id derives from the master
//! password. The header fields are the associated data, so changing any of
//! them makes decryption fail.
//!
//! Deriving the key is slow on purpose; [`NewKey::derive`] and
//! [`EncryptedStore::unlock`] belong on a background thread. Everything else
//! is quick: the key is kept (wiped on drop) and every write encrypts again
//! with a fresh nonce.

use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::edit::set_secret_in;
use crate::secret_store::{SecretKind, SecretStore};
use crate::secrets::SecretsFile;

const FORMAT_VERSION: u32 = 1;
const KDF: &str = "argon2id";
const CIPHER: &str = "xchacha20poly1305";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 24;

const HEADER: &str = "# sanirc passwords, encrypted with the master password \
(Settings → Passwords).\n\
# docs/client/configuration/storage.md describes the format.\n";

/// argon2id costs: memory in KiB, passes, lanes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfCost {
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl KdfCost {
    /// 64 MiB, 3 passes: a fraction of a second on a desktop.
    pub const DEFAULT: Self = Self {
        m_cost: 64 * 1024,
        t_cost: 3,
        p_cost: 1,
    };

    /// The cheapest argon2 allows, for tests.
    pub const TEST: Self = Self {
        m_cost: Params::MIN_M_COST,
        t_cost: Params::MIN_T_COST,
        p_cost: 1,
    };

    /// Refuse costs nobody would choose, so a doctored file can't make
    /// unlocking run out of memory or take forever before failing.
    fn check(self) -> Result<Self, String> {
        let sane = self.m_cost <= 4 * 1024 * 1024 && self.t_cost <= 64 && self.p_cost <= 64;
        if sane {
            Ok(self)
        } else {
            Err("unreasonable key derivation costs".into())
        }
    }
}

/// A key derived from a master password, with the salt and costs that made it.
pub struct NewKey {
    cost: KdfCost,
    salt: [u8; SALT_LEN],
    key: Zeroizing<[u8; 32]>,
}

impl NewKey {
    /// Slow: run it off the UI thread.
    pub fn derive(password: &str) -> Result<Self, String> {
        Self::derive_with(password, KdfCost::DEFAULT)
    }

    pub fn derive_with(password: &str, cost: KdfCost) -> Result<Self, String> {
        let mut salt = [0u8; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|e| format!("no random numbers: {e}"))?;
        let key = derive(password, &salt, cost)?;
        Ok(Self { cost, salt, key })
    }
}

impl fmt::Debug for NewKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewKey")
            .field("cost", &self.cost)
            .finish_non_exhaustive()
    }
}

fn derive(password: &str, salt: &[u8], cost: KdfCost) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(cost.m_cost, cost.t_cost, cost.p_cost, Some(32))
        .map_err(|e| format!("key derivation parameters: {e}"))?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|e| format!("key derivation: {e}"))?;
    Ok(key)
}

/// The file as written.
#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    kdf: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt: String,
    cipher: String,
    nonce: String,
    data: String,
}

/// The associated data: every header field, so none can be changed unnoticed.
fn associated_data(f: &FileFormat) -> String {
    format!(
        "sanirc-secrets\nversion={}\nkdf={}\nm_cost={}\nt_cost={}\np_cost={}\nsalt={}\ncipher={}\n",
        f.version, f.kdf, f.m_cost, f.t_cost, f.p_cost, f.salt, f.cipher
    )
}

/// Why the file couldn't be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnlockError {
    /// Decryption failed: the password is wrong, or the file was changed.
    Wrong,
    /// The file can't be read or isn't one of ours.
    File(String),
}

impl fmt::Display for UnlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wrong => f.write_str("Wrong master password, or the file is damaged."),
            Self::File(e) => f.write_str(e),
        }
    }
}

struct Keyed {
    cost: KdfCost,
    salt: [u8; SALT_LEN],
    key: Zeroizing<[u8; 32]>,
}

/// The unlocked store. Dropping it forgets the key and the passwords.
pub struct EncryptedStore {
    path: PathBuf,
    keyed: RefCell<Keyed>,
    /// The decrypted document (`secrets.toml` schema).
    text: RefCell<Zeroizing<String>>,
    parsed: RefCell<SecretsFile>,
}

impl EncryptedStore {
    /// Make an empty store at `path` (replacing any file there).
    pub fn create(path: &Path, key: NewKey) -> Result<Self, String> {
        let store = Self {
            path: path.to_path_buf(),
            keyed: RefCell::new(Keyed {
                cost: key.cost,
                salt: key.salt,
                key: key.key,
            }),
            text: RefCell::new(Zeroizing::new(String::new())),
            parsed: RefCell::new(SecretsFile::default()),
        };
        store.write()?;
        Ok(store)
    }

    /// Open `path` with the master password. Slow: run it off the UI thread.
    pub fn unlock(path: &Path, password: &str) -> Result<Self, UnlockError> {
        let file_error = |e: String| UnlockError::File(format!("{}: {e}", path.display()));
        let text = std::fs::read_to_string(path).map_err(|e| file_error(e.to_string()))?;
        let file: FileFormat = toml::from_str(&text).map_err(|e| file_error(e.to_string()))?;
        if file.version != FORMAT_VERSION || file.kdf != KDF || file.cipher != CIPHER {
            return Err(file_error(format!(
                "unsupported format (version {}, {}, {})",
                file.version, file.kdf, file.cipher
            )));
        }
        let cost = KdfCost {
            m_cost: file.m_cost,
            t_cost: file.t_cost,
            p_cost: file.p_cost,
        }
        .check()
        .map_err(file_error)?;
        let decode = |field: &str, value: &str, len: usize| {
            B64.decode(value)
                .ok()
                .filter(|v| len == 0 || v.len() == len)
                .ok_or_else(|| file_error(format!("`{field}` is not valid")))
        };
        let salt: [u8; SALT_LEN] = decode("salt", &file.salt, SALT_LEN)?
            .try_into()
            .expect("checked length");
        let nonce = decode("nonce", &file.nonce, NONCE_LEN)?;
        let data = decode("data", &file.data, 0)?;
        let key = derive(password, &salt, cost).map_err(file_error)?;
        let cipher = XChaCha20Poly1305::new_from_slice(key.as_ref()).expect("a 32-byte key");
        let aad = associated_data(&file);
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &XNonce::try_from(nonce.as_slice()).expect("checked length"),
                    Payload {
                        msg: &data,
                        aad: aad.as_bytes(),
                    },
                )
                .map_err(|_| UnlockError::Wrong)?,
        );
        let plain = Zeroizing::new(
            String::from_utf8(plain.to_vec()).map_err(|_| file_error("not UTF-8".into()))?,
        );
        let parsed: SecretsFile =
            toml::from_str(&plain).map_err(|e| file_error(format!("contents: {e}")))?;
        Ok(Self {
            path: path.to_path_buf(),
            keyed: RefCell::new(Keyed { cost, salt, key }),
            text: RefCell::new(plain),
            parsed: RefCell::new(parsed),
        })
    }

    /// Encrypt the passwords under a new master password (and salt).
    pub fn rekey(&self, key: NewKey) -> Result<(), String> {
        let old = self.keyed.replace(Keyed {
            cost: key.cost,
            salt: key.salt,
            key: key.key,
        });
        self.write().inspect_err(|_| {
            self.keyed.replace(old);
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Encrypt the document with a fresh nonce and replace the file.
    fn write(&self) -> Result<(), String> {
        let keyed = self.keyed.borrow();
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| format!("no random numbers: {e}"))?;
        let mut file = FileFormat {
            version: FORMAT_VERSION,
            kdf: KDF.into(),
            m_cost: keyed.cost.m_cost,
            t_cost: keyed.cost.t_cost,
            p_cost: keyed.cost.p_cost,
            salt: B64.encode(keyed.salt),
            cipher: CIPHER.into(),
            nonce: B64.encode(nonce),
            data: String::new(),
        };
        let aad = associated_data(&file);
        let cipher = XChaCha20Poly1305::new_from_slice(keyed.key.as_ref()).expect("a 32-byte key");
        let text = self.text.borrow();
        let data = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: text.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "encryption failed".to_string())?;
        file.data = B64.encode(data);
        let body = toml::to_string(&file).map_err(|e| e.to_string())?;
        crate::write_private(&self.path, &format!("{HEADER}{body}"))
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn edit(&self, network: &str, kind: SecretKind, value: Option<&str>) -> Result<(), String> {
        let new = Zeroizing::new(set_secret_in(&self.text.borrow(), network, kind, value)?);
        let parsed: SecretsFile = toml::from_str(&new).map_err(|e| e.to_string())?;
        let old_text = self.text.replace(new);
        let old_parsed = self.parsed.replace(parsed);
        self.write().inspect_err(|_| {
            self.text.replace(old_text);
            self.parsed.replace(old_parsed);
        })
    }
}

impl SecretStore for EncryptedStore {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        Ok(self.parsed.borrow().get(network, kind).map(str::to_string))
    }

    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
        self.edit(network, kind, Some(value))
    }

    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String> {
        if self.parsed.borrow().get(network, kind).is_none() {
            return Ok(());
        }
        self.edit(network, kind, None)
    }

    fn entries(&self) -> Option<Vec<(String, SecretKind)>> {
        Some(self.parsed.borrow().entries())
    }

    fn discard_if_empty(&self) -> Result<(), String> {
        if self.parsed.borrow().entries().is_empty() {
            match std::fs::remove_file(&self.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", self.path.display())),
            }
        }
        Ok(())
    }
}

impl fmt::Debug for EncryptedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sanirc-enc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("secrets.encrypted.toml")
    }

    fn key(pw: &str) -> NewKey {
        NewKey::derive_with(pw, KdfCost::TEST).unwrap()
    }

    const SASL: SecretKind = SecretKind::SaslPassword;

    #[test]
    fn round_trip() {
        let path = temp_file("round-trip");
        let store = EncryptedStore::create(&path, key("master")).unwrap();
        store.set("Libera", SASL, "hunter2").unwrap();
        store.set("OFTC", SecretKind::ServerPassword, "pw").unwrap();
        drop(store);

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("hunter2") && !text.contains("Libera"),
            "{text}"
        );
        let file: FileFormat = toml::from_str(&text).expect("the file is TOML");
        assert_eq!((file.kdf.as_str(), file.cipher.as_str()), (KDF, CIPHER));

        let store = EncryptedStore::unlock(&path, "master").unwrap();
        assert_eq!(
            store.get("libera", SASL).unwrap().as_deref(),
            Some("hunter2")
        );
        assert_eq!(store.entries().unwrap().len(), 2);
        store.delete("LIBERA", SASL).unwrap();
        let store = EncryptedStore::unlock(&path, "master").unwrap();
        assert_eq!(store.get("libera", SASL).unwrap(), None);
        assert_eq!(
            store.entries().unwrap(),
            vec![("OFTC".to_string(), SecretKind::ServerPassword)]
        );
    }

    #[test]
    fn wrong_password() {
        let path = temp_file("wrong");
        EncryptedStore::create(&path, key("master")).unwrap();
        assert_eq!(
            EncryptedStore::unlock(&path, "guess").unwrap_err(),
            UnlockError::Wrong
        );
    }

    #[test]
    fn any_change_is_detected() {
        let path = temp_file("tamper");
        let store = EncryptedStore::create(&path, key("master")).unwrap();
        store.set("Libera", SASL, "hunter2").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let file: FileFormat = toml::from_str(&text).unwrap();

        // Lower costs in the header: the associated data no longer matches.
        let cheaper = text.replace(
            &format!("t_cost = {}", file.t_cost),
            &format!("t_cost = {}", file.t_cost + 1),
        );
        assert_ne!(cheaper, text);
        std::fs::write(&path, cheaper).unwrap();
        assert_eq!(
            EncryptedStore::unlock(&path, "master").unwrap_err(),
            UnlockError::Wrong
        );

        // One flipped bit in the data.
        let mut data = B64.decode(&file.data).unwrap();
        data[0] ^= 1;
        std::fs::write(&path, text.replace(&file.data, &B64.encode(data))).unwrap();
        assert_eq!(
            EncryptedStore::unlock(&path, "master").unwrap_err(),
            UnlockError::Wrong
        );

        std::fs::write(&path, "not = [toml").unwrap();
        assert!(matches!(
            EncryptedStore::unlock(&path, "master"),
            Err(UnlockError::File(_))
        ));
    }

    #[test]
    fn absurd_costs_are_refused_before_deriving() {
        let path = temp_file("costs");
        EncryptedStore::create(&path, key("master")).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let file: FileFormat = toml::from_str(&text).unwrap();
        let huge = text.replace(&format!("m_cost = {}", file.m_cost), "m_cost = 4000000000");
        std::fs::write(&path, huge).unwrap();
        assert!(matches!(
            EncryptedStore::unlock(&path, "master"),
            Err(UnlockError::File(e)) if e.contains("unreasonable")
        ));
    }

    #[test]
    fn change_password() {
        let path = temp_file("rekey");
        let store = EncryptedStore::create(&path, key("old")).unwrap();
        store.set("Libera", SASL, "hunter2").unwrap();
        store.rekey(key("new")).unwrap();
        assert_eq!(
            EncryptedStore::unlock(&path, "old").unwrap_err(),
            UnlockError::Wrong
        );
        let store = EncryptedStore::unlock(&path, "new").unwrap();
        assert_eq!(
            store.get("Libera", SASL).unwrap().as_deref(),
            Some("hunter2")
        );
    }

    #[test]
    fn emptied_file_is_removed() {
        let path = temp_file("discard");
        let store = EncryptedStore::create(&path, key("master")).unwrap();
        store.set("Libera", SASL, "hunter2").unwrap();
        store.discard_if_empty().unwrap();
        assert!(path.exists());
        store.delete("Libera", SASL).unwrap();
        store.discard_if_empty().unwrap();
        assert!(!path.exists());
    }
}
