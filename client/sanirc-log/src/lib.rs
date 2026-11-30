//! Writing logs and history to disk (`docs/client/features/logging.md`):
//!
//! - chat logs: one readable file per channel or query, rotated by size, old
//!   parts gzipped ([`chat_line`], [`RotatingFile`]);
//! - the raw protocol log per network, rotated daily or by size, gzipped, old
//!   files deleted after a while;
//! - the history: raw lines per channel or query in SQLite, read back to
//!   replay a buffer when it opens ([`History`]).
//!
//! All writes go through a background thread ([`Logger`]), batched and flushed
//! every second, so the UI never waits on the disk and a crash loses at most a
//! moment.

mod format;
mod history;
mod names;
mod rotate;
mod writer;

pub use format::{chat_line, raw_line, raw_note, renamed_from_line};
pub use history::{History, HistoryRow};
pub use names::file_name;
pub use rotate::{RotatingFile, Rotation, should_rotate};
pub use writer::{LogConfig, Logger, Record};
