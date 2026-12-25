use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokio::sync::broadcast;

use rn_core::collab::CollabEngine;
use rn_core::database::DatabasePool;
use rn_core::plugin_db::PluginDbPool;
use rn_core::tag_index::IndexEventSink;
use rn_core::vault::config::AppPaths;
use rn_core::vault::{VaultEventSink, VaultWatcher};
use rn_core::SyncHooks;

use crate::auth::AuthStore;
use crate::logstore::LogStore;
use crate::sync_ipc::SyncV2Registry;

pub type EventBus = broadcast::Sender<(String, Value)>;

#[derive(Clone)]
pub struct DaemonState {
    pub paths: AppPaths,
    pub hooks: SyncHooks,
    pub db_pool: DatabasePool,
    pub plugin_pool: Arc<PluginDbPool>,
    pub engine: CollabEngine,
    pub sync_v2: SyncV2Registry,
    pub watcher: Arc<VaultWatcher>,
    pub sink: Arc<dyn VaultEventSink>,
    pub index_sink: Option<IndexEventSink>,
    pub auth: Arc<AuthStore>,
    pub events: EventBus,
    pub limiter: Arc<RateLimiter>,
    pub logs: Arc<LogStore>,
    pub metrics: Arc<Metrics>,
    pub started_at_ms: u64,
    pub bind: String,
}

/// Monotonic request counters for the dashboard (reset on restart).
#[derive(Default)]
pub struct Metrics {
    pub total: AtomicU64,
    pub status_4xx: AtomicU64,
    pub status_5xx: AtomicU64,
}

impl Metrics {
    pub fn record_status(&self, status: u16) {
        self.total.fetch_add(1, Ordering::Relaxed);
        if (400..500).contains(&status) {
            self.status_4xx.fetch_add(1, Ordering::Relaxed);
        } else if status >= 500 {
            self.status_5xx.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Per-IP token buckets. `check` consumes one token for `key`; `login_failed`
/// / `login_locked` implement the stricter login throttle with lockout.
#[derive(Default)]
pub struct RateLimiter {
    buckets: Mutex<HashMap<(IpAddr, &'static str), (f64, Instant)>>,
    login_state: Mutex<HashMap<IpAddr, (u32, Option<Instant>)>>,
}

impl RateLimiter {
    /// capacity/refill-per-second bucket. Returns false when exhausted.
    pub fn check(&self, ip: IpAddr, key: &'static str, capacity: f64, refill_per_sec: f64) -> bool {
        let now = Instant::now();
        let mut guard = match self.buckets.lock() {
            Ok(g) => g,
            Err(_) => return true,
        };
        let entry = guard.entry((ip, key)).or_insert((capacity, now));
        let elapsed = now.duration_since(entry.1).as_secs_f64();
        entry.0 = (entry.0 + elapsed * refill_per_sec).min(capacity);
        entry.1 = now;
        if entry.0 >= 1.0 {
            entry.0 -= 1.0;
            true
        } else {
            false
        }
    }

    pub fn login_locked(&self, ip: IpAddr) -> bool {
        let Ok(guard) = self.login_state.lock() else { return false };
        match guard.get(&ip) {
            Some((_, Some(until))) => Instant::now() < *until,
            _ => false,
        }
    }

    pub fn login_failed(&self, ip: IpAddr) {
        let Ok(mut guard) = self.login_state.lock() else { return };
        let entry = guard.entry(ip).or_insert((0, None));
        entry.0 += 1;
        if entry.0 >= 5 {
            entry.1 = Some(Instant::now() + Duration::from_secs(15 * 60));
            entry.0 = 0;
        }
    }

    pub fn login_succeeded(&self, ip: IpAddr) {
        if let Ok(mut guard) = self.login_state.lock() {
            guard.remove(&ip);
        }
    }
}
