//! Where passwords live: one of three stores, the OS credential store, the
//! encrypted file (`encrypted`) or `secrets.toml` in plain text
//! (`docs/client/configuration/storage.md#secrets`).
//!
//! Keyring entries are keyed `sanirc` / `<network>/<kind>`, with the network
//! name in lowercase so a change of case doesn't lose them. Generated client
//! certificates are kept the same way, under their id instead of a network
//! name (`<id>/pem`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;

use crate::edit::edit_secrets;
use crate::secrets::SecretsFile;
use crate::{Paths, load};

/// Which secret: a password of a network, or a generated client certificate
/// (its PEM, certificate and private key), stored under the certificate's id
/// where the others take a network name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecretKind {
    SaslPassword,
    ServerPassword,
    /// The IRC operator login's password (`OPER`).
    OperPassword,
    /// A generated client certificate, under its id (`certs.toml`).
    ClientCert,
}

impl SecretKind {
    /// Every kind. Looking one up under a name it isn't stored for finds
    /// nothing, so lists of names may mix networks and certificate ids.
    pub const ALL: [SecretKind; 4] = [
        SecretKind::SaslPassword,
        SecretKind::ServerPassword,
        SecretKind::OperPassword,
        SecretKind::ClientCert,
    ];

    /// The key in `secrets.toml` and the last part of the keyring entry name.
    pub fn key(self) -> &'static str {
        match self {
            SecretKind::SaslPassword => "sasl_password",
            SecretKind::ServerPassword => "server_password",
            SecretKind::OperPassword => "oper_password",
            SecretKind::ClientCert => "pem",
        }
    }

    /// The table in `secrets.toml` the secret lives in: `network` (keyed by
    /// network name) or `cert` (keyed by certificate id).
    pub fn table(self) -> &'static str {
        match self {
            SecretKind::ClientCert => "cert",
            _ => "network",
        }
    }

    /// For messages.
    pub fn label(self) -> &'static str {
        match self {
            // Also used by NickServ logins.
            SecretKind::SaslPassword => "account password",
            SecretKind::ServerPassword => "server password",
            SecretKind::OperPassword => "operator password",
            SecretKind::ClientCert => "client certificate",
        }
    }
}

/// A place to keep secrets. Errors are messages for the user.
pub trait SecretStore {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String>;
    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String>;
    /// Removing a secret that doesn't exist is not an error.
    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String>;
    /// Every stored password, if the store can list them (the keyring can't).
    fn entries(&self) -> Option<Vec<(String, SecretKind)>> {
        None
    }
    /// Remove the store's file once it holds nothing.
    fn discard_if_empty(&self) -> Result<(), String> {
        Ok(())
    }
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

    fn entries(&self) -> Option<Vec<(String, SecretKind)>> {
        let mut list: Vec<(String, SecretKind)> = self
            .0
            .borrow()
            .keys()
            .filter_map(|k| {
                let (network, key) = k.rsplit_once('/')?;
                let kind = SecretKind::ALL.into_iter().find(|kind| kind.key() == key)?;
                Some((network.to_string(), kind))
            })
            .collect();
        list.sort_by(|a, b| (&a.0, a.1.key()).cmp(&(&b.0, b.1.key())));
        Some(list)
    }
}

/// `secrets.toml`: passwords in plain text. Writes keep the file's comments.
pub struct PlainStore {
    paths: Paths,
    file: RefCell<SecretsFile>,
}

impl PlainStore {
    /// Read `secrets.toml` (missing: empty).
    pub fn open(paths: &Paths) -> Result<Self, String> {
        let file = load::<SecretsFile>(&paths.secrets()).map_err(|e| e.to_string())?;
        Ok(Self {
            paths: paths.clone(),
            file: RefCell::new(file.value),
        })
    }

    fn edit(&self, network: &str, kind: SecretKind, value: Option<&str>) -> Result<(), String> {
        edit_secrets(&self.paths, |doc| doc.set_secret(network, kind, value))?;
        let file = load::<SecretsFile>(&self.paths.secrets()).map_err(|e| e.to_string())?;
        self.file.replace(file.value);
        Ok(())
    }
}

