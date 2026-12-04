//! The writer thread: owns the connection and commits requests in batches.

use std::sync::mpsc::{Receiver, SyncSender};

use rusqlite::{Connection, Transaction, params};

use crate::{AccountRecord, ChannelRecord, ChannelState, KlineRecord, StoreError};

/// Accounts and channels are given by key, except inside records.
pub(crate) enum Op {
    CreateAccount(AccountRecord),
    SetPassword {
        key: String,
        password: String,
    },
    SetCloak {
        key: String,
        cloak: bool,
    },
    AddCert {
        key: String,
        fingerprint: String,
        added_at: i64,
    },
    RemoveCert {
        key: String,
        fingerprint: String,
    },
    DropAccount {
        key: String,
    },
    Touch {
        key: String,
        last_seen: i64,
    },
    CreateChannel(ChannelRecord),
    DropChannel {
        key: String,
    },
    SetAccess {
        channel: String,
        account: String,
        role: Option<String>,
        added_by: String,
        added_at: i64,
    },
    SetFounder {
        channel: String,
        account: String,
    },
    SaveChannelState {
        channel: String,
        state: ChannelState,
    },
    AddKline(KlineRecord),
    RemoveKline {
        mask: String,
    },
    Flush,
}

pub(crate) struct Request {
    pub(crate) op: Op,
    /// `None` for fire-and-forget requests.
    pub(crate) reply: Option<SyncSender<Result<(), StoreError>>>,
}

/// Runs until every sender is dropped.
pub(crate) fn run(mut conn: Connection, rx: Receiver<Request>) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        let results = commit_batch(&mut conn, &batch);
        for (request, result) in batch.into_iter().zip(results) {
            // Errors of fire-and-forget requests are dropped here.
            if let Some(reply) = request.reply {
                let _ = reply.send(result);
            }
        }
    }
}

/// Runs the batch in one transaction, each request in its own savepoint, so a
/// failing request leaves the others alone. Returns one result per request.
fn commit_batch(conn: &mut Connection, batch: &[Request]) -> Vec<Result<(), StoreError>> {
    let fail_all = |e: &StoreError| batch.iter().map(|_| Err(db_error(e))).collect();
    let mut tx = match conn.transaction() {
        Ok(tx) => tx,
        Err(e) => return fail_all(&e.into()),
    };
    let mut results = Vec::with_capacity(batch.len());
    for request in batch {
        results.push(apply_in_savepoint(&mut tx, &request.op));
        // Some errors (e.g. disk full) make SQLite roll back the whole
        // transaction; nothing in this batch can be trusted then.
        if tx.is_autocommit() {
            return fail_all(&StoreError::Db("transaction rolled back".into()));
        }
    }
    match tx.commit() {
        Ok(()) => results,
        Err(e) => fail_all(&e.into()),
    }
}

fn apply_in_savepoint(tx: &mut Transaction<'_>, op: &Op) -> Result<(), StoreError> {
    let sp = tx.savepoint()?;
    apply(&sp, op)?;
    sp.commit()?;
    Ok(())
}

