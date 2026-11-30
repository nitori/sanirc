//! The background thread that owns all log files and history databases.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::format::{raw_line, raw_note};
use crate::history::{History, HistoryRow};
use crate::names::file_name;
use crate::rotate::{RotatingFile, Rotation};

/// Unflushed writes reach the disk at least this often.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// How long [`Logger::sync`] waits for the writer.
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);
/// How long [`Logger::rename_network`] waits for the writer.
const RENAME_TIMEOUT: Duration = Duration::from_secs(5);
/// Old history is deleted this often (and when a database is opened).
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// Where and how to write. Everything of a network is in one folder, so a
/// rename moves it as a whole:
///
/// ```text
/// <logs>/<network>/raw.log
/// <logs>/<network>/history.sqlite
/// <logs>/<network>/channels/<target>/chat.log
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogConfig {
    pub logs_dir: PathBuf,
    pub raw: Rotation,
    /// Its `keep_days` also applies to the history.
    pub chat: Rotation,
}

impl LogConfig {
    pub fn history_path(&self, network: &str) -> PathBuf {
        self.network_dir(network).join("history.sqlite")
    }

    /// The folder of everything logged for `network`.
    fn network_dir(&self, network: &str) -> PathBuf {
        self.logs_dir.join(file_name(network.as_bytes()))
    }

    fn raw_path(&self, network: &str) -> PathBuf {
        self.network_dir(network).join("raw.log")
    }

    /// One folder per conversation, holding its current file and rotated parts.
    /// A query whose nick changes continues in the new nick's folder: nicks
    /// get reused, so following them would mix up conversations.
    fn chat_path(&self, network: &str, target: &[u8]) -> PathBuf {
        self.network_dir(network)
            .join("channels")
            .join(file_name(target))
            .join("chat.log")
    }
}

/// Rename `from` to `to` unless `to` is something else that already exists
/// (it is never overwritten). A change of case only is a rename too, also
/// where the file system ignores case. Returns whether it was renamed.
fn rename_path(from: &Path, to: &Path) -> std::io::Result<bool> {
    if from == to || !from.exists() || !target_free(from, to) {
        return Ok(false);
    }
    std::fs::rename(from, to)?;
    Ok(true)
}

/// `from` can become `to` without overwriting anything: `to` doesn't exist, or
/// only "exists" because it is `from` under another case on a file system that
/// ignores case (then no entry is spelled exactly like `to`).
fn target_free(from: &Path, to: &Path) -> bool {
    if !to.exists() {
        return true;
    }
    let to_name = to.file_name().unwrap_or_default();
    let case_only = from
        .to_string_lossy()
        .eq_ignore_ascii_case(&to.to_string_lossy());
    let spelled_exactly = to
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .is_some_and(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|e| e.file_name() == to_name)
        });
    case_only && !spelled_exactly
}

/// Something to write. `network` names the network's files (its name in
/// `networks.toml`, or the host); `target` is a case-folded channel or nick.
#[derive(Debug)]
pub enum Record {
    /// A protocol line, already redacted.
    Raw {
        network: String,
        time: Timestamp,
        outgoing: bool,
        line: Vec<u8>,
    },
    /// A note in the raw log (a connection attempt, its outcome, …).
    RawNote {
        network: String,
        time: Timestamp,
        text: String,
    },
    /// A formatted chat log line.
    Chat {
        network: String,
        target: Vec<u8>,
        line: String,
    },
    /// A history line, for replay.
    History {
        network: String,
        target: Vec<u8>,
        row: HistoryRow,
    },
}

enum Msg {
    Record(Record),
    Configure(LogConfig),
    RenameNetwork {
        old: String,
        new: String,
        /// Whether the files are under `new` now.
        done: Sender<bool>,
    },
    /// Flush everything (after moving `network`'s history from the old
    /// location, if it is still there), then answer.
    Sync {
        done: Sender<()>,
        network: Option<String>,
    },
    Shutdown,
}

/// Handle to the writer thread. Dropping it flushes and stops the thread.
pub struct Logger {
    tx: Option<Sender<Msg>>,
    thread: Option<JoinHandle<()>>,
    config: LogConfig,
}

