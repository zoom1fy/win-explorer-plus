#![forbid(unsafe_code)]
//! Shared logging setup for the `wxp` binaries.
//!
//! Every binary logs to daily rolling files in `<data dir>/logs` (`info` by
//! default) and to stderr (`warn` by default, so normal CLI output stays clean).
//! Each daily file is capped at [`MAX_LOG_FILE_BYTES`]; further writes rotate
//! into numbered parts of the same day. Only the most recent [`MAX_LOG_FILES`]
//! files (daily files and parts together) are kept per log prefix, so the logs
//! directory stays within roughly 35 MiB. `RUST_LOG` overrides both filters.
//!
//! Writes are synchronous under a mutex so a panic report emitted by the
//! installed panic hook reaches the file before `panic = "abort"` terminates
//! the process.

use std::any::Any;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use wxp_store::Paths;

/// Maximum size of one log file before rolling to the next numbered part.
pub const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;

/// Number of log files kept per prefix (daily files and size-rotated parts).
pub const MAX_LOG_FILES: usize = 7;

/// Initializes tracing and installs the panic-reporting hook.
///
/// * `file_prefix` — rolling file prefix, e.g. `"wxp.log"`;
/// * `file_filter` — default filter for the file layer when `RUST_LOG` is unset.
pub fn init(paths: &Paths, file_prefix: &str, file_filter: &str) -> anyhow::Result<()> {
    let file = DailyLogWriter::new(
        paths.logs_dir(),
        file_prefix,
        MAX_LOG_FILE_BYTES,
        MAX_LOG_FILES,
    )
    .context("initialize log file")?;
    let writer = SharedLogWriter::new(file);

    let file_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(file_filter));
    let stderr_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_filter(file_filter),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_target(false)
                .with_filter(stderr_filter),
        )
        .try_init()
        .context("initialize tracing")?;

    install_panic_hook();
    Ok(())
}

/// Logs panics through `tracing` before the previous hook runs, so diagnostics
/// contain the message, source location, thread and an optional backtrace even
/// when `panic = "abort"` ends the process immediately.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report_panic(info);
        previous(info);
    }));
}

fn report_panic(info: &PanicHookInfo<'_>) {
    let message = panic_payload(info.payload());
    let location = info.location().map_or_else(
        || "unknown".to_owned(),
        |location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        },
    );
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("unnamed");
    let backtrace = std::backtrace::Backtrace::capture();
    if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
        tracing::error!(
            message = %message,
            %location,
            thread = thread,
            %backtrace,
            "application panic"
        );
    } else {
        tracing::error!(
            message = %message,
            %location,
            thread = thread,
            "application panic"
        );
    }
}

fn panic_payload(payload: &(dyn Any + Send)) -> &str {
    if let Some(message) = payload.downcast_ref::<&str>() {
        message
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.as_str()
    } else {
        "non-string panic payload"
    }
}

struct SharedLogWriter {
    inner: Mutex<DailyLogWriter>,
}

impl SharedLogWriter {
    fn new(inner: DailyLogWriter) -> Self {
        Self {
            inner: Mutex::new(inner),
        }
    }
}

struct SharedLogWriterGuard<'a> {
    inner: MutexGuard<'a, DailyLogWriter>,
}

impl<'a> MakeWriter<'a> for SharedLogWriter {
    type Writer = SharedLogWriterGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SharedLogWriterGuard {
            inner: match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            },
        }
    }
}

impl Write for SharedLogWriterGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Daily, size-capped log sink. Rotation happens before writing whenever the
/// current part would exceed `max_file_bytes`; parts share one retention budget.
struct DailyLogWriter {
    directory: PathBuf,
    prefix: String,
    max_file_bytes: u64,
    max_files: usize,
    current: Option<OpenLog>,
}

struct OpenLog {
    date: String,
    part: u32,
    path: PathBuf,
    file: File,
    bytes: u64,
}

impl DailyLogWriter {
    fn new(
        directory: impl Into<PathBuf>,
        prefix: &str,
        max_file_bytes: u64,
        max_files: usize,
    ) -> io::Result<Self> {
        let directory = directory.into();
        fs::create_dir_all(&directory)?;
        let mut writer = Self {
            directory,
            prefix: prefix.to_owned(),
            max_file_bytes: max_file_bytes.max(1),
            max_files,
            current: None,
        };
        let date = current_utc_date();
        writer.open_for_date(&date)?;
        writer.prune_old_files();
        Ok(writer)
    }