fn apply(conn: &Connection, op: &Op) -> Result<(), StoreError> {
    match op {
        Op::CreateAccount(record) => {
            let n = conn.execute(
                "INSERT INTO accounts (key, name, password, registered, last_seen, cloak)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (key) DO NOTHING",
                params![
                    crate::key(&record.name),
                    record.name,
                    record.password,
                    record.registered,
                    record.last_seen,
                    record.cloak
                ],
            )?;
            if n == 0 {
                return Err(StoreError::Exists);
            }
        }
        Op::SetPassword { key, password } => {
            let n = conn.execute(
                "UPDATE accounts SET password = ?2 WHERE key = ?1",
                params![key, password],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::SetCloak { key, cloak } => {
            let n = conn.execute(
                "UPDATE accounts SET cloak = ?2 WHERE key = ?1",
                params![key, cloak],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::AddCert {
            key,
            fingerprint,
            added_at,
        } => {
            if !exists(conn, "accounts", key)? {
                return Err(StoreError::NotFound);
            }
            let n = conn.execute(
                "INSERT INTO account_certs (fingerprint, account, added_at)
                 VALUES (?1, ?2, ?3) ON CONFLICT (fingerprint) DO NOTHING",
                params![fingerprint, key, added_at],
            )?;
            if n == 0 {
                return Err(StoreError::Exists);
            }
        }
        Op::RemoveCert { key, fingerprint } => {
            let n = conn.execute(
                "DELETE FROM account_certs WHERE fingerprint = ?1 AND account = ?2",
                params![fingerprint, key],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::DropAccount { key } => {
            // Cascades to the channels it founded, its access entries and
            // its certificate fingerprints.
            let n = conn.execute("DELETE FROM accounts WHERE key = ?1", params![key])?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::Touch { key, last_seen } => {
            conn.execute(
                "UPDATE accounts SET last_seen = ?2 WHERE key = ?1",
                params![key, last_seen],
            )?;
        }
        Op::CreateChannel(record) => create_channel(conn, record)?,
        Op::DropChannel { key } => {
            // Cascades to its bans and access list.
            let n = conn.execute("DELETE FROM channels WHERE key = ?1", params![key])?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::SetAccess {
            channel,
            account,
            role: Some(role),
            added_by,
            added_at,
        } => {
            if !exists(conn, "channels", channel)? || !exists(conn, "accounts", account)? {
                return Err(StoreError::NotFound);
            }
            conn.execute(
                "INSERT INTO channel_access (channel, account, role, added_by, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (channel, account) DO UPDATE SET
                     role = excluded.role,
                     added_by = excluded.added_by,
                     added_at = excluded.added_at",
                params![channel, account, role, added_by, added_at],
            )?;
        }
        Op::SetAccess {
            channel,
            account,
            role: None,
            ..
        } => {
            let n = conn.execute(
                "DELETE FROM channel_access WHERE channel = ?1 AND account = ?2",
                params![channel, account],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::SetFounder { channel, account } => {
            if !exists(conn, "accounts", account)? {
                return Err(StoreError::NotFound);
            }
            let n = conn.execute(
                "UPDATE channels SET founder = ?2 WHERE key = ?1",
                params![channel, account],
            )?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::SaveChannelState { channel, state } => {
            // An unknown channel is not an error: it may have been dropped
            // while the change was queued.
            if write_state(conn, channel, state)? {
                write_lists(conn, channel, state)?;
            }
        }
        Op::AddKline(k) => {
            // Replacing keeps nothing of the old one, so delete and insert
            // (also moves it to the end of the list order).
            conn.execute("DELETE FROM klines WHERE mask = ?1", params![k.mask])?;
            conn.execute(
                "INSERT INTO klines (mask, reason, set_by, set_at, expires)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![k.mask, k.reason, k.set_by, k.set_at, k.expires],
            )?;
        }
        Op::RemoveKline { mask } => {
            let n = conn.execute("DELETE FROM klines WHERE mask = ?1", params![mask])?;
            if n == 0 {
                return Err(StoreError::NotFound);
            }
        }
        Op::Flush => {}
    }
    Ok(())
}

fn create_channel(conn: &Connection, record: &ChannelRecord) -> Result<(), StoreError> {
    let key = crate::key(&record.name);
    let founder = crate::key(&record.founder);
    if !exists(conn, "accounts", &founder)? {
        return Err(StoreError::NotFound);
    }
    let n = conn.execute(
        "INSERT INTO channels (key, name, founder, registered, modes)
         VALUES (?1, ?2, ?3, ?4, '') ON CONFLICT (key) DO NOTHING",
        params![key, record.name, founder, record.registered],
    )?;
    if n == 0 {
        return Err(StoreError::Exists);
    }
    write_state(conn, &key, &record.state)?;
    write_lists(conn, &key, &record.state)?;
    let mut insert = conn.prepare(
        "INSERT INTO channel_access (channel, account, role, added_by, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (channel, account) DO UPDATE SET
             role = excluded.role,
             added_by = excluded.added_by,
             added_at = excluded.added_at",
    )?;
    for entry in &record.access {
        let account = crate::key(&entry.account);
        if !exists(conn, "accounts", &account)? {
            // The savepoint rolls back the channel too.
            return Err(StoreError::NotFound);
        }
        insert.execute(params![
            key,
            account,
            entry.role,
            entry.added_by,
            entry.added_at
        ])?;
    }
    Ok(())
}

/// Writes the state's columns (not the bans). Returns whether the channel
/// exists.
fn write_state(conn: &Connection, key: &str, state: &ChannelState) -> Result<bool, StoreError> {
    let topic = state.topic.as_ref();
    let n = conn.execute(
        "UPDATE channels SET topic = ?2, topic_setter = ?3, topic_time = ?4,
             modes = ?5, chan_key = ?6, user_limit = ?7
         WHERE key = ?1",
        params![
            key,
            topic.map(|t| &t.text),
            topic.map(|t| &t.setter),
            topic.map(|t| t.set_at),
            state.modes,
            state.key,
            state.limit
        ],
    )?;
    Ok(n > 0)
}

/// Replaces the channel's lists: bans, ban exceptions, invite exceptions.
fn write_lists(conn: &Connection, key: &str, state: &ChannelState) -> Result<(), StoreError> {
    conn.execute("DELETE FROM channel_bans WHERE channel = ?1", params![key])?;
    let mut insert = conn.prepare(
        "INSERT INTO channel_bans (channel, mask, setter, set_at, kind)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (kind, list) in [
        ("b", &state.bans),
        ("e", &state.excepts),
        ("I", &state.invex),
    ] {
        for entry in list {
            insert.execute(params![key, entry.mask, entry.setter, entry.set_at, kind])?;
        }
    }
    Ok(())
}

/// Whether `table` has a row with this key. `table` is a constant.
fn exists(conn: &Connection, table: &str, key: &str) -> Result<bool, StoreError> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE key = ?1)");
    Ok(conn.query_row(&sql, params![key], |r| r.get(0))?)
}

/// The batch-wide error each request gets when the transaction fails.
fn db_error(e: &StoreError) -> StoreError {
    match e {
        StoreError::Db(msg) => StoreError::Db(msg.clone()),
        other => StoreError::Db(other.to_string()),
    }
}