impl Logger {
    pub fn start(config: LogConfig) -> Self {
        let (tx, rx) = mpsc::channel();
        let state = State::new(config.clone());
        let thread = std::thread::Builder::new()
            .name("sanirc-log".into())
            .spawn(move || state.run(rx))
            .map_err(|e| log::error!("cannot start the log writer: {e}"))
            .ok();
        Self {
            tx: thread.is_some().then_some(tx),
            thread,
            config,
        }
    }

    pub fn config(&self) -> &LogConfig {
        &self.config
    }

    pub fn record(&self, record: Record) {
        self.send(Msg::Record(record));
    }

    /// A network was renamed: its log folder and history follow (unless the
    /// new name has some already). Later records use the new name.
    ///
    /// `old` is the name the network's files are under now. Returns whether
    /// they are under `new` afterwards (also when there were none yet). If
    /// not, nothing was moved and the caller should keep logging under `old`.
    pub fn rename_network(&self, old: &str, new: &str) -> bool {
        let (done, answer) = mpsc::channel();
        self.send(Msg::RenameNetwork {
            old: old.to_string(),
            new: new.to_string(),
            done,
        });
        answer.recv_timeout(RENAME_TIMEOUT).unwrap_or(false)
    }

    pub fn configure(&mut self, config: LogConfig) {
        if config != self.config {
            self.config = config.clone();
            self.send(Msg::Configure(config));
        }
    }

    /// Wait (briefly) until everything recorded so far is on disk.
    pub fn sync(&self) {
        self.sync_network(None);
    }

    fn sync_network(&self, network: Option<&str>) {
        let (done, rx) = mpsc::channel();
        self.send(Msg::Sync {
            done,
            network: network.map(str::to_string),
        });
        let _ = rx.recv_timeout(SYNC_TIMEOUT);
    }

    /// The last `n` history lines of `target` on `network`, oldest first.
    pub fn recent(&self, network: &str, target: &[u8], n: usize) -> Vec<HistoryRow> {
        if n == 0 {
            return Vec::new();
        }
        self.sync_network(Some(network));
        let path = self.config.history_path(network);
        let Some(history) = History::open_read(&path) else {
            return Vec::new();
        };
        history.recent(target, n).unwrap_or_else(|e| {
            log::warn!("cannot read {}: {e}", path.display());
            Vec::new()
        })
    }

    /// Flush and stop the writer thread.
    pub fn shutdown(&mut self) {
        self.send(Msg::Shutdown);
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(msg);
        }
    }
}

