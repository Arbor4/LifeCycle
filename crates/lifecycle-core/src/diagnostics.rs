use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::process::now_ms;

const CAP: usize = 200;
const MAX_PAYLOAD: usize = 6000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallRecord {
    pub id: u64,
    pub ts: u64,
    /// "ui" (HTTP console) or "mcp" (AI client)
    pub source: String,
    pub tool: String,
    pub duration_ms: u64,
    pub exit_code: i32,
    pub input: Value,
    pub output: Value,
}

/// Shared ring buffer of tool calls (request + response) used by both the HTTP
/// console and the MCP server (including out-of-process stdio MCP servers via
/// `~/.lifecycle/calls.jsonl`), so the UI always shows what AI sent and received.
pub struct CallLog {
    inner: Mutex<VecDeque<CallRecord>>,
    seq: AtomicU64,
    path: Option<PathBuf>,
}

impl Default for CallLog {
    fn default() -> Self {
        Self::new()
    }
}

fn bounded(v: Value) -> Value {
    let text = serde_json::to_string(&v).unwrap_or_default();
    if text.len() <= MAX_PAYLOAD {
        return v;
    }
    let mut cut = MAX_PAYLOAD;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    Value::String(format!(
        "{}… [truncated, {} bytes total]",
        &text[..cut],
        text.len()
    ))
}

fn read_jsonl_tail(path: &PathBuf) -> Vec<CallRecord> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<CallRecord> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<CallRecord>(l).ok())
        .collect();
    if out.len() > CAP {
        let start = out.len() - CAP;
        out.drain(0..start);
    }
    out
}

impl CallLog {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
            seq: AtomicU64::new(0),
            path: None,
        }
    }

    /// File-backed call log shared across GUI HTTP server and independent stdio MCP processes.
    pub fn with_path(path: PathBuf) -> Self {
        let existing = read_jsonl_tail(&path);
        let max_id = existing.iter().map(|r| r.id).max().unwrap_or(0);
        Self {
            inner: Mutex::new(VecDeque::from(existing)),
            seq: AtomicU64::new(max_id),
            path: Some(path),
        }
    }

    pub fn push(
        &self,
        source: &str,
        tool: &str,
        duration_ms: u64,
        exit_code: i32,
        input: Value,
        output: Value,
    ) {
        let ts = now_ms();
        // Mix timestamp + atomic counter so cross-process IDs stay unique and monotonic.
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let record = CallRecord {
            id: if self.path.is_some() {
                ts.saturating_mul(1000).saturating_add(seq % 1000)
            } else {
                seq
            },
            ts,
            source: source.to_string(),
            tool: tool.to_string(),
            duration_ms,
            exit_code,
            input: bounded(input),
            output: bounded(output),
        };
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(line) = serde_json::to_string(&record) {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let _ = writeln!(f, "{line}");
                }
            }
            // Compact periodically when file grows beyond CAP * 2 lines
            if let Ok(text) = std::fs::read_to_string(path) {
                let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                if lines.len() > CAP * 2 {
                    let tail = &lines[lines.len() - CAP..];
                    let tmp = path.with_extension("jsonl.tmp");
                    if std::fs::write(&tmp, format!("{}\n", tail.join("\n"))).is_ok() {
                        let _ = std::fs::rename(&tmp, path);
                    }
                }
            }
        }
        let mut guard = self.inner.lock().unwrap();
        if guard.len() >= CAP {
            guard.pop_front();
        }
        guard.push_back(record);
    }

    /// Oldest first; callers reverse for display.
    pub fn list(&self) -> Vec<CallRecord> {
        if let Some(path) = &self.path {
            return read_jsonl_tail(path);
        }
        self.inner.lock().unwrap().iter().cloned().collect()
    }

    /// Clear all recorded calls (both in-memory and shared JSONL file).
    pub fn clear(&self) {
        self.inner.lock().unwrap().clear();
        if let Some(path) = &self.path {
            let _ = std::fs::write(path, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_file_log_bridges_gui_and_stdio_mcp_processes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("calls.jsonl");
        let gui = CallLog::with_path(path.clone());
        let stdio_mcp = CallLog::with_path(path);

        gui.push("ui", "list_projects", 2, 0, json!({}), json!([]));
        stdio_mcp.push("mcp", "configure_service", 15, 0, json!({"profile": "app:dev"}), json!({"ok": true}));

        let seen_by_gui = gui.list();
        assert_eq!(seen_by_gui.len(), 2);
        assert_eq!(seen_by_gui[0].source, "ui");
        assert_eq!(seen_by_gui[1].source, "mcp");
        assert_eq!(seen_by_gui[1].tool, "configure_service");

        gui.clear();
        assert!(gui.list().is_empty());
        assert!(stdio_mcp.list().is_empty());
    }
}