//! The accounts, in memory: loaded from the store at startup and kept in
//! step with it. Names being registered are reserved, so a second
//! registration of the same name is refused before anything is written;
//! client certificate fingerprints being added likewise.

use std::collections::{HashMap, HashSet};

use sanircd_core::casefold;
use sanircd_store::AccountRecord;

pub struct Account {
    /// As registered (its case is kept).
    pub name: String,
    /// The argon2 PHC string.
    pub password: String,
    pub registered: i64,
    pub last_seen: i64,
    /// Users logged in to it get their host cloaked (SET CLOAK).
    pub cloak: bool,
    /// Client certificate fingerprints (CertFP), in the order added.
    pub certs: Vec<String>,
}

impl From<AccountRecord> for Account {
    fn from(r: AccountRecord) -> Self {
        Self {
            name: r.name,
            password: r.password,
            registered: r.registered,
            last_seen: r.last_seen,
            cloak: r.cloak,
            certs: r.certs,
        }
    }
}

#[derive(Default)]
pub struct Accounts {
    by_key: HashMap<String, Account>,
    pending: HashSet<String>,
    /// Fingerprint → account key.
    by_cert: HashMap<String, String>,
    /// Fingerprints being added.
    pending_certs: HashSet<String>,
}

impl Accounts {
    pub fn load(records: Vec<AccountRecord>) -> Self {
        let mut accounts = Self::default();
        for r in records {
            let key = casefold(&r.name);
            for fp in &r.certs {
                accounts.by_cert.insert(fp.clone(), key.clone());
            }
            accounts.by_key.insert(key, Account::from(r));
        }
        accounts
    }

    pub fn get(&self, name: &str) -> Option<&Account> {
        self.by_key.get(&casefold(name))
    }

    /// The account a client certificate fingerprint belongs to.
    pub fn by_cert(&self, fingerprint: &str) -> Option<&Account> {
        self.by_key.get(self.by_cert.get(fingerprint)?)
    }

    /// On an account, or being added to one.
    pub fn cert_taken(&self, fingerprint: &str) -> bool {
        self.by_cert.contains_key(fingerprint) || self.pending_certs.contains(fingerprint)
    }

    /// Reserve a fingerprint for an addition in progress. False if taken.
    pub fn reserve_cert(&mut self, fingerprint: &str) -> bool {
        !self.cert_taken(fingerprint) && self.pending_certs.insert(fingerprint.to_string())
    }

    /// The addition failed: free the fingerprint again.
    pub fn release_cert(&mut self, fingerprint: &str) {
        self.pending_certs.remove(fingerprint);
    }

    /// The fingerprint is on the account, on disk.
    pub fn add_cert(&mut self, name: &str, fingerprint: &str) {
        self.pending_certs.remove(fingerprint);
        let key = casefold(name);
        if let Some(account) = self.by_key.get_mut(&key) {
            account.certs.push(fingerprint.to_string());
            self.by_cert.insert(fingerprint.to_string(), key);
        }
    }

    /// The fingerprint is off the account, on disk.
    pub fn remove_cert(&mut self, name: &str, fingerprint: &str) {
        if let Some(account) = self.by_key.get_mut(&casefold(name)) {
            account.certs.retain(|fp| fp != fingerprint);
            self.by_cert.remove(fingerprint);
        }
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Account> {
        self.by_key.get_mut(&casefold(name))
    }

    /// Registered, or being registered.
    pub fn taken(&self, name: &str) -> bool {
        let key = casefold(name);
        self.by_key.contains_key(&key) || self.pending.contains(&key)
    }

    /// Reserve a name for a registration in progress. False if taken.
    pub fn reserve(&mut self, name: &str) -> bool {
        !self.taken(name) && self.pending.insert(casefold(name))
    }

    /// The registration is on disk: the account exists.
    pub fn activate(&mut self, record: AccountRecord) {
        let key = casefold(&record.name);
        self.pending.remove(&key);
        self.by_key.insert(key, Account::from(record));
    }

    /// The registration failed: free the name again.
    pub fn release(&mut self, name: &str) {
        self.pending.remove(&casefold(name));
    }

    /// Also frees its fingerprints.
    pub fn remove(&mut self, name: &str) -> Option<Account> {
        let account = self.by_key.remove(&casefold(name))?;
        for fp in &account.certs {
            self.by_cert.remove(fp);
        }
        Some(account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str) -> AccountRecord {
        AccountRecord {
            name: name.into(),
            password: "x".into(),
            registered: 1,
            last_seen: 2,
            cloak: true,
            certs: Vec::new(),
        }
    }

    #[test]
    fn certificates() {
        let mut alice = record("Alice");
        alice.certs = vec!["aa".into()];
        let mut a = Accounts::load(vec![alice, record("Bob")]);
        assert_eq!(a.by_cert("aa").unwrap().name, "Alice");
        assert!(!a.reserve_cert("aa"));
        assert!(a.reserve_cert("bb"));
        assert!(!a.reserve_cert("bb"), "reserved already");
        assert!(a.by_cert("bb").is_none());
        a.add_cert("BOB", "bb");
        assert_eq!(a.by_cert("bb").unwrap().name, "Bob");
        assert!(!a.reserve_cert("bb"));
        a.remove_cert("bob", "bb");
        assert!(a.by_cert("bb").is_none());
        assert!(a.reserve_cert("bb"));
        a.release_cert("bb");
        assert!(!a.cert_taken("bb"));
        a.remove("alice");
        assert!(a.by_cert("aa").is_none());
        assert!(!a.cert_taken("aa"));
    }

    #[test]
    fn reservations() {
        let mut a = Accounts::load(vec![record("Alice")]);
        assert!(a.taken("ALICE"));
        assert!(!a.reserve("alice"));
        assert!(a.reserve("Bob"));
        assert!(!a.reserve("bob"), "reserved already");
        a.release("bob");
        assert!(a.reserve("BOB"));
        a.activate(record("Bob"));
        assert_eq!(a.get("bob").unwrap().name, "Bob");
        assert!(!a.reserve("bob"));
        assert!(a.remove("ALICE").is_some());
        assert!(!a.taken("alice"));
    }
}
