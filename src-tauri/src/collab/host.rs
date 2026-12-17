use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// Seam between `CollabEngine` and the host environment (Tauri + Vault).
/// Keeps `collab` core logic testable without a live `AppHandle`.
pub(crate) trait CollabHost: Send + Sync {
    fn app_data_dir(&self) -> Result<PathBuf, String>;
    fn local_sync_profile(&self) -> (String, String);
    fn emit_event(&self, event: &str, payload: serde_json::Value);
    fn is_recently_written_locally(&self, path: &Path, within: Duration) -> bool;
    fn mark_recent_local_write(&self, path: &Path);
    fn tauri_app(&self) -> Option<&AppHandle> {
        None
    }
}

#[derive(Clone)]
pub(crate) struct TauriCollabHost(pub AppHandle);

impl CollabHost for TauriCollabHost {
    fn app_data_dir(&self) -> Result<PathBuf, String> {
        self.0.path().app_data_dir().map_err(|e| e.to_string())
    }

    fn local_sync_profile(&self) -> (String, String) {
        if let Ok(cfg) = crate::vault::load_config(&self.0) {
            return (cfg.sync.device_name, cfg.sync.avatar_id);
        }
        ("My Device".to_string(), "orbit-01".to_string())
    }

    fn emit_event(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
    }

    fn is_recently_written_locally(&self, path: &Path, within: Duration) -> bool {
        crate::vault::is_recently_written_locally(path, within)
    }

    fn mark_recent_local_write(&self, path: &Path) {
        crate::vault::mark_recent_local_write(path);
    }

    fn tauri_app(&self) -> Option<&AppHandle> {
        Some(&self.0)
    }
}

#[cfg(test)]
pub(crate) mod test_host {
    use super::CollabHost;
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::Duration;

    pub struct MemoryCollabHost {
        pub data_dir: PathBuf,
        pub device_name: String,
        pub avatar_id: String,
        pub events: Mutex<Vec<(String, serde_json::Value)>>,
        pub recent_writes: Mutex<HashSet<PathBuf>>,
    }

    impl MemoryCollabHost {
        pub fn new(data_dir: PathBuf) -> Self {
            Self {
                data_dir,
                device_name: "Test Device".to_string(),
                avatar_id: "orbit-01".to_string(),
                events: Mutex::new(Vec::new()),
                recent_writes: Mutex::new(HashSet::new()),
            }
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

        fn emit_event(&self, event: &str, payload: serde_json::Value) {
            if let Ok(mut guard) = self.events.lock() {
                guard.push((event.to_string(), payload));
            }
        }

        fn is_recently_written_locally(&self, path: &Path, _within: Duration) -> bool {
            self.recent_writes
                .lock()
                .map(|g| g.contains(path))
                .unwrap_or(false)
        }

        fn mark_recent_local_write(&self, path: &Path) {
            if let Ok(mut g) = self.recent_writes.lock() {
                g.insert(path.to_path_buf());
            }
        }
    }
}
