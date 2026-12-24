//! RiddleNote core: vault storage, P2P sync/collab, syncable databases and
//! the tag index. Host-agnostic — no Tauri types cross this boundary.
//!
//! A host (the Tauri app or the headless daemon) supplies a
//! [`collab::host::CollabHost`] (data dir, local profile, event sink,
//! database pool) and a [`SyncHooks`] bundle; event notifications flow back
//! through the host instead of `AppHandle::emit`.

pub mod collab;
pub mod database;
pub mod plugin_db;
pub mod tag_index;
pub mod vault;

use std::future::Future;
use std::sync::{Arc, OnceLock};

use collab::host::CollabHost;
use collab::CollabEngine;

static RUNTIME_HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();

/// Register the host's Tokio runtime so fire-and-forget spawns also work
/// from threads without a runtime context (e.g. the filesystem watcher's
/// callback thread). Shells should call this once at startup; calling it
/// again is a no-op.
pub fn init_runtime(handle: tokio::runtime::Handle) {
    let _ = RUNTIME_HANDLE.set(handle);
}

/// `tokio::spawn` that falls back to the registered runtime handle when
/// called from a thread with no active runtime (watcher callbacks).
/// Replaces the old `tauri::async_runtime::spawn`, which used Tauri's
/// global runtime and therefore worked from any thread.
pub(crate) fn spawn<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    static FALLBACK_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(fut)
    } else if let Some(handle) = RUNTIME_HANDLE.get() {
        handle.spawn(fut)
    } else {
        // No runtime registered anywhere (should not happen once a shell
        // calls init_runtime): fall back to a leaked multi-thread runtime
        // rather than panicking the caller's thread.
        let rt = FALLBACK_RUNTIME.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("fallback tokio runtime")
        });
        rt.spawn(fut)
    }
}

/// Engine + host pair threaded through vault/database service functions that
/// need to notify the sync layer (create/delete/rename/db-ops fan-out).
#[derive(Clone)]
pub struct SyncHooks {
    pub engine: CollabEngine,
    pub host: Arc<dyn CollabHost>,
}

impl SyncHooks {
    pub fn new(engine: CollabEngine, host: Arc<dyn CollabHost>) -> Self {
        Self { engine, host }
    }
}
