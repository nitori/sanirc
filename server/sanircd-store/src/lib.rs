//! Durable storage for the server's native services (accounts for now).
//!
//! The core keeps everything in memory: it loads a [`Snapshot`] at startup and
//! writes changes through a [`Store`]. One writer thread owns the SQLite
//! connection and commits whatever is queued in one transaction (group
//! commit). Calls block, so make them from worker threads, not the core.
//!
//! Accounts are keyed by `name.to_ascii_lowercase()`, matching the server's
//! `CASEMAPPING=ascii`: "Alice" and "ALICE" are the same account.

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
}

/// Everything loaded at startup.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Sorted by key.
    pub accounts: Vec<AccountRecord>,
}

#[derive(Debug)]
pub enum StoreError {
    /// The key is taken.
    Exists,
    /// No such account.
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
        self.call(Op::Create(record))
    }

    /// Blocks until committed. `Err(NotFound)` if no such account.
    pub fn set_password(&self, name: &str, password: &str) -> Result<(), StoreError> {
        self.call(Op::SetPassword {
            key: key(name),
            password: password.to_owned(),
        })
    }

    /// Blocks until committed. `Err(NotFound)` if no such account.
    pub fn drop_account(&self, name: &str) -> Result<(), StoreError> {
        self.call(Op::Drop { key: key(name) })
    }

    /// Queues a `last_seen` update, committed with the next batch. Does not
    /// wait; errors (and unknown accounts) are ignored.
    pub fn touch(&self, name: &str, last_seen: i64) {
        let op = Op::Touch {
            key: key(name),
            last_seen,
        };
        let _ = self.tx.send(Request { op, reply: None });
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
}

/// The account key for a name.
fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

#[cfg(test)]
mod tests;