impl SecretStore for PlainStore {
    fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        Ok(self.file.borrow().get(network, kind).map(str::to_string))
    }

    fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
        self.edit(network, kind, Some(value))
    }

    fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String> {
        if self.file.borrow().get(network, kind).is_none() {
            return Ok(());
        }
        self.edit(network, kind, None)
    }

    fn entries(&self) -> Option<Vec<(String, SecretKind)>> {
        Some(self.file.borrow().entries())
    }

    fn discard_if_empty(&self) -> Result<(), String> {
        let path = self.paths.secrets();
        if self.file.borrow().entries().is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Ok(())
    }
}

impl fmt::Debug for PlainStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlainStore")
    }
}

/// What connections and forms read passwords through: the active store, or
/// none while the encrypted store is locked.
#[derive(Clone, Copy)]
pub struct Secrets<'a> {
    store: Option<&'a dyn SecretStore>,
}

/// The error for a password needed while the store is locked.
pub const LOCKED: &str = "the passwords are locked (unlock them in Settings → Passwords)";

impl<'a> Secrets<'a> {
    /// `None`: locked.
    pub fn new(store: Option<&'a dyn SecretStore>) -> Self {
        Self { store }
    }

    pub fn is_locked(&self) -> bool {
        self.store.is_none()
    }

    /// A password that is needed: while locked, an error.
    pub fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        match self.store {
            Some(store) => store.get(network, kind),
            None => Err(LOCKED.into()),
        }
    }

    /// A password that may be missing: while locked, none.
    pub fn get_optional(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
        match self.store {
            Some(store) => store.get(network, kind),
            None => Ok(None),
        }
    }

    /// Whether a secret is stored (errors and locked count as "no").
    pub fn exists(&self, network: &str, kind: SecretKind) -> bool {
        matches!(self.get(network, kind), Ok(Some(_)))
    }
}

/// The passwords of `networks` (all kinds) plus whatever `from` can list.
pub fn stored_in(
    from: &dyn SecretStore,
    networks: &[String],
) -> Result<Vec<(String, SecretKind)>, String> {
    let mut wanted: Vec<(String, SecretKind)> = networks
        .iter()
        .flat_map(|n| SecretKind::ALL.into_iter().map(move |k| (n.clone(), k)))
        .collect();
    wanted.extend(from.entries().unwrap_or_default());
    let mut found: Vec<(String, SecretKind)> = Vec::new();
    for (network, kind) in wanted {
        if found
            .iter()
            .any(|(n, k)| *k == kind && n.eq_ignore_ascii_case(&network))
        {
            continue;
        }
        if from.get(&network, kind)?.is_some() {
            found.push((network, kind));
        }
    }
    Ok(found)
}

