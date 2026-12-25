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


impl DaemonState {
    /// Open (or reuse) a vault's `LiveVaultHost` in `sync_v2` and wire its OS watcher callback so
    /// local changes debounce-push v2 sync updates to configured share peers (zero periodic polling).
    pub async fn open_vault_v2(
        &self,
        vault_path: &str,
    ) -> Result<Arc<crate::sync_ipc::LiveVaultHost>, String> {
        let live = self
            .sync_v2
            .open_or_get(
                &self.paths.data_dir,
                std::path::Path::new(vault_path),
                self.db_pool.clone(),
            )
            .await?;

        let state_cb = self.clone();
        let vp_cb = vault_path.to_string();
        let rt_handle = tokio::runtime::Handle::try_current().ok();
        let pending_push = Arc::new(std::sync::atomic::AtomicBool::new(false));
        live.set_on_local_scan_changed(Arc::new(move || {
            state_cb.engine.wake_background_loop();
            if pending_push.swap(true, Ordering::AcqRel) {
                return;
            }
            let st = state_cb.clone();
            let vp = vp_cb.clone();
            let flag = pending_push.clone();
            let handle_opt = rt_handle
                .clone()
                .or_else(|| tokio::runtime::Handle::try_current().ok());
            if let Some(handle) = handle_opt {
                handle.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    flag.store(false, Ordering::Release);
                    let _ = st.sync_vault_v2(&vp, None).await;
                });
            } else {
                flag.store(false, Ordering::Release);
            }
        }));

        Ok(live)
    }

    /// Run a full `riddlenote/sync/2` sync round for `vault_path` (all shares, or a single
    /// `share_id_filter`), including transitive v2 membership gossip and bidirectional file + `.rdb`
    /// delta exchange.
    pub async fn sync_vault_v2(
        &self,
        vault_path: &str,
        share_id_filter: Option<&str>,
    ) -> Result<Value, String> {
        let live = self
            .sync_v2
            .open_or_get(
                &self.paths.data_dir,
                std::path::Path::new(vault_path),
                self.db_pool.clone(),
            )
            .await?;
        let _ = live.rescan();
        live.refresh_peer_access_from_collab();

        let collab = rn_core::collab::store::load_collab_file(vault_path).unwrap_or_default();
        let filter = share_id_filter.map(str::trim).filter(|s| !s.is_empty());

        let mut synced_shares: Vec<String> = Vec::new();
        let mut peer_results: Vec<Value> = Vec::new();
        let mut total_sent: usize = 0;
        let mut total_recv: usize = 0;
        let mut total_blobs: usize = 0;
        let mut total_db_ops: usize = 0;

        for share in &collab.shares {
            if let Some(f) = filter {
                if share.id != f {
                    continue;
                }
            }
            synced_shares.push(share.id.clone());

            // Best-effort transitive membership gossip (A/B/C offline-owner join propagation).
            let _ = self
                .engine
                .gossip_share_membership(&self.hooks.host, vault_path, &share.id)
                .await;
            live.refresh_peer_access_from_collab();

            let mut peers: Vec<String> = Vec::new();
            if !share.owner_node_id.is_empty() && share.owner_node_id != live.node_id {
                peers.push(share.owner_node_id.clone());
            }
            for p in &share.peers {
                if !p.node_id.is_empty() && p.node_id != live.node_id && !peers.contains(&p.node_id)
                {
                    peers.push(p.node_id.clone());
                }
            }

            for peer_id in peers {
                match live.sync_peer(&peer_id, &share.id).await {
                    Ok(stats) => {
                        total_sent += stats.sent_messages;
                        total_recv += stats.received_messages;
                        total_blobs += stats.fetched_blobs;
                        total_db_ops += stats.db_ops_applied;
                        peer_results.push(serde_json::json!({
                            "shareId": share.id,
                            "peerId": stats.peer_id,
                            "ok": true,
                            "sentMessages": stats.sent_messages,
                            "receivedMessages": stats.received_messages,
                            "fetchedBlobs": stats.fetched_blobs,
                            "dbOpsApplied": stats.db_ops_applied,
                        }));
                    }
                    Err(e) => {
                        peer_results.push(serde_json::json!({
                            "shareId": share.id,
                            "peerId": peer_id,
                            "ok": false,
                            "error": e,
                        }));
                    }
                }
            }
        }

        Ok(serde_json::json!({
            "protocol": "riddlenote/sync/2",
            "vaultPath": vault_path,
            "nodeId": live.node_id,
            "syncedShares": synced_shares,
            "sentMessages": total_sent,
            "receivedMessages": total_recv,
            "fetchedBlobs": total_blobs,
            "dbOpsApplied": total_db_ops,
            "peerResults": peer_results,
        }))
    }
}
