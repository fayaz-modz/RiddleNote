use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::database::DatabasePool;
use crate::vault::config::{load_config, AppPaths};

/// Seam between `CollabEngine` and the host environment (Tauri app or the
/// headless daemon). Keeps `collab` core logic runnable and testable without
/// any UI/runtime handle.
pub trait CollabHost: Send + Sync {
    fn app_data_dir(&self) -> Result<PathBuf, String>;
    fn local_sync_profile(&self) -> (String, String);
    fn emit_event(&self, event: &str, payload: Value);
    fn is_recently_written_locally(&self, path: &Path, within: Duration) -> bool;
    fn mark_recent_local_write(&self, path: &Path);
    /// Shared database pool for `dbops:` application; `None` skips DB sync.
    fn database_pool(&self) -> Option<DatabasePool> {
        None
    }
}

/// Production host backed by a plain data dir: profile is read from the
/// shared `riddlenote-config.json`, events go to the supplied sink closure
/// (Tauri `emit` or a daemon broadcast channel), recent-write tracking
/// delegates to the vault module's process-global table.
pub struct LocalCollabHost {
    data_dir: PathBuf,
    fallback_profile: (String, String),
    on_event: Arc<dyn Fn(&str, Value) + Send + Sync>,
    db_pool: Option<DatabasePool>,
}

impl LocalCollabHost {
    pub fn new(
        data_dir: PathBuf,
        on_event: Arc<dyn Fn(&str, Value) + Send + Sync>,
        db_pool: Option<DatabasePool>,
    ) -> Self {
        Self {
            data_dir,
            fallback_profile: ("My Device".to_string(), "orbit-01".to_string()),
            on_event,
            db_pool,
        }
    }

    /// Override the profile used when no config file is readable yet.
    pub fn with_fallback_profile(mut self, name: String, avatar_id: String) -> Self {
        self.fallback_profile = (name, avatar_id);
        self
    }
}

impl CollabHost for LocalCollabHost {
    fn app_data_dir(&self) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        Ok(self.data_dir.clone())
    }

    fn local_sync_profile(&self) -> (String, String) {
        if let Ok(cfg) = load_config(&AppPaths::new(self.data_dir.clone())) {
            return (cfg.sync.device_name, cfg.sync.avatar_id);
        }
        self.fallback_profile.clone()
    }

    fn emit_event(&self, event: &str, payload: Value) {
        (self.on_event)(event, payload);
    }

    fn is_recently_written_locally(&self, path: &Path, within: Duration) -> bool {
        crate::vault::is_recently_written_locally(path, within)
    }

    fn mark_recent_local_write(&self, path: &Path) {
        crate::vault::mark_recent_local_write(path);
    }

    fn database_pool(&self) -> Option<DatabasePool> {
        self.db_pool.clone()
    }
}

/// In-memory host for tests: records events and recent writes.
pub struct MemoryCollabHost {
    pub data_dir: PathBuf,
    pub device_name: String,
    pub avatar_id: String,
    pub events: Mutex<Vec<(String, Value)>>,
    pub recent_writes: Mutex<HashMap<PathBuf, std::time::Instant>>,
    db_pool: Option<DatabasePool>,
}

impl MemoryCollabHost {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            device_name: "Test Device".to_string(),
            avatar_id: "orbit-01".to_string(),
            events: Mutex::new(Vec::new()),
            recent_writes: Mutex::new(HashMap::new()),
            db_pool: None,
        }
    }

    pub fn with_pool(mut self, pool: DatabasePool) -> Self {
        self.db_pool = Some(pool);
        self
    }
}

impl CollabHost for MemoryCollabHost {
    fn app_data_dir(&self) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        Ok(self.data_dir.clone())
    }

    fn local_sync_profile(&self) -> (String, String) {
        (self.device_name.clone(), self.avatar_id.clone())
    }

    fn emit_event(&self, event: &str, payload: Value) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push((event.to_string(), payload));
        }
    }

    fn is_recently_written_locally(&self, path: &Path, within: Duration) -> bool {
        // Mirror LocalCollabHost/vault semantics: entries expire after `within`.
        self.recent_writes
            .lock()
            .map(|g| g.get(path).map(|t| t.elapsed() <= within).unwrap_or(false))
            .unwrap_or(false)
    }

    fn mark_recent_local_write(&self, path: &Path) {
        if let Ok(mut g) = self.recent_writes.lock() {
            g.insert(path.to_path_buf(), std::time::Instant::now());
        }
    }

    fn database_pool(&self) -> Option<DatabasePool> {
        self.db_pool.clone()
    }
}