/// Copy every password of `networks` (and whatever `from` can list) into
/// `to`, reading each back to check it arrived
/// (`docs/client/configuration/storage.md#moving-between-stores`). Nothing
/// is deleted from `from`: do that with [`delete_moved`] once the new store
/// is saved as the setting. On failure, the copies made so far are removed
/// from `to` again. Returns what was copied.
pub fn move_secrets(
    from: &dyn SecretStore,
    to: &dyn SecretStore,
    networks: &[String],
) -> Result<Vec<(String, SecretKind)>, String> {
    let entries = stored_in(from, networks)?;
    let mut copied: Vec<(String, SecretKind)> = Vec::new();
    let result = (|| {
        for (network, kind) in &entries {
            let Some(value) = from.get(network, *kind)? else {
                continue;
            };
            to.set(network, *kind, &value)?;
            copied.push((network.clone(), *kind));
            if to.get(network, *kind)?.as_deref() != Some(value.as_str()) {
                return Err(format!(
                    "the {} of {network} didn't arrive in the new store",
                    kind.label()
                ));
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(copied),
        Err(e) => {
            for (network, kind) in &copied {
                let _ = to.delete(network, *kind);
            }
            let _ = to.discard_if_empty();
            Err(e)
        }
    }
}

/// Delete moved passwords from the store they came from, then its file if
/// it is empty now.
pub fn delete_moved(from: &dyn SecretStore, moved: &[(String, SecretKind)]) -> Result<(), String> {
    for (network, kind) in moved {
        from.delete(network, *kind)?;
    }
    from.discard_if_empty()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const SASL: SecretKind = SecretKind::SaslPassword;

    #[test]
    fn locked_secrets() {
        let store = MemoryStore::default();
        store.set("Libera", SASL, "pw").unwrap();
        let secrets = Secrets::new(Some(&store));
        assert_eq!(secrets.get("LIBERA", SASL).unwrap().as_deref(), Some("pw"));
        assert!(secrets.exists("libera", SASL));
        assert!(!secrets.exists("libera", SecretKind::ServerPassword));

        let locked = Secrets::new(None);
        assert!(locked.is_locked());
        assert_eq!(locked.get("libera", SASL).unwrap_err(), LOCKED);
        assert_eq!(locked.get_optional("libera", SASL).unwrap(), None);
        assert!(!locked.exists("libera", SASL));
    }

    #[test]
    fn move_copies_and_checks() {
        let from = MemoryStore::default();
        from.set("libera", SASL, "a").unwrap();
        from.set("oftc", SecretKind::ServerPassword, "b").unwrap();
        // Not a configured network, but listed by the store: moved too.
        from.set("old", SecretKind::OperPassword, "c").unwrap();
        let to = MemoryStore::default();
        let moved = move_secrets(&from, &to, &["Libera".into(), "OFTC".into()]).unwrap();
        assert_eq!(moved.len(), 3);
        assert_eq!(to.get("libera", SASL).unwrap().as_deref(), Some("a"));
        assert_eq!(
            to.get("old", SecretKind::OperPassword).unwrap().as_deref(),
            Some("c")
        );
        assert_eq!(from.entries().unwrap().len(), 3, "nothing deleted yet");
        delete_moved(&from, &moved).unwrap();
        assert!(from.entries().unwrap().is_empty());
    }

    /// Accepts a few passwords, then fails.
    struct Flaky {
        inner: MemoryStore,
        left: Cell<usize>,
    }

    impl SecretStore for Flaky {
        fn get(&self, network: &str, kind: SecretKind) -> Result<Option<String>, String> {
            self.inner.get(network, kind)
        }
        fn set(&self, network: &str, kind: SecretKind, value: &str) -> Result<(), String> {
            match self.left.get() {
                0 => Err("store full".into()),
                n => {
                    self.left.set(n - 1);
                    self.inner.set(network, kind, value)
                }
            }
        }
        fn delete(&self, network: &str, kind: SecretKind) -> Result<(), String> {
            self.inner.delete(network, kind)
        }
        fn entries(&self) -> Option<Vec<(String, SecretKind)>> {
            self.inner.entries()
        }
    }

    #[test]
    fn failed_move_leaves_both_stores_as_they_were() {
        let from = MemoryStore::default();
        for n in ["a", "b", "c"] {
            from.set(n, SASL, n).unwrap();
        }
        let to = Flaky {
            inner: MemoryStore::default(),
            left: Cell::new(2),
        };
        let err = move_secrets(&from, &to, &[]).unwrap_err();
        assert_eq!(err, "store full");
        assert!(to.entries().unwrap().is_empty(), "copies removed");
        assert_eq!(from.entries().unwrap().len(), 3, "nothing lost");
    }

    #[test]
    fn plain_store_keeps_secrets_toml() {
        let dir = std::env::temp_dir().join(format!("sanirc-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::at(dir.clone());
        let store = PlainStore::open(&paths).unwrap();
        assert!(store.entries().unwrap().is_empty());
        store.set("Libera", SASL, "hunter2").unwrap();
        let text = std::fs::read_to_string(paths.secrets()).unwrap();
        assert!(text.contains("hunter2"), "{text}");
        let again = PlainStore::open(&paths).unwrap();
        assert_eq!(
            again.get("libera", SASL).unwrap().as_deref(),
            Some("hunter2")
        );
        // A client certificate goes in its own table, keyed by its id.
        let pem = "-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n";
        again.set("0123abcd", SecretKind::ClientCert, pem).unwrap();
        let text = std::fs::read_to_string(paths.secrets()).unwrap();
        assert!(text.contains("[cert.0123abcd]"), "{text}");
        let again = PlainStore::open(&paths).unwrap();
        assert_eq!(
            again
                .get("0123abcd", SecretKind::ClientCert)
                .unwrap()
                .as_deref(),
            Some(pem)
        );
        assert_eq!(again.get("0123abcd", SASL).unwrap(), None);
        assert_eq!(again.entries().unwrap().len(), 2);
        again.delete("0123abcd", SecretKind::ClientCert).unwrap();
        again.delete("LIBERA", SASL).unwrap();
        again.discard_if_empty().unwrap();
        assert!(!paths.secrets().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
