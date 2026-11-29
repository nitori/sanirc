//! The history used to replay buffers: per network one SQLite database with
//! the raw IRC lines of each channel and query (secrets redacted), as they
//! were received or sent. Replaying parses them again, so improvements to
//! parsing and display apply to old history too.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};

const SCHEMA_VERSION: i32 = 1;

/// One stored line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    /// When it happened, in milliseconds since the Unix epoch (server time if
    /// the server sent one).
    pub time_ms: i64,
    /// Our nick at the time, to tell our own lines from others'.
    pub own_nick: Vec<u8>,
    /// It was highlighted when it arrived.
    pub highlight: bool,
    /// The line without CRLF, tags included.
    pub raw: Vec<u8>,
    /// The `msgid` tag, for de-duplication with server history later.
    pub msgid: Option<String>,
}

pub struct History {
    conn: Connection,
}

impl History {
    /// Open (creating it if needed) the database at `path`.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS line (
                     id INTEGER PRIMARY KEY,
                     target BLOB NOT NULL,
                     time INTEGER NOT NULL,
                     own_nick BLOB NOT NULL,
                     highlight INTEGER NOT NULL,
                     raw BLOB NOT NULL,
                     msgid TEXT
                 );
                 CREATE INDEX IF NOT EXISTS line_target ON line (target, id);
                 CREATE INDEX IF NOT EXISTS line_msgid ON line (msgid) WHERE msgid IS NOT NULL;",
            )?;
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(Self { conn })
    }

    /// Open an existing database for reading; `None` if there is none yet.
    pub fn open_read(path: &Path) -> Option<Self> {
        if !path.exists() {
            return None;
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        match Connection::open_with_flags(path, flags) {
            Ok(conn) => Some(Self { conn }),
            Err(e) => {
                log::warn!("cannot open {}: {e}", path.display());
                None
            }
        }
    }

    /// Store rows, each under its target (case-folded channel or nick), in
    /// one transaction.
    pub fn insert(&mut self, rows: &[(Vec<u8>, HistoryRow)]) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO line (target, time, own_nick, highlight, raw, msgid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (target, r) in rows {
                stmt.execute(params![
                    target,
                    r.time_ms,
                    r.own_nick,
                    r.highlight,
                    r.raw,
                    r.msgid
                ])?;
            }
        }
        tx.commit()
    }

    /// Delete lines older than `before_ms`; returns how many.
    pub fn prune(&self, before_ms: i64) -> rusqlite::Result<usize> {
        self.conn
            .execute("DELETE FROM line WHERE time < ?1", params![before_ms])
    }

    /// The last `n` lines of `target`, oldest first.
    pub fn recent(&self, target: &[u8], n: usize) -> rusqlite::Result<Vec<HistoryRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT time, own_nick, highlight, raw, msgid FROM line
             WHERE target = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let limit = i64::try_from(n).unwrap_or(i64::MAX);
        let mut rows: Vec<HistoryRow> = stmt
            .query_map(params![target, limit], |r| {
                Ok(HistoryRow {
                    time_ms: r.get(0)?,
                    own_nick: r.get(1)?,
                    highlight: r.get(2)?,
                    raw: r.get(3)?,
                    msgid: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows.reverse();
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(i: i64) -> HistoryRow {
        HistoryRow {
            time_ms: i,
            own_nick: b"me".to_vec(),
            highlight: i % 2 == 0,
            raw: format!(":bob!b@h PRIVMSG #c :line {i}").into_bytes(),
            msgid: (i == 3).then(|| "abc".into()),
        }
    }

    #[test]
    fn insert_and_read_back_the_newest() {
        let dir = std::env::temp_dir().join(format!("sanirc-history-{}", std::process::id()));
        let path = dir.join("test.sqlite");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(History::open_read(&path).is_none());

        let mut h = History::open(&path).unwrap();
        let rows: Vec<_> = (1..=5).map(|i| (b"#c".to_vec(), row(i))).collect();
        h.insert(&rows).unwrap();
        h.insert(&[(b"bob".to_vec(), row(9))]).unwrap();

        let r = History::open_read(&path).unwrap();
        let got = r.recent(b"#c", 3).unwrap();
        assert_eq!(got, vec![row(3), row(4), row(5)]);
        assert_eq!(r.recent(b"bob", 10).unwrap(), vec![row(9)]);
        assert!(r.recent(b"#other", 10).unwrap().is_empty());
        drop((h, r));

        // Reopening keeps the data and the schema.
        let h = History::open(&path).unwrap();
        assert_eq!(h.recent(b"#c", 100).unwrap().len(), 5);

        assert_eq!(h.prune(3).unwrap(), 2, "times 1 and 2");
        assert_eq!(h.recent(b"#c", 100).unwrap().len(), 3);
        drop(h);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
