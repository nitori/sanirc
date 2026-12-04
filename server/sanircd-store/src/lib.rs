//! Durable storage for the server's native services (accounts and registered
//! channels) and its server bans (K-lines).
//!
//! The core keeps everything in memory: it loads a [`Snapshot`] at startup and
//! writes changes through a [`Store`]. One writer thread owns the SQLite
//! connection and commits whatever is queued in one transaction (group
//! commit). Calls block, so make them from worker threads, not the core.
//!
//! Accounts and channels are keyed by `name.to_ascii_lowercase()`, matching
//! the server's `CASEMAPPING=ascii`: "Alice" and "ALICE" are the same account,
//! "#Chat" and "#CHAT" the same channel. The API takes names and converts.

mod schema;
mod writer;

use std::fmt;
use std::path::Path;
use std::sync::mpsc::{self, Sender};

use writer::{Op, Request};

/// A registered account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRecord {
    /// Display form, e.g. "Alice".
    pub name: String,
    /// A PHC string (argon2); opaque here.
    pub password: String,
    /// Unix seconds.
    pub registered: i64,
    /// Unix seconds.
    pub last_seen: i64,
    /// Its users get their host cloaked (user mode `+x`) when they log in.
    pub cloak: bool,
    /// Client certificate fingerprints (CertFP) that log in to it with SASL
    /// EXTERNAL, in the order added. Each belongs to one account only.
    /// Ignored by [`Store::create_account`]; see [`Store::add_cert`].
    pub certs: Vec<String>,
}

/// A channel topic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicRecord {
    pub text: String,
    pub setter: String,
    /// Unix seconds.
    pub set_at: i64,
}

/// An entry of a channel's ban list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BanRecord {
    pub mask: String,
    pub setter: String,
    /// Unix seconds.
    pub set_at: i64,
}

/// An entry of a channel's access list: one role per account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessRecord {
    /// The account's display name.
    pub account: String,
    /// Opaque here, e.g. "op".
    pub role: String,
    pub added_by: String,
    /// Unix seconds.
    pub added_at: i64,
}

/// The part of a channel saved whenever it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelState {
    pub topic: Option<TopicRecord>,
    /// Flag mode letters, e.g. "nt".
    pub modes: String,
    pub key: Option<String>,
    pub limit: Option<u32>,
    /// In the order they were set.
    pub bans: Vec<BanRecord>,
    /// Ban exceptions (`+e`), in the order they were set.
    pub excepts: Vec<BanRecord>,
    /// Invite exceptions (`+I`), in the order they were set.
    pub invex: Vec<BanRecord>,
}

/// A registered channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelRecord {
    /// Display form, e.g. "#Chat".
    pub name: String,
    /// The founder account's display name.
    pub founder: String,
    /// Unix seconds.
    pub registered: i64,
    pub state: ChannelState,
    /// Sorted by account key when loaded.
    pub access: Vec<AccessRecord>,
}

/// A server ban (K-line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KlineRecord {
    /// The normalized `user@host` mask; the key.
    pub mask: String,
    pub reason: String,
    pub set_by: String,
    /// Unix seconds.
    pub set_at: i64,
    /// Unix seconds; `None`: permanent.
    pub expires: Option<i64>,
}

/// Everything loaded at startup.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Sorted by key.
    pub accounts: Vec<AccountRecord>,
    /// Sorted by key.
    pub channels: Vec<ChannelRecord>,
    /// In the order they were set (expired ones included).
    pub klines: Vec<KlineRecord>,
}

