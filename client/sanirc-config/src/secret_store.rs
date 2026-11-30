//! Where passwords live: the OS credential store, with `secrets.toml` as the
//! fallback (`docs/client/configuration/storage.md#secrets`).
//!
//! Keyring entries are keyed `sanirc` / `<network>/<kind>`, with the network
//! name in lowercase so a change of case doesn't lose them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;

use crate::secrets::SecretsFile;

/// Which password of a network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecretKind {
    SaslPassword,
    ServerPassword,
    /// The IRC operator login's password (`OPER`).
    OperPassword,
}

impl SecretKind {
    pub const ALL: [SecretKind; 3] = [
        SecretKind::SaslPassword,
        SecretKind::ServerPassword,
        SecretKind::OperPassword,
    ];

    /// The key in `secrets.toml` and the last part of the keyring entry name.
    pub fn key(self) -> &'static str {
        match self {
            SecretKind::SaslPassword => "sasl_password",
            SecretKind::ServerPassword => "server_password",
            SecretKind::OperPassword => "oper_password",
        }
    }

    /// For messages.
    pub fn label(self) -> &'static str {
        match self {
            // Also used by NickServ logins.
            SecretKind::SaslPassword => "account password",
            SecretKind::ServerPassword => "server password",
            SecretKind::OperPassword => "operator password",
        }
    }
}

/// A place to keep secrets. Errors are messages for the user.
pub trait SecretStore {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String>;
    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String>;
    /// Removing a secret that doesn't exist is not an error.
    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String>;
}

fn entry_user(network: &str, kind: SecretKind) -> String {
    format!("{}/{}", network.to_lowercase(), kind.key())
}

/// The platform's credential store: Windows Credential Manager, macOS
/// Keychain, or the Secret Service on Linux and BSD.
pub struct OsKeyring(());

impl OsKeyring {
    const SERVICE: &str = "sanirc";

    /// The credential store, if this system has a usable one.
    pub fn new() -> Result<Self, String> {
        match keyring::Entry::store_status() {
            Ok(()) => Ok(Self(())),
            Err(e) => Err(e.to_string()),
        }
    }

    fn entry(&self, network: &str, kind: SecretKind) -> Result<keyring::Entry, String> {
        keyring::Entry::new(Self::SERVICE, &entry_user(network, kind)).map_err(|e| e.to_string())
    }
}

impl SecretStore for OsKeyring {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        match self.entry(network, kind)?.get_password() {
            Ok(pw) => Ok(Some(pw)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
        self.entry(network, kind)?
            .set_password(value)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String> {
        match self.entry(network, kind)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl fmt::Debug for OsKeyring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OsKeyring")
    }
}

/// An in-memory store, for tests.
#[derive(Default)]
pub struct MemoryStore(RefCell<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        Ok(self.0.borrow().get(&entry_user(network, kind)).cloned())
    }

    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
        self.0
            .borrow_mut()
            .insert(entry_user(network, kind), value.to_string());
        Ok(())
    }

    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String> {
        self.0.borrow_mut().remove(&entry_user(network, kind));
        Ok(())
    }
}

/// Where connections look up passwords: the credential store first, then
/// `secrets.toml`.
#[derive(Clone, Copy)]
pub struct Secrets<'a> {
    pub store: Option<&'a dyn SecretStore>,
    pub file: &'a SecretsFile,
}

impl<'a> Secrets<'a> {
    pub fn new(store: Option<&'a dyn SecretStore>, file: &'a SecretsFile) -> Self {
        Self { store, file }
    }

    pub fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        if let Some(store) = self.store
            && let Some(pw) = store.get(network, kind)?
        {
            return Ok(Some(pw));
        }
        Ok(self.file.get(network, kind).map(str::to_string))
    }

    /// Whether a secret is stored anywhere (errors count as "no").
    pub fn exists(&self, network: &str, kind: SecretKind) -> bool {
        matches!(self.get(network, kind), Ok(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_first_then_file() {
        let file: SecretsFile =
            toml::from_str("[network.Libera]\nsasl_password = \"from-file\"\n").unwrap();
        let store = MemoryStore::default();
        let secrets = Secrets::new(Some(&store), &file);
        let sasl = SecretKind::SaslPassword;
        assert_eq!(
            secrets.get("libera", sasl).unwrap().as_deref(),
            Some("from-file")
        );

        store.set("Libera", sasl, "from-store").unwrap();
        assert_eq!(
            secrets.get("LIBERA", sasl).unwrap().as_deref(),
            Some("from-store")
        );
        assert!(!secrets.exists("libera", SecretKind::ServerPassword));

        let no_store = Secrets::new(None, &file);
        assert_eq!(
            no_store.get("libera", sasl).unwrap().as_deref(),
            Some("from-file")
        );
    }
}