    /// Finds the newest existing part for `date`, opens it for append when it
    /// still has room, or starts the next part; creates the daily file otherwise.
    fn open_for_date(&mut self, date: &str) -> io::Result<()> {
        let base = format!("{}.{date}", self.prefix);
        let mut newest_part: Option<u32> = None;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let part = if name == base {
                Some(0)
            } else {
                name.strip_prefix(&base)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .and_then(|rest| rest.parse::<u32>().ok())
            };
            if let Some(part) = part {
                newest_part = Some(newest_part.map_or(part, |current| current.max(part)));
            }
        }

        let part = match newest_part {
            Some(part) => {
                let path = self.path_for(date, part);
                let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
                if size >= self.max_file_bytes {
                    part + 1
                } else {
                    part
                }
            }
            None => 0,
        };
        self.open_part(date, part)
    }

    fn open_part(&mut self, date: &str, part: u32) -> io::Result<()> {
        let path = self.path_for(date, part);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let bytes = file.metadata()?.len();
        self.current = Some(OpenLog {
            date: date.to_owned(),
            part,
            path,
            file,
            bytes,
        });
        Ok(())
    }

    fn path_for(&self, date: &str, part: u32) -> PathBuf {
        let name = if part == 0 {
            format!("{}.{date}", self.prefix)
        } else {
            format!("{}.{date}.{part:03}", self.prefix)
        };
        self.directory.join(name)
    }

    fn rotate_part(&mut self) -> io::Result<()> {
        let Some(current) = self.current.as_ref() else {
            return Err(io::Error::other("log file is not open"));
        };
        let date = current.date.clone();
        let next_part = current.part + 1;
        self.open_part(&date, next_part)?;
        self.prune_old_files();
        Ok(())
    }

    /// Keeps the currently open file plus `max_files - 1` older matching files.
    /// Removal failures are reported to stderr and never break logging.
    fn prune_old_files(&self) {
        if self.max_files == 0 {
            return;
        }
        let file_prefix = format!("{}.", self.prefix);
        let current_path = self.current.as_ref().map(|current| current.path.as_path());
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!(
                    "wxp-logging: cannot read log directory {}: {error}",
                    self.directory.display()
                );
                return;
            }
        };

        let mut candidates: Vec<(String, PathBuf)> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
            })
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if !name.starts_with(&file_prefix) {
                    return None;
                }
                let path = entry.path();
                if Some(path.as_path()) == current_path {
                    return None;
                }
                Some((name, path))
            })
            .collect();
        candidates.sort_by(|left, right| left.0.cmp(&right.0));

        let keep_older = self.max_files.saturating_sub(1);
        if candidates.len() <= keep_older {
            return;
        }
        let excess = candidates.len() - keep_older;
        for (_, path) in candidates.into_iter().take(excess) {
            if let Err(error) = fs::remove_file(&path) {
                eprintln!(
                    "wxp-logging: failed to remove old log {}: {error}",
                    path.display()
                );
            }
        }
    }
}

impl Write for DailyLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let today = current_utc_date();
        let date_changed = match self.current.as_ref() {
            Some(current) => current.date != today,
            None => true,
        };
        if date_changed {
            self.open_for_date(&today)?;
            self.prune_old_files();
        }

        let mut remaining = buf;
        let mut total = 0;
        while !remaining.is_empty() {
            let full = match self.current.as_ref() {
                Some(current) => current.bytes >= self.max_file_bytes,
                None => return Err(io::Error::other("log file is not open")),
            };
            if full {
                self.rotate_part()?;
                continue;
            }

            let Some(current) = self.current.as_mut() else {
                return Err(io::Error::other("log file is not open"));
            };
            let space = self.max_file_bytes - current.bytes;
            let chunk_len = space.min(remaining.len() as u64) as usize;
            let written = current.file.write(&remaining[..chunk_len])?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write a log entry",
                ));
            }
            current.bytes += written as u64;
            remaining = &remaining[written..];
            total += written;
        }
        Ok(total)
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.current.as_mut() {
            Some(current) => current.file.flush(),
            None => Ok(()),
        }
    }
}

