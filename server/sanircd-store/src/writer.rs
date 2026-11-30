//! The writer thread: owns the connection and commits requests in batches.

use std::sync::mpsc::{Receiver, SyncSender};

use rusqlite::{Connection, Transaction, params};

use crate::{AccountRecord, StoreError};

pub(crate) enum Op {
    Create(AccountRecord),
    SetPassword { key: String, password: String },
    Drop { key: String },
    Touch { key: String, last_seen: i64 },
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
        Op::Create(record) => {
            let n = conn.execute(
                "INSERT INTO accounts (key, name, password, registered, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (key) DO NOTHING",
                params![
                    crate::key(&record.name),
                    record.name,
                    record.password,
                    record.registered,
                    record.last_seen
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
        Op::Drop { key } => {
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
        Op::Flush => {}
    }
    Ok(())
}

/// The batch-wide error each request gets when the transaction fails.
fn db_error(e: &StoreError) -> StoreError {
    match e {
        StoreError::Db(msg) => StoreError::Db(msg.clone()),
        other => StoreError::Db(other.to_string()),
    }
}
