//! Bounded in-memory log ring buffer for the dashboard.
//!
//! The store never grows past its fixed capacity: once full, the oldest
//! entry is evicted for each new one (counted in `dropped`). This keeps
//! daemon memory flat no matter how long it runs or how noisy clients are.
//! Logs are intentionally volatile (nothing on disk); long-term log
//! retention remains the job of journald/syslog capturing stderr.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value as JsonValue};

pub const DEFAULT_CAPACITY: usize = 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    /// Monotonic sequence number (starts at 1); use as polling cursor.
    pub seq: u64,
    pub ts_ms: u64,
    pub level: String, // info | warn | error
    pub source: String, // http | auth | collab | vault | index | mcp | daemon
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<JsonValue>,
}

pub struct LogStore {
    capacity: usize,
    entries: Mutex<VecDeque<LogEntry>>,
    next_seq: AtomicU64,
    dropped: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Clamp user-supplied capacity to a sane range.
pub fn clamp_capacity(requested: usize) -> usize {
    requested.clamp(50, 100_000)
}

impl LogStore {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: clamp_capacity(capacity),
            entries: Mutex::new(VecDeque::new()),
            next_seq: AtomicU64::new(1),
            dropped: AtomicU64::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn record(&self, level: &str, source: &str, message: impl Into<String>, detail: Option<JsonValue>) {
        let entry = LogEntry {
            seq: self.next_seq.fetch_add(1, Ordering::Relaxed),
            ts_ms: now_ms(),
            level: level.to_string(),
            source: source.to_string(),
            message: message.into(),
            detail,
        };
        if let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= self.capacity {
                guard.pop_front();
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            guard.push_back(entry);
        }
    }

    pub fn info(&self, source: &str, message: impl Into<String>) {
        self.record("info", source, message, None);
    }

    pub fn warn(&self, source: &str, message: impl Into<String>) {
        self.record("warn", source, message, None);
    }

    pub fn error(&self, source: &str, message: impl Into<String>) {
        self.record("error", source, message, None);
    }

    /// Newest-first snapshot. `level`/`source` are exact-match filters;
    /// `after_seq` returns only entries newer than the cursor. `limit`
    /// is clamped to the buffer capacity.
    pub fn query(&self, level: Option<&str>, source: Option<&str>, after_seq: Option<u64>, limit: usize) -> Vec<LogEntry> {
        let limit = limit.min(self.capacity).max(1);
        let Ok(guard) = self.entries.lock() else { return Vec::new() };
        let mut out: Vec<LogEntry> = Vec::with_capacity(limit);
        for entry in guard.iter().rev() {
            if let Some(min_seq) = after_seq {
                if entry.seq <= min_seq {
                    break;
                }
            }
            if let Some(l) = level {
                if !l.is_empty() && entry.level != l {
                    continue;
                }
            }
            if let Some(s) = source {
                if !s.is_empty() && entry.source != s {
                    continue;
                }
            }
            out.push(entry.clone());
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.entries.lock() {
            self.dropped.fetch_add(guard.len() as u64, Ordering::Relaxed);
            guard.clear();
        }
    }

    pub fn stats(&self) -> JsonValue {
        json!({
            "capacity": self.capacity,
            "stored": self.len(),
            "dropped": self.dropped(),
        })
    }
}

/// Turn notable collab/vault/index events into log entries. Called from
/// every event-sink closure so sync failures surface in the dashboard
/// even though the underlying engine only emits Tauri-style events.
pub fn record_event(store: &LogStore, event: &str, payload: &JsonValue) {
    let source = if event.starts_with("collab-") {
        "collab"
    } else if event.starts_with("vault-index") {
        "index"
    } else if event.starts_with("vault-") {
        "vault"
    } else if event.starts_with("db-") {
        "collab"
    } else {
        "daemon"
    };
    match event {
        "collab-sync-result" => {
            if let Some(errors) = payload.get("errors").and_then(|v| v.as_array()) {
                if !errors.is_empty() {
                    let joined = errors
                        .iter()
                        .filter_map(|e| e.as_str())
                        .collect::<Vec<_>>()
                        .join("; ");
                    store.error(source, format!("sync errors: {joined}"));
                }
            }
        }
        "collab-sync-status" => {
            let state = payload.get("state").and_then(|v| v.as_str()).unwrap_or("");
            if state == "error" {
                let message = payload.get("message").and_then(|v| v.as_str()).unwrap_or("sync failed");
                store.error(source, message.to_string());
            }
        }
        "vault-index-status" => {
            let state = payload.get("state").and_then(|v| v.as_str()).unwrap_or("");
            if state == "error" {
                store.error(source, "tag index rebuild failed");
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_capacity_evicts_oldest_and_counts_dropped() {
        let store = LogStore::new(50);
        for i in 0..80 {
            store.info("test", format!("msg-{i}"));
        }
        assert_eq!(store.len(), 50);
        assert_eq!(store.dropped(), 30);
        let entries = store.query(None, None, None, 1000);
        assert_eq!(entries.len(), 50);
        // Newest first: seq 80 down to 31.
        assert_eq!(entries.first().unwrap().seq, 80);
        assert_eq!(entries.last().unwrap().seq, 31);
    }

    #[test]
    fn filters_and_cursor_work() {
        let store = LogStore::new(100);
        store.info("http", "a");
        store.error("auth", "b");
        store.warn("http", "c");
        let errors = store.query(Some("error"), None, None, 10);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].source, "auth");
        let after_first = store.query(None, None, Some(1), 10);
        assert_eq!(after_first.len(), 2);
        store.clear();
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn capacity_is_clamped() {
        assert_eq!(clamp_capacity(0), 50);
        assert_eq!(clamp_capacity(10_000_000), 100_000);
    }
}
