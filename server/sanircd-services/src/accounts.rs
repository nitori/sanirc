//! The accounts, in memory: loaded from the store at startup and kept in
//! step with it. Names being registered are reserved, so a second
//! registration of the same name is refused before anything is written.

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
}

impl From<AccountRecord> for Account {
    fn from(r: AccountRecord) -> Self {
        Self {
            name: r.name,
            password: r.password,
            registered: r.registered,
            last_seen: r.last_seen,
            cloak: r.cloak,
        }
    }
}

#[derive(Default)]
pub struct Accounts {
    by_key: HashMap<String, Account>,
    pending: HashSet<String>,
}

impl Accounts {
    pub fn load(records: Vec<AccountRecord>) -> Self {
        Self {
            by_key: records
                .into_iter()
                .map(|r| (casefold(&r.name), Account::from(r)))
                .collect(),
            pending: HashSet::new(),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Account> {
        self.by_key.get(&casefold(name))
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

    pub fn remove(&mut self, name: &str) -> Option<Account> {
        self.by_key.remove(&casefold(name))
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
        }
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
