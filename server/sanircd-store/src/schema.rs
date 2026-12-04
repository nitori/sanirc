//! Opening the database and migrating its schema.

use std::path::Path;

use rusqlite::Connection;

use crate::{
    AccessRecord, AccountRecord, BanRecord, ChannelRecord, ChannelState, KlineRecord, Snapshot,
    StoreError, TopicRecord,
};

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
    // v2: registered channels. `founder` and `account` hold account keys.
    "CREATE TABLE channels (
        key          TEXT PRIMARY KEY,
        name         TEXT NOT NULL,
        founder      TEXT NOT NULL REFERENCES accounts(key) ON DELETE CASCADE,
        registered   INTEGER NOT NULL,
        topic        TEXT,
        topic_setter TEXT,
        topic_time   INTEGER,
        modes        TEXT NOT NULL,
        chan_key     TEXT,
        user_limit   INTEGER
    );
    CREATE TABLE channel_access (
        channel  TEXT NOT NULL REFERENCES channels(key) ON DELETE CASCADE,
        account  TEXT NOT NULL REFERENCES accounts(key) ON DELETE CASCADE,
        role     TEXT NOT NULL,
        added_by TEXT NOT NULL,
        added_at INTEGER NOT NULL,
        PRIMARY KEY (channel, account)
    );
    CREATE INDEX channel_access_account ON channel_access (account);
    CREATE TABLE channel_bans (
        channel TEXT NOT NULL REFERENCES channels(key) ON DELETE CASCADE,
        mask    TEXT NOT NULL,
        setter  TEXT NOT NULL,
        set_at  INTEGER NOT NULL
    );
    CREATE INDEX channel_bans_channel ON channel_bans (channel);
    CREATE INDEX channels_founder ON channels (founder);",
    // v3: server bans
    "CREATE TABLE klines (
        mask    TEXT PRIMARY KEY,
        reason  TEXT NOT NULL,
        set_by  TEXT NOT NULL,
        set_at  INTEGER NOT NULL,
        expires INTEGER
    );",
    // v4: ban exceptions and invite exceptions next to bans
    "ALTER TABLE channel_bans ADD COLUMN kind TEXT NOT NULL DEFAULT 'b';",
    // v5: whether the account's users get their host cloaked (NickServ SET
    // CLOAK)
    "ALTER TABLE accounts ADD COLUMN cloak INTEGER NOT NULL DEFAULT 1;",
    // v6: client certificate fingerprints (CertFP) for SASL EXTERNAL; one
    // account per fingerprint
    "CREATE TABLE account_certs (
        fingerprint TEXT PRIMARY KEY,
        account     TEXT NOT NULL REFERENCES accounts(key) ON DELETE CASCADE,
        added_at    INTEGER NOT NULL
    );
    CREATE INDEX account_certs_account ON account_certs (account);",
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
    // Per connection, and a no-op inside a transaction, so set it here; the
    // cascading deletes depend on it.
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let foreign_keys: bool = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
    if !foreign_keys {
        return Err(StoreError::Db("cannot enable foreign keys".into()));
    }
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
    let mut stmt = conn.prepare(
        "SELECT name, password, registered, last_seen, cloak FROM accounts ORDER BY key",
    )?;
    let mut accounts: Vec<AccountRecord> = stmt
        .query_map([], |r| {
            Ok(AccountRecord {
                name: r.get(0)?,
                password: r.get(1)?,
                registered: r.get(2)?,
                last_seen: r.get(3)?,
                cloak: r.get(4)?,
                certs: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut certs =
        conn.prepare("SELECT account, fingerprint FROM account_certs ORDER BY added_at, rowid")?;
    let mut by_key: std::collections::HashMap<String, Vec<String>> = Default::default();
    for row in certs.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
        let (account, fingerprint) = row?;
        by_key.entry(account).or_default().push(fingerprint);
    }
    for account in &mut accounts {
        if let Some(list) = by_key.remove(&crate::key(&account.name)) {
            account.certs = list;
        }
    }
    let mut stmt =
        conn.prepare("SELECT mask, reason, set_by, set_at, expires FROM klines ORDER BY rowid")?;
    let klines = stmt
        .query_map([], |r| {
            Ok(KlineRecord {
                mask: r.get(0)?,
                reason: r.get(1)?,
                set_by: r.get(2)?,
                set_at: r.get(3)?,
                expires: r.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Snapshot {
        accounts,
        channels: load_channels(conn)?,
        klines,
    })
}

fn load_channels(conn: &Connection) -> Result<Vec<ChannelRecord>, StoreError> {
    let mut channels = conn.prepare(
        "SELECT c.key, c.name, a.name, c.registered, c.topic, c.topic_setter, c.topic_time,
                c.modes, c.chan_key, c.user_limit
         FROM channels c JOIN accounts a ON a.key = c.founder
         ORDER BY c.key",
    )?;
    let mut bans = conn.prepare(
        "SELECT mask, setter, set_at, kind FROM channel_bans WHERE channel = ?1 ORDER BY rowid",
    )?;
    let mut access = conn.prepare(
        "SELECT a.name, ca.role, ca.added_by, ca.added_at
         FROM channel_access ca JOIN accounts a ON a.key = ca.account
         WHERE ca.channel = ?1 ORDER BY ca.account",
    )?;
    let rows = channels
        .query_map([], |r| {
            let topic = match (r.get(4)?, r.get(5)?, r.get(6)?) {
                (Some(text), Some(setter), Some(set_at)) => Some(TopicRecord {
                    text,
                    setter,
                    set_at,
                }),
                _ => None,
            };
            let key: String = r.get(0)?;
            let record = ChannelRecord {
                name: r.get(1)?,
                founder: r.get(2)?,
                registered: r.get(3)?,
                state: ChannelState {
                    topic,
                    modes: r.get(7)?,
                    key: r.get(8)?,
                    limit: r.get(9)?,
                    bans: Vec::new(),
                    excepts: Vec::new(),
                    invex: Vec::new(),
                },
                access: Vec::new(),
            };
            Ok((key, record))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = Vec::with_capacity(rows.len());
    for (key, mut record) in rows {
        let entries = bans
            .query_map([&key], |r| {
                let kind: String = r.get(3)?;
                let record = BanRecord {
                    mask: r.get(0)?,
                    setter: r.get(1)?,
                    set_at: r.get(2)?,
                };
                Ok((kind, record))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (kind, entry) in entries {
            match kind.as_str() {
                "e" => record.state.excepts.push(entry),
                "I" => record.state.invex.push(entry),
                _ => record.state.bans.push(entry),
            }
        }
        record.access = access
            .query_map([&key], |r| {
                Ok(AccessRecord {
                    account: r.get(0)?,
                    role: r.get(1)?,
                    added_by: r.get(2)?,
                    added_at: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        result.push(record);
    }
    Ok(result)
}
