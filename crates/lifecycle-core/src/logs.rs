use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::error::Result;

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogLine {
    /// Byte offset just past this line in the log file; used as incremental cursor.
    pub cursor: u64,
    pub text: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LogPage {
    pub lines: Vec<LogLine>,
    pub next_cursor: u64,
}

#[derive(Debug)]
pub struct RingBuffer {
    cap: usize,
    lines: VecDeque<String>,
}

impl RingBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            lines: VecDeque::new(),
        }
    }

    pub fn push(&mut self, line: impl Into<String>) {
        if self.lines.len() == self.cap {
            self.lines.pop_front();
        }
        self.lines.push_back(line.into());
    }

    pub fn tail(&self, n: usize) -> Vec<String> {
        self.lines
            .iter()
            .skip(self.lines.len().saturating_sub(n))
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Logs live in files written directly by child processes; the hub only reads.
#[derive(Debug, Clone)]
pub struct LogHub {
    dir: PathBuf,
}

impl LogHub {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn path(&self, profile: &str, source: &str) -> PathBuf {
        let safe = crate::config::sanitize_profile_filename(profile);
        self.dir.join(format!("{safe}-{source}.log"))
    }

    /// Last `lines` lines of the file, optionally regex-filtered.
    pub fn tail(
        &self,
        profile: &str,
        source: &str,
        lines: usize,
        filter: Option<&Regex>,
    ) -> Result<LogPage> {
        let path = self.path(profile, source);
        let mut file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LogPage {
                    lines: Vec::new(),
                    next_cursor: 0,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        // Unfiltered tail only needs the end of the file; avoid reading megabytes.
        let (base, content) = match filter {
            None => {
                let window = (lines as u64).saturating_mul(256).min(len);
                let start = len - window;
                file.seek(SeekFrom::Start(start))?;
                let mut buf = String::new();
                file.read_to_string(&mut buf)?;
                let mut base = start;
                if start > 0 {
                    if let Some(i) = buf.find('\n') {
                        base += i as u64 + 1;
                        buf = buf[i + 1..].to_string();
                    }
                }
                (base, buf)
            }
            Some(_) => {
                let mut buf = String::new();
                file.read_to_string(&mut buf)?;
                (0, buf)
            }
        };
        let mut all = split_lines(&content, base);
        if let Some(re) = filter {
            all.retain(|l| re.is_match(&l.text));
        }
        let next_cursor = all.last().map(|l| l.cursor).unwrap_or(0);
        let start = all.len().saturating_sub(lines);
        Ok(LogPage {
            lines: all.split_off(start),
            next_cursor,
        })
    }

    /// Truncate the on-disk log file, returning its previous size. Child writers
    /// hold append-mode handles so later output lands at the new end; readers
    /// detect the truncation via `epoch` / `read_since` and restart from zero.
    pub fn clear(&self, profile: &str, source: &str) -> Result<u64> {
        let path = self.path(profile, source);
        let file = match std::fs::OpenOptions::new().write(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        file.set_len(0)?;
        bump_log_epoch(&path);
        Ok(len)
    }

    /// Monotonic reset epoch for a log file; bumped on every `reset_log_file` or `clear`.
    pub fn epoch(&self, profile: &str, source: &str) -> u64 {
        read_log_epoch(&self.path(profile, source))
    }

    /// Lines appended after `cursor`. A trailing partial line is left for the next read.
    pub fn read_since(
        &self,
        profile: &str,
        source: &str,
        cursor: u64,
        filter: Option<&Regex>,
    ) -> Result<LogPage> {
        let path = self.path(profile, source);
        let mut file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LogPage {
                    lines: Vec::new(),
                    next_cursor: cursor,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        if cursor >= len {
            return Ok(LogPage {
                lines: Vec::new(),
                // File truncated/rotated: restart from the beginning.
                next_cursor: if cursor > len { 0 } else { cursor },
            });
        }
        file.seek(SeekFrom::Start(cursor))?;
        let mut buf = String::new();
        file.read_to_string(&mut buf)?;
        let complete_end = buf.rfind('\n').map(|i| i + 1).unwrap_or(0);
        let mut lines = split_lines(&buf[..complete_end], cursor);
        if let Some(re) = filter {
            lines.retain(|l| re.is_match(&l.text));
        }
        Ok(LogPage {
            lines,
            next_cursor: cursor + complete_end as u64,
        })
    }
}

/// Compile an optional user filter regex (shared by HTTP log endpoints).
pub fn compile_filter(filter: Option<&str>) -> Result<Option<Regex>> {
    Ok(filter.map(Regex::new).transpose()?)
}

fn split_lines(content: &str, base: u64) -> Vec<LogLine> {
    let mut lines = Vec::new();
    let mut offset = base;
    for line in content.split_inclusive('\n') {
        offset += line.len() as u64;
        lines.push(LogLine {
            cursor: offset,
            text: line.trim_end_matches(['\n', '\r']).to_string(),
        });
    }
    lines
}

fn epoch_file_path(log_path: &Path) -> PathBuf {
    let name = log_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "log".into());
    match log_path.parent() {
        Some(dir) => dir.join(format!(".{name}.epoch")),
        None => PathBuf::from(format!(".{name}.epoch")),
    }
}

pub fn read_log_epoch(log_path: &Path) -> u64 {
    std::fs::read_to_string(epoch_file_path(log_path))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

pub fn bump_log_epoch(log_path: &Path) -> u64 {
    let prev = read_log_epoch(log_path);
    let now_nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let next = now_nanos.max(prev.saturating_add(1));
    let ep = epoch_file_path(log_path);
    if let Some(parent) = ep.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&ep, next.to_string());
    next
}

pub fn ensure_log_file(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?)
}

/// Clear previous run/build output before starting a new execution (IDEA-style console),
/// bump the log epoch so live SSE readers immediately clear their screen, and return an
/// append-mode handle for the new process/build.
pub fn reset_log_file(path: &Path) -> Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Unlink first on Unix so any lingering shutdown output from a previous process
    // writes to the unlinked inode rather than polluting the new run's log.
    #[cfg(unix)]
    let _ = std::fs::remove_file(path);

    let _ = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    bump_log_epoch(path);
    ensure_log_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_evicts_oldest() {
        let mut ring = RingBuffer::new(3);
        for i in 0..5 {
            ring.push(format!("line{i}"));
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.tail(10), vec!["line2", "line3", "line4"]);
        assert_eq!(ring.tail(2), vec!["line3", "line4"]);
    }

    fn hub_with(content: &str) -> (tempfile::TempDir, LogHub) {
        let dir = tempfile::tempdir().unwrap();
        let hub = LogHub::new(dir.path());
        std::fs::write(hub.path("default", "run"), content).unwrap();
        (dir, hub)
    }

    #[test]
    fn tail_returns_last_lines_with_cursors() {
        let (_dir, hub) = hub_with("a\nbb\nccc\n");
        let page = hub.tail("default", "run", 2, None).unwrap();
        assert_eq!(page.lines.len(), 2);
        assert_eq!(page.lines[0].text, "bb");
        assert_eq!(page.lines[1].text, "ccc");
        assert_eq!(page.next_cursor, 9);
    }

    #[test]
    fn tail_filter_applies_before_limit() {
        let (_dir, hub) = hub_with("ok\nERROR one\nok\nERROR two\n");
        let re = Regex::new("ERROR").unwrap();
        let page = hub.tail("default", "run", 1, Some(&re)).unwrap();
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.lines[0].text, "ERROR two");
    }

    #[test]
    fn read_since_is_incremental() {
        let (dir, hub) = hub_with("a\nb\n");
        let page = hub.read_since("default", "run", 0, None).unwrap();
        assert_eq!(page.lines.len(), 2);
        let cursor = page.next_cursor;
        let empty = hub.read_since("default", "run", cursor, None).unwrap();
        assert!(empty.lines.is_empty());
        std::fs::write(dir.path().join("default-run.log"), "a\nb\nc\n").unwrap();
        let page = hub.read_since("default", "run", cursor, None).unwrap();
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.lines[0].text, "c");
    }

    #[test]
    fn read_since_skips_partial_trailing_line() {
        let (_dir, hub) = hub_with("a\npartial");
        let page = hub.read_since("default", "run", 0, None).unwrap();
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.next_cursor, 2);
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let hub = LogHub::new(dir.path());
        assert!(hub.tail("default", "run", 10, None).unwrap().lines.is_empty());
        assert!(hub.read_since("default", "run", 0, None).unwrap().lines.is_empty());
    }

    #[test]
    fn clear_truncates_and_readers_restart() {
        use std::io::Write;
        let (dir, hub) = hub_with("a\nb\nc\n");
        let old = hub.read_since("default", "run", 0, None).unwrap().next_cursor;
        assert_eq!(hub.clear("default", "run").unwrap(), 6);
        assert_eq!(std::fs::metadata(dir.path().join("default-run.log")).unwrap().len(), 0);
        assert!(hub.tail("default", "run", 10, None).unwrap().lines.is_empty());
        let reset = hub.read_since("default", "run", old, None).unwrap();
        assert!(reset.lines.is_empty());
        assert_eq!(reset.next_cursor, 0);
        // append-mode writer (as spawned children hold) continues at new end
        let mut f = ensure_log_file(&hub.path("default", "run")).unwrap();
        f.write_all(b"new\n").unwrap();
        let page = hub.read_since("default", "run", 0, None).unwrap();
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.lines[0].text, "new");
        assert_eq!(hub.clear("default", "missing").unwrap(), 0);
    }

    #[test]
    fn colon_profile_matches_project_paths_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let hub = LogHub::new(dir.path());
        let paths = crate::config::ProjectPaths {
            root: dir.path().to_path_buf(),
            data_dir: dir.path().to_path_buf(),
            log_dir: dir.path().to_path_buf(),
            state_file: dir.path().join("state.json"),
        };
        assert_eq!(hub.path("app:dev", "build"), paths.log_file("app:dev", "build"));
        assert_eq!(hub.path("app:dev", "run"), paths.log_file("app:dev", "run"));
    }

    #[test]
    fn reset_log_file_clears_previous_output_and_bumps_epoch() {
        use std::io::Write;
        let (_dir, hub) = hub_with("old-1\nold-2\n");
        let path = hub.path("default", "run");
        let ep0 = hub.epoch("default", "run");

        let mut f = reset_log_file(&path).unwrap();
        let ep1 = hub.epoch("default", "run");
        assert!(ep1 > ep0);
        writeln!(f, "fresh-run").unwrap();

        let page = hub.tail("default", "run", 10, None).unwrap();
        assert_eq!(page.lines.len(), 1);
        assert_eq!(page.lines[0].text, "fresh-run");

        let _ = reset_log_file(&path).unwrap();
        let ep2 = hub.epoch("default", "run");
        assert!(ep2 > ep1);
        assert!(hub.tail("default", "run", 10, None).unwrap().lines.is_empty());
    }
}