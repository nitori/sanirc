//! The background thread that owns all log files and history databases.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::format::raw_line;
use crate::history::{History, HistoryRow};
use crate::names::file_name;
use crate::rotate::{RotatingFile, Rotation};

/// Unflushed writes reach the disk at least this often.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// How long [`Logger::sync`] waits for the writer.
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);
/// Old history is deleted this often (and when a database is opened).
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// Where and how to write.
///
/// ```text
/// <logs>/<network>/raw.log
/// <logs>/<network>/channels/<target>/chat.log
/// <history>/<network>.sqlite
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogConfig {
    pub logs_dir: PathBuf,
    pub history_dir: PathBuf,
    pub raw: Rotation,
    /// Its `keep_days` also applies to the history.
    pub chat: Rotation,
}

impl LogConfig {
    pub fn history_path(&self, network: &str) -> PathBuf {
        self.history_dir
            .join(format!("{}.sqlite", file_name(network.as_bytes())))
    }

    fn raw_path(&self, network: &str) -> PathBuf {
        self.logs_dir
            .join(file_name(network.as_bytes()))
            .join("raw.log")
    }

    /// One folder per conversation, holding its current file and rotated parts.
    /// A query whose nick changes continues in the new nick's folder: nicks
    /// get reused, so following them would mix up conversations.
    fn chat_path(&self, network: &str, target: &[u8]) -> PathBuf {
        self.logs_dir
            .join(file_name(network.as_bytes()))
            .join("channels")
            .join(file_name(target))
            .join("chat.log")
    }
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
    /// Flush everything, then answer.
    Sync(Sender<()>),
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

    pub fn configure(&mut self, config: LogConfig) {
        if config != self.config {
            self.config = config.clone();
            self.send(Msg::Configure(config));
        }
    }

    /// Wait (briefly) until everything recorded so far is on disk.
    pub fn sync(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Msg::Sync(tx));
        let _ = rx.recv_timeout(SYNC_TIMEOUT);
    }

    /// The last `n` history lines of `target` on `network`, oldest first.
    pub fn recent(&self, network: &str, target: &[u8], n: usize) -> Vec<HistoryRow> {
        if n == 0 {
            return Vec::new();
        }
        self.sync();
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
                Ok(Msg::Sync(done)) => {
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

    fn configure(&mut self, config: LogConfig) {
        if config.logs_dir != self.config.logs_dir || config.history_dir != self.config.history_dir
        {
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
                let path = self.config.raw_path(&network);
                let (rotation, tz) = (self.config.raw, self.tz.clone());
                let file = self
                    .raw
                    .entry(network)
                    .or_insert_with(|| RotatingFile::new(path.clone(), rotation, tz.clone()));
                let result = file.write_line(&raw_line(time, outgoing, &line, &tz), today);
                self.check(path, result);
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

    /// The history database of `network`, opened (and pruned) on first use.
    fn db(&mut self, network: &str) -> Option<&History> {
        if !self.history.contains_key(network) {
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

    #[test]
    fn writes_logs_and_history() {
        let dir = std::env::temp_dir().join(format!("sanirc-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rotation = Rotation {
            max_size: 1 << 20,
            daily: false,
            keep_days: None,
        };
        let config = LogConfig {
            logs_dir: dir.join("logs"),
            history_dir: dir.join("history"),
            raw: rotation,
            chat: rotation,
        };
        let mut logger = Logger::start(config.clone());
        let net = "Libera.Chat".to_string();
        logger.record(Record::Raw {
            network: net.clone(),
            time: Timestamp::UNIX_EPOCH,
            outgoing: true,
            line: b"PING x".to_vec(),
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
        assert!(raw.ends_with(" > PING x\n"), "{raw}");

        logger.shutdown();
        logger.record(Record::Chat {
            network: net,
            target: b"#a/b".to_vec(),
            line: "ignored after shutdown".into(),
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