impl Drop for Logger {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Delete history older than the chat logs are kept, if they aren't kept forever.
fn prune(db: &History, config: &LogConfig, path: &std::path::Path) {
    let Some(days) = config.chat.keep_days else {
        return;
    };
    let cutoff = Timestamp::now().as_millisecond() - i64::from(days) * 24 * 3600 * 1000;
    match db.prune(cutoff) {
        Ok(0) => {}
        Ok(n) => log::info!("deleted {n} old history lines from {}", path.display()),
        Err(e) => log::warn!("cannot prune {}: {e}", path.display()),
    }
}

struct State {
    config: LogConfig,
    tz: TimeZone,
    raw: HashMap<String, RotatingFile>,
    chat: HashMap<(String, Vec<u8>), RotatingFile>,
    history: HashMap<String, History>,
    /// History rows waiting for the next flush, per network.
    pending: HashMap<String, Vec<(Vec<u8>, HistoryRow)>>,
    /// Files that failed once; warned about only once.
    failed: HashSet<PathBuf>,
}

impl State {
    fn new(config: LogConfig) -> Self {
        Self {
            config,
            tz: TimeZone::system(),
            raw: HashMap::new(),
            chat: HashMap::new(),
            history: HashMap::new(),
            pending: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    fn run(mut self, rx: Receiver<Msg>) {
        let mut last_flush = Instant::now();
        let mut last_prune = Instant::now();
        loop {
            if last_prune.elapsed() >= PRUNE_EVERY {
                self.prune_all();
                last_prune = Instant::now();
            }
            let wait = FLUSH_EVERY.saturating_sub(last_flush.elapsed());
            match rx.recv_timeout(wait) {
                Ok(Msg::Record(r)) => self.write(r),
                Ok(Msg::Configure(c)) => self.configure(c),
                Ok(Msg::RenameNetwork { old, new, done }) => {
                    let _ = done.send(self.rename_network(&old, &new));
                }
                Ok(Msg::Sync { done, network }) => {
                    if let Some(network) = network {
                        self.migrate_history(&network);
                    }
                    self.flush();
                    last_flush = Instant::now();
                    let _ = done.send(());
                }
                Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                    self.flush();
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if last_flush.elapsed() >= FLUSH_EVERY {
                self.flush();
                last_flush = Instant::now();
            }
        }
    }

    /// Close everything of `old` (renaming open files fails on Windows), then
    /// rename its folder (logs and history) to `new`. Returns whether its
    /// files are under `new` now (also when there were none).
    fn rename_network(&mut self, old: &str, new: &str) -> bool {
        if old == new {
            return true;
        }
        self.flush();
        self.raw.remove(old);
        self.chat.retain(|(n, _), _| n != old);
        self.history.remove(old);
        // A history still in the old location goes along with the folder.
        self.migrate_history(old);
        let (from, to) = (self.config.network_dir(old), self.config.network_dir(new));
        match rename_path(&from, &to) {
            Ok(true) => {
                log::info!("renamed {} to {}", from.display(), to.display());
                true
            }
            // Nothing logged yet.
            Ok(false) if !from.exists() => true,
            Ok(false) => {
                log::warn!(
                    "logs of {old} not renamed to {new}: {} exists already",
                    to.display()
                );
                false
            }
            Err(e) => {
                log::warn!("cannot rename {}: {e}", from.display());
                false
            }
        }
    }

    fn configure(&mut self, config: LogConfig) {
        if config.logs_dir != self.config.logs_dir {
            self.flush();
            self.raw.clear();
            self.chat.clear();
            self.history.clear();
        }
        for f in self.raw.values_mut() {
            f.set_rotation(config.raw);
        }
        for f in self.chat.values_mut() {
            f.set_rotation(config.chat);
        }
        self.config = config;
    }

    fn write(&mut self, record: Record) {
        let today = Timestamp::now().to_zoned_datetime(self.tz.clone()).date();
        match record {
            Record::Raw {
                network,
                time,
                outgoing,
                line,
            } => {
                let line = raw_line(time, outgoing, &line, &self.tz);
                self.write_raw(network, &line, today);
            }
            Record::RawNote {
                network,
                time,
                text,
            } => {
                let line = raw_note(time, &text, &self.tz);
                self.write_raw(network, &line, today);
            }
            Record::Chat {
                network,
                target,
                line,
            } => {
                let path = self.config.chat_path(&network, &target);
                let (rotation, tz) = (self.config.chat, self.tz.clone());
                let file = self
                    .chat
                    .entry((network, target))
                    .or_insert_with(|| RotatingFile::new(path.clone(), rotation, tz));
                let result = file.write_line(line.as_bytes(), today);
                self.check(path, result);
            }
            Record::History {
                network,
                target,
                row,
            } => self.pending.entry(network).or_default().push((target, row)),
        }
    }

    fn write_raw(&mut self, network: String, line: &[u8], today: jiff::civil::Date) {
        let path = self.config.raw_path(&network);
        let (rotation, tz) = (self.config.raw, self.tz.clone());
        let file = self
            .raw
            .entry(network)
            .or_insert_with(|| RotatingFile::new(path.clone(), rotation, tz));
        let result = file.write_line(line, today);
        self.check(path, result);
    }

    /// The history database of `network`, opened (and pruned) on first use.
    /// Move `network`'s history from where earlier versions kept it
    /// (`history/<network>.sqlite` next to the logs folder) into its folder,
    /// unless it has one there already.
    fn migrate_history(&self, network: &str) {
        let new = self.config.history_path(network);
        let Some(old_dir) = self.config.logs_dir.parent().map(|p| p.join("history")) else {
            return;
        };
        let old = old_dir.join(format!("{}.sqlite", file_name(network.as_bytes())));
        if new.exists() || !old.exists() || self.history.contains_key(network) {
            return;
        }
        if let Some(dir) = new.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            log::warn!("cannot create {}: {e}", dir.display());
            return;
        }
        match std::fs::rename(&old, &new) {
            Ok(()) => {
                // SQLite's side files, if a crash left them.
                for suffix in ["-wal", "-shm"] {
                    let side = |p: &Path| PathBuf::from(format!("{}{suffix}", p.display()));
                    let _ = rename_path(&side(&old), &side(&new));
                }
                log::info!("moved {} to {}", old.display(), new.display());
                // Gone once every network's history has moved.
                let _ = std::fs::remove_dir(&old_dir);
            }
            Err(e) => log::warn!("cannot move {}: {e}", old.display()),
        }
    }

    fn db(&mut self, network: &str) -> Option<&History> {
        if !self.history.contains_key(network) {
            self.migrate_history(network);
            let path = self.config.history_path(network);
            match History::open(&path) {
                Ok(db) => {
                    prune(&db, &self.config, &path);
                    self.history.insert(network.to_string(), db);
                }
                Err(e) => {
                    self.check(path, Err(std::io::Error::other(e)));
                    return None;
                }
            }
        }
        self.history.get(network)
    }

    /// Delete old history from every open database.
    fn prune_all(&self) {
        for (network, db) in &self.history {
            prune(db, &self.config, &self.config.history_path(network));
        }
    }

    fn flush(&mut self) {
        let mut errors = Vec::new();
        for f in self.raw.values_mut().chain(self.chat.values_mut()) {
            if let Err(e) = f.flush() {
                errors.push(e);
            }
        }
        for e in errors {
            log::warn!("log flush failed: {e}");
        }
        for (network, rows) in std::mem::take(&mut self.pending) {
            if rows.is_empty() || self.db(&network).is_none() {
                continue;
            }
            let path = self.config.history_path(&network);
            let db = self.history.get_mut(&network).expect("opened by db()");
            let result = db.insert(&rows).map_err(std::io::Error::other);
            self.check(path, result);
        }
    }

    fn check(&mut self, path: PathBuf, result: std::io::Result<()>) {
        match result {
            Ok(()) => {
                self.failed.remove(&path);
            }
            Err(e) => {
                if self.failed.insert(path.clone()) {
                    log::warn!("cannot write {}: {e}", path.display());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(dir: &Path) -> LogConfig {
        let rotation = Rotation {
            max_size: 1 << 20,
            daily: false,
            keep_days: None,
        };
        LogConfig {
            logs_dir: dir.join("logs"),
            raw: rotation,
            chat: rotation,
        }
    }

    fn row(text: &str) -> HistoryRow {
        HistoryRow {
            time_ms: 1,
            own_nick: b"me".to_vec(),
            highlight: false,
            raw: format!(":bob!b@h PRIVMSG #c :{text}").into_bytes(),
            msgid: None,
        }
    }

    #[test]
    fn history_moves_from_the_old_location() {
        let dir = std::env::temp_dir().join(format!("sanirc-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("history/Libera.Chat.sqlite");
        let mut db = History::open(&old).unwrap();
        db.insert(&[(b"#c".to_vec(), row("old"))]).unwrap();
        drop(db);

        let mut logger = Logger::start(config(&dir));
        // Replay finds it, moved into the network's folder.
        assert_eq!(logger.recent("Libera.Chat", b"#c", 10), vec![row("old")]);
        assert!(dir.join("logs/Libera.Chat/history.sqlite").exists());
        assert!(!old.exists());
        assert!(!dir.join("history").exists(), "emptied old folder removed");

        // Writing goes on in the moved database.
        logger.record(Record::History {
            network: "Libera.Chat".into(),
            target: b"#c".to_vec(),
            row: row("new"),
        });
        assert_eq!(logger.recent("Libera.Chat", b"#c", 10).len(), 2);
        logger.shutdown();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_logs_and_history() {
        let dir = std::env::temp_dir().join(format!("sanirc-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut logger = Logger::start(config(&dir));
        let net = "Libera.Chat".to_string();
        logger.record(Record::Raw {
            network: net.clone(),
            time: Timestamp::UNIX_EPOCH,
            outgoing: true,
            line: b"PING x".to_vec(),
        });
        logger.record(Record::RawNote {
            network: net.clone(),
            time: Timestamp::UNIX_EPOCH,
            text: "Disconnected: gone".into(),
        });
        logger.record(Record::Chat {
            network: net.clone(),
            target: b"#a/b".to_vec(),
            line: "[t] <bob> hi".into(),
        });
        let row = HistoryRow {
            time_ms: 1,
            own_nick: b"me".to_vec(),
            highlight: false,
            raw: b":bob!b@h PRIVMSG #a/b :hi".to_vec(),
            msgid: None,
        };
        logger.record(Record::History {
            network: net.clone(),
            target: b"#a/b".to_vec(),
            row: row.clone(),
        });

        // `recent` syncs first, so the row is there right away.
        assert_eq!(logger.recent(&net, b"#a/b", 10), vec![row]);
        let channels = dir.join("logs/Libera.Chat/channels");
        let chat = std::fs::read_to_string(channels.join("#a%2Fb/chat.log")).unwrap();
        assert_eq!(chat, "[t] <bob> hi\n");
        let raw = std::fs::read_to_string(dir.join("logs/Libera.Chat/raw.log")).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2, "{raw}");
        assert!(lines[0].ends_with(" > PING x"), "{raw}");
        assert!(lines[1].ends_with(" * Disconnected: gone"), "{raw}");

        // A network that never logged anything: nothing to move, use the new name.
        assert!(logger.rename_network("Quiet", "Silent"));

        // The new name has logs already: nothing moves, the caller keeps
        // using the old name.
        std::fs::create_dir_all(dir.join("logs/Taken")).unwrap();
        assert!(!logger.rename_network(&net, "Taken"));
        assert!(dir.join("logs/Libera.Chat/raw.log").exists());
        assert!(dir.join("logs/Libera.Chat/history.sqlite").exists());
        assert!(!dir.join("logs/Taken/history.sqlite").exists());

        // Renaming the network moves its logs and history, with files open.
        assert!(logger.rename_network(&net, "Libera"));
        logger.record(Record::Chat {
            network: "Libera".into(),
            target: b"#a/b".to_vec(),
            line: "[t] <bob> after".into(),
        });
        assert_eq!(logger.recent("Libera", b"#a/b", 10).len(), 1);
        assert!(!dir.join("logs/Libera.Chat").exists());
        assert!(dir.join("logs/Libera/history.sqlite").exists());
        let chat =
            std::fs::read_to_string(dir.join("logs/Libera/channels/#a%2Fb/chat.log")).unwrap();
        assert_eq!(chat, "[t] <bob> hi\n[t] <bob> after\n");

        logger.shutdown();
        logger.record(Record::Chat {
            network: net,
            target: b"#a/b".to_vec(),
            line: "ignored after shutdown".into(),
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("sanirc-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        // The target exists: left alone.
        assert!(!rename_path(&dir.join("a"), &dir.join("b")).unwrap());
        assert!(dir.join("a").exists());
        // A free target, and a change of case only.
        assert!(rename_path(&dir.join("a"), &dir.join("c")).unwrap());
        assert!(rename_path(&dir.join("c"), &dir.join("C")).unwrap());
        assert!(dir.join("C").exists());
        // Nothing to rename.
        assert!(!rename_path(&dir.join("missing"), &dir.join("d")).unwrap());
        // On a case-sensitive file system `B` and `b` are two folders: kept apart.
        if !dir.join("B").exists() {
            std::fs::create_dir_all(dir.join("B")).unwrap();
            assert!(!rename_path(&dir.join("C"), &dir.join("b")).unwrap());
            assert!(!rename_path(&dir.join("b"), &dir.join("B")).unwrap());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
