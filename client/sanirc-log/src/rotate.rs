//! A log file that is rotated by size (and optionally daily): the current
//! file stays plain text; a full one is renamed with its date and gzipped in
//! the background, and old compressed parts can be deleted after some days.
//!
//! ```text
//! raw.log                     current
//! raw_2026-11-28.log.gz       rotated
//! raw_2026-11-29_r01.log.gz   a second part of the same day
//! ```

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::civil::Date;
use jiff::tz::TimeZone;

/// When to start a new file, and how long to keep old ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotation {
    /// Bytes; a file never grows past this (unless one line is bigger).
    pub max_size: u64,
    /// Also start a new file each day.
    pub daily: bool,
    /// Delete rotated parts older than this many days; `None` keeps them.
    pub keep_days: Option<u32>,
}

/// Whether a file of `size` bytes written on `file_date` must be rotated
/// before appending `incoming` bytes on `today`. An empty file never is.
pub fn should_rotate(
    size: u64,
    incoming: u64,
    rotation: &Rotation,
    file_date: Option<Date>,
    today: Date,
) -> bool {
    size > 0
        && (size + incoming > rotation.max_size
            || (rotation.daily && file_date.is_some_and(|d| d != today)))
}

pub struct RotatingFile {
    path: PathBuf,
    rotation: Rotation,
    file: Option<BufWriter<File>>,
    size: u64,
    /// The local date of the file's first line (for daily rotation).
    date: Option<Date>,
    tz: TimeZone,
    /// Compress rotated parts on a background thread (off in tests).
    background: bool,
}

impl RotatingFile {
    /// The file is opened (appending) on the first write.
    pub fn new(path: PathBuf, rotation: Rotation, tz: TimeZone) -> Self {
        Self {
            path,
            rotation,
            file: None,
            size: 0,
            date: None,
            tz,
            background: true,
        }
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
    }

    /// Append `line` and a newline.
    pub fn write_line(&mut self, line: &[u8], today: Date) -> io::Result<()> {
        if self.file.is_none() {
            self.open()?;
        }
        let incoming = line.len() as u64 + 1;
        if should_rotate(self.size, incoming, &self.rotation, self.date, today) {
            self.rotate(today)?;
            self.open()?;
        }
        if self.size == 0 {
            self.date = Some(today);
        }
        let file = self.file.as_mut().expect("opened above");
        file.write_all(line)?;
        file.write_all(b"\n")?;
        self.size += incoming;
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }

    fn open(&mut self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let meta = file.metadata()?;
        self.size = meta.len();
        self.date = (self.size > 0)
            .then(|| meta.modified().ok())
            .flatten()
            .and_then(|t| local_date(t, &self.tz));
        self.file = Some(BufWriter::new(file));
        Ok(())
    }

    /// Close the current file, rename it with its date, and compress it (and
    /// any part a crash left uncompressed) in the background.
    fn rotate(&mut self, today: Date) -> io::Result<()> {
        if let Some(mut f) = self.file.take() {
            f.flush()?;
        }
        let date = self.date.unwrap_or(today);
        let target = free_part_name(&self.path, date);
        fs::rename(&self.path, &target)?;
        self.size = 0;
        self.date = None;
        if !self.background {
            return Ok(());
        }
        let (path, keep_days) = (self.path.clone(), self.rotation.keep_days);
        std::thread::spawn(move || {
            compress_parts(&path);
            if let Some(days) = keep_days {
                delete_old_parts(&path, days, SystemTime::now());
            }
        });
        Ok(())
    }
}

fn local_date(t: SystemTime, tz: &TimeZone) -> Option<Date> {
    let ts = jiff::Timestamp::try_from(t).ok()?;
    Some(ts.to_zoned_datetime(tz.clone()).date())
}

/// `dir/stem` and `.log` of a current file's path.
fn split(path: &Path) -> (PathBuf, String) {
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (dir, stem)
}

/// `stem_DATE.log`, or `stem_DATE_rNN.log` if that part (or its `.gz`) exists.
fn free_part_name(path: &Path, date: Date) -> PathBuf {
    let (dir, stem) = split(path);
    let taken = |p: &Path| p.exists() || p.with_extension("log.gz").exists();
    let first = dir.join(format!("{stem}_{date}.log"));
    if !taken(&first) {
        return first;
    }
    (1..)
        .map(|n| dir.join(format!("{stem}_{date}_r{n:02}.log")))
        .find(|p| !taken(p))
        .expect("an unused name exists")
}