#[derive(Debug)]
pub enum StoreError {
    /// The key is taken.
    Exists,
    /// No such account, channel or access entry.
    NotFound,
    /// The writer thread is gone.
    Closed,
    /// A database error.
    Db(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => f.write_str("already exists"),
            Self::NotFound => f.write_str("not found"),
            Self::Closed => f.write_str("store is closed"),
            Self::Db(msg) => write!(f, "database error: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

/// A handle to the writer thread. Cheap to clone; the thread ends when the
/// last handle is dropped.
#[derive(Clone)]
pub struct Store {
    tx: Sender<Request>,
}

impl Store {
    /// Opens the database at `path` (creating it if missing), migrates it and
    /// loads the snapshot.
    pub fn open(path: &Path) -> Result<(Store, Snapshot), StoreError> {
        Self::start(schema::open(Some(path))?)
    }

    /// Like [`Store::open`], but in memory; nothing survives the store.
    pub fn open_in_memory() -> Result<(Store, Snapshot), StoreError> {
        Self::start(schema::open(None)?)
    }

    fn start(conn: rusqlite::Connection) -> Result<(Store, Snapshot), StoreError> {
        let snapshot = schema::load(&conn)?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("sanircd-store".into())
            .spawn(move || writer::run(conn, rx))
            .map_err(|e| StoreError::Db(format!("cannot start writer thread: {e}")))?;
        Ok((Store { tx }, snapshot))
    }

    /// Blocks until committed. `Err(Exists)` if the key is taken.
    pub fn create_account(&self, record: AccountRecord) -> Result<(), StoreError> {
        self.call(Op::CreateAccount(record))
    }

    /// Blocks until committed. `Err(NotFound)` if no such account.
    pub fn set_password(&self, name: &str, password: &str) -> Result<(), StoreError> {
        self.call(Op::SetPassword {
            key: key(name),
            password: password.to_owned(),
        })
    }

    /// Blocks until committed. `Err(NotFound)` if no such account.
    pub fn set_cloak(&self, name: &str, cloak: bool) -> Result<(), StoreError> {
        self.call(Op::SetCloak {
            key: key(name),
            cloak,
        })
    }

    /// Blocks until committed: adds a client certificate fingerprint to the
    /// account. `Err(Exists)` if the fingerprint is on any account already;
    /// `Err(NotFound)` if no such account.
    pub fn add_cert(&self, name: &str, fingerprint: &str, added_at: i64) -> Result<(), StoreError> {
        self.call(Op::AddCert {
            key: key(name),
            fingerprint: fingerprint.to_owned(),
            added_at,
        })
    }

    /// Blocks until committed. `Err(NotFound)` if the fingerprint isn't on
    /// that account.
    pub fn remove_cert(&self, name: &str, fingerprint: &str) -> Result<(), StoreError> {
        self.call(Op::RemoveCert {
            key: key(name),
            fingerprint: fingerprint.to_owned(),
        })
    }

    /// Blocks until committed. `Err(NotFound)` if no such account. Also
    /// deletes the channels it founded, its access entries and its
    /// certificate fingerprints.
    pub fn drop_account(&self, name: &str) -> Result<(), StoreError> {
        self.call(Op::DropAccount { key: key(name) })
    }

    /// Queues a `last_seen` update, committed with the next batch. Does not
    /// wait; errors (and unknown accounts) are ignored.
    pub fn touch(&self, name: &str, last_seen: i64) {
        let op = Op::Touch {
            key: key(name),
            last_seen,
        };
        self.send(op);
    }

    /// Blocks until committed: the channel row, its state and its access
    /// list. `Err(Exists)` if the channel key is taken; `Err(NotFound)` if
    /// the founder or an account in the access list doesn't exist.
    pub fn create_channel(&self, record: ChannelRecord) -> Result<(), StoreError> {
        self.call(Op::CreateChannel(record))
    }

    /// Blocks until committed. `Err(NotFound)` if no such channel. Also
    /// deletes its bans and access list.
    pub fn drop_channel(&self, name: &str) -> Result<(), StoreError> {
        self.call(Op::DropChannel { key: key(name) })
    }

    /// Blocks until committed. `Some(role)` adds or replaces the account's
    /// entry, `None` removes it. `Err(NotFound)` if the channel or account
    /// doesn't exist, or (for `None`) if there was no entry.
    pub fn set_access(
        &self,
        channel: &str,
        account: &str,
        role: Option<&str>,
        added_by: &str,
        added_at: i64,
    ) -> Result<(), StoreError> {
        self.call(Op::SetAccess {
            channel: key(channel),
            account: key(account),
            role: role.map(str::to_owned),
            added_by: added_by.to_owned(),
            added_at,
        })
    }

    /// Blocks until committed. `Err(NotFound)` if the channel or account
    /// doesn't exist.
    pub fn set_founder(&self, channel: &str, account: &str) -> Result<(), StoreError> {
        self.call(Op::SetFounder {
            channel: key(channel),
            account: key(account),
        })
    }

    /// Queues a replacement of the channel's topic, modes, key, limit and
    /// whole ban list, committed with the next batch. Does not wait; errors
    /// (and unknown channels) are ignored.
    pub fn save_channel_state(&self, channel: &str, state: ChannelState) {
        self.send(Op::SaveChannelState {
            channel: key(channel),
            state,
        });
    }

    /// Blocks until committed. Adds the K-line, or replaces the one with the
    /// same mask.
    pub fn add_kline(&self, record: KlineRecord) -> Result<(), StoreError> {
        self.call(Op::AddKline(record))
    }

    /// Blocks until committed. `Err(NotFound)` if there was none.
    pub fn remove_kline(&self, mask: &str) -> Result<(), StoreError> {
        self.call(Op::RemoveKline {
            mask: mask.to_owned(),
        })
    }

    /// Blocks until everything queued before it is committed.
    pub fn flush(&self) -> Result<(), StoreError> {
        self.call(Op::Flush)
    }

    fn call(&self, op: Op) -> Result<(), StoreError> {
        let (reply, result) = mpsc::sync_channel(1);
        self.tx
            .send(Request {
                op,
                reply: Some(reply),
            })
            .map_err(|_| StoreError::Closed)?;
        result.recv().map_err(|_| StoreError::Closed)?
    }

    /// Fire and forget.
    fn send(&self, op: Op) {
        let _ = self.tx.send(Request { op, reply: None });
    }
}

/// The account or channel key for a name.
fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

#[cfg(test)]
mod tests;
