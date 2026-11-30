//! Opening the database and migrating its schema.

use std::path::Path;

use rusqlite::Connection;

use crate::{AccountRecord, Snapshot, StoreError};

/// Schema steps; the step at index `i` brings the database from version `i`
/// to `i + 1` (`PRAGMA user_version`). Append new steps, never edit old ones.
const MIGRATIONS: &[&str] = &[
    // v1: accounts
    "CREATE TABLE accounts (
        key        TEXT PRIMARY KEY,
        name       TEXT NOT NULL,
        password   TEXT NOT NULL,
        registered INTEGER NOT NULL,
        last_seen  INTEGER NOT NULL
    );",
];

/// Opens (creating it if missing), configures and migrates the database.
pub(crate) fn open(path: Option<&Path>) -> Result<Connection, StoreError> {
    let mut conn = match path {
        Some(path) => Connection::open(path)?,
        None => Connection::open_in_memory()?,
    };
    // Returns the resulting mode ("memory" for in-memory databases).
    conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let known = MIGRATIONS.len();
    let current = usize::try_from(version)
        .ok()
        .filter(|&v| v <= known)
        .ok_or_else(|| {
            StoreError::Db(format!(
                "database schema version {version} is newer than this server knows ({known})"
            ))
        })?;
    for (step, sql) in (1i64..).zip(MIGRATIONS).skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", step)?;
        tx.commit()?;
    }
    Ok(())
}

/// Reads everything the server keeps in memory.
pub(crate) fn load(conn: &Connection) -> Result<Snapshot, StoreError> {
    let mut stmt =
        conn.prepare("SELECT name, password, registered, last_seen FROM accounts ORDER BY key")?;
    let accounts = stmt
        .query_map([], |r| {
            Ok(AccountRecord {
                name: r.get(0)?,
                password: r.get(1)?,
                registered: r.get(2)?,
                last_seen: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Snapshot { accounts })
}