/// The rotated parts of the file at `path` (`stem_*`), with their names.
fn parts(path: &Path) -> Vec<(PathBuf, String)> {
    let (dir, stem) = split(path);
    let prefix = format!("{stem}_");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // `stem_` followed by a date: not another file sharing the prefix.
            let rest = name.strip_prefix(&prefix)?;
            rest.get(..10)
                .is_some_and(|d| d.parse::<Date>().is_ok())
                .then(|| (e.path(), name))
        })
        .collect()
}

/// Gzip every rotated part of `path` that isn't compressed yet.
pub(crate) fn compress_parts(path: &Path) {
    for (part, name) in parts(path) {
        if name.ends_with(".log")
            && let Err(e) = gzip(&part)
        {
            log::warn!("could not compress {}: {e}", part.display());
        }
    }
}

/// `x.log` → `x.log.gz` (written to a temporary file first), then remove `x.log`.
fn gzip(path: &Path) -> io::Result<()> {
    let gz = path.with_extension("log.gz");
    let tmp = path.with_extension("log.gz.tmp");
    let result = (|| {
        let mut input = File::open(path)?;
        let out = File::create(&tmp)?;
        let mut enc = flate2::write::GzEncoder::new(out, flate2::Compression::default());
        io::copy(&mut input, &mut enc)?;
        enc.finish()?.sync_all()?;
        fs::rename(&tmp, &gz)?;
        fs::remove_file(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Delete compressed parts of `path` last modified more than `days` ago.
fn delete_old_parts(path: &Path, days: u32, now: SystemTime) {
    let max_age = Duration::from_secs(u64::from(days) * 24 * 3600);
    for (part, name) in parts(path) {
        let old = fs::metadata(&part)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > max_age);
        if name.ends_with(".log.gz")
            && old
            && let Err(e) = fs::remove_file(&part)
        {
            log::warn!("could not delete {}: {e}", part.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn rotation(max_size: u64, daily: bool) -> Rotation {
        Rotation {
            max_size,
            daily,
            keep_days: None,
        }
    }

    fn date(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sanirc-rotate-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn rotation_decisions() {
        let d1 = date("2026-11-28");
        let d2 = date("2026-11-29");
        let r = rotation(100, true);
        assert!(!should_rotate(0, 500, &r, None, d1), "empty file never");
        assert!(!should_rotate(50, 50, &r, Some(d1), d1));
        assert!(should_rotate(50, 51, &r, Some(d1), d1));
        assert!(should_rotate(10, 1, &r, Some(d1), d2), "new day");
        assert!(!should_rotate(10, 1, &rotation(100, false), Some(d1), d2));
    }

    #[test]
    fn rotates_by_size_and_compresses() {
        let dir = temp_dir("size");
        let path = dir.join("#chan.log");
        let today = date("2026-11-29");
        let mut f = RotatingFile::new(path.clone(), rotation(20, false), TimeZone::UTC);
        f.background = false;
        f.write_line(b"0123456789", today).unwrap(); // 11 bytes
        f.write_line(b"abcdefghij", today).unwrap(); // would be 22: rotate first
        f.write_line(b"klmnopqrst", today).unwrap(); // and again
        f.flush().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"klmnopqrst\n");

        // The background compression; run it here to be deterministic.
        compress_parts(&path);
        let mut names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "#chan.log",
                "#chan_2026-11-29.log.gz",
                "#chan_2026-11-29_r01.log.gz"
            ]
        );
        let mut text = String::new();
        flate2::read::GzDecoder::new(File::open(dir.join("#chan_2026-11-29.log.gz")).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "0123456789\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parts_ignore_other_files_with_the_same_prefix() {
        let dir = temp_dir("parts");
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "raw.log",
            "raw_2026-11-01.log.gz",
            "raw_backup.log",
            "rawx.log",
        ] {
            fs::write(dir.join(name), "x").unwrap();
        }
        let found: Vec<String> = parts(&dir.join("raw.log"))
            .into_iter()
            .map(|p| p.1)
            .collect();
        assert_eq!(found, ["raw_2026-11-01.log.gz"]);

        // Deleting by age: everything is older than "now + 2 days".
        let later = SystemTime::now() + Duration::from_secs(2 * 24 * 3600);
        delete_old_parts(&dir.join("raw.log"), 1, later);
        assert!(!dir.join("raw_2026-11-01.log.gz").exists());
        assert!(dir.join("raw_backup.log").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