fn current_utc_date() -> String {
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    utc_date_string(unix_secs)
}

/// Formats a Unix timestamp as `YYYY-MM-DD` in UTC.
fn utc_date_string(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's civil-from-days algorithm: Unix day count to (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn keeps_only_the_most_recent_daily_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        for day in 1..=12 {
            fs::write(dir.path().join(format!("wxp.log.2026-11-{day:02}")), b"old")
                .expect("write old log");
        }
        fs::write(dir.path().join("unrelated.txt"), b"keep").expect("write unrelated");

        let _writer = DailyLogWriter::new(dir.path(), "wxp.log", MAX_LOG_FILE_BYTES, MAX_LOG_FILES)
            .expect("writer");

        let logs: Vec<String> = names(dir.path())
            .into_iter()
            .filter(|name| name.starts_with("wxp.log."))
            .collect();
        assert_eq!(logs.len(), MAX_LOG_FILES);
        assert!(logs.iter().all(|name| name != "wxp.log.2026-11-01"));
        assert!(dir.path().join("unrelated.txt").exists());
    }

    #[test]
    fn rotates_to_a_numbered_part_at_the_size_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut writer = DailyLogWriter::new(dir.path(), "wxp.log", 16, 7).expect("writer");
        let date = current_utc_date();

        writer.write_all(b"0123456789").expect("first write");
        writer.write_all(b"abcdefghij").expect("second write");
        writer.flush().expect("flush");

        let base = dir.path().join(format!("wxp.log.{date}"));
        let part = dir.path().join(format!("wxp.log.{date}.001"));
        assert_eq!(fs::read(&base).expect("base"), b"0123456789abcdef");
        assert_eq!(fs::read(&part).expect("part"), b"ghij");
    }

    #[test]
    fn prunes_old_parts_when_rotation_exceeds_file_budget() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut writer = DailyLogWriter::new(dir.path(), "wxp.log", 8, 3).expect("writer");

        for _ in 0..5 {
            writer.write_all(b"01234567").expect("write part");
        }
        writer.flush().expect("flush");

        let logs: Vec<String> = names(dir.path())
            .into_iter()
            .filter(|name| name.starts_with("wxp.log."))
            .collect();
        assert_eq!(logs.len(), 3);
        let date = current_utc_date();
        assert!(logs.contains(&format!("wxp.log.{date}.002")));
        assert!(logs.contains(&format!("wxp.log.{date}.003")));
        assert!(logs.contains(&format!("wxp.log.{date}.004")));
    }

    #[test]
    fn resumes_appending_after_reopen() {
        let dir = tempfile::tempdir().expect("tempdir");
        {
            let mut writer = DailyLogWriter::new(dir.path(), "wxp.log", 16, 7).expect("writer");
            writer.write_all(b"0123456789").expect("write");
        }
        let mut writer = DailyLogWriter::new(dir.path(), "wxp.log", 16, 7).expect("reopen");
        writer.write_all(b"abcdefghij").expect("write after reopen");
        writer.flush().expect("flush");

        let date = current_utc_date();
        let base = dir.path().join(format!("wxp.log.{date}"));
        let part = dir.path().join(format!("wxp.log.{date}.001"));
        assert_eq!(fs::read(&base).expect("base"), b"0123456789abcdef");
        assert_eq!(fs::read(&part).expect("part"), b"ghij");
    }

    #[test]
    fn formats_unix_dates_in_utc() {
        assert_eq!(utc_date_string(0), "1970-01-01");
        assert_eq!(utc_date_string(1_709_164_800), "2024-02-29");
        assert_eq!(utc_date_string(1_735_000_000), "2024-12-24");
    }

    #[test]
    fn extracts_string_and_non_string_panic_payloads() {
        let borrowed: &'static str = "borrowed panic";
        let payload: &(dyn Any + Send) = &borrowed;
        assert_eq!(panic_payload(payload), "borrowed panic");

        let owned = String::from("owned panic");
        let payload: &(dyn Any + Send) = &owned;
        assert_eq!(panic_payload(payload), "owned panic");

        let number = 42_u32;
        let payload: &(dyn Any + Send) = &number;
        assert_eq!(panic_payload(payload), "non-string panic payload");
    }
}
