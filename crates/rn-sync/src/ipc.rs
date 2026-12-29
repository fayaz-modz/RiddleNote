use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use yrs::updates::decoder::Decode;
use yrs::{Doc, ReadTxn, StateVector, Transact, Update};

use crate::actor::{ClientWriteCmd, VaultEngine};
use crate::traits::{Clock, Fs};
use crate::types::{SyncState, VersionRecord};
use crate::versions::VersionStore;
use crate::SyncError;

pub const IPC_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        client_name: String,
        protocol_version: u32,
    },
    ReadFile {
        rel_path: String,
    },
    WriteFile {
        request_id: String,
        rel_path: String,
        base_generation: u64,
        bytes_b64: String,
    },
    /// Explicit CRDT session resync handshake after IPC reconnect / daemon auto-upgrade.
    ResyncSession {
        file_id: String,
        client_state_vector_b64: String,
    },
    FileSyncState {
        file_id: String,
        peer_id: String,
    },
    ApproveDelete {
        file_id: String,
    },
    RejectDelete {
        file_id: String,
    },
    ApproveDeleteFolder {
        folder_prefix: String,
    },
    RejectDeleteFolder {
        folder_prefix: String,
    },
    ApproveMassDelete,
    RejectMassDelete,
    ListVersions {
        #[serde(default)]
        limit: Option<usize>,
    },
    RestoreVersion {
        version_id: String,
        #[serde(default)]
        target_rel_path: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    HelloAck {
        protocol_version: u32,
        upgrade_required: bool,
    },
    FileContent {
        file_id: String,
        rel_path: String,
        generation: u64,
        hash: String,
        bytes_b64: String,
    },
    WriteAck {
        file_id: String,
        generation: u64,
        hash: String,
        deduplicated: bool,
    },
    ResyncAck {
        file_id: String,
        generation: u64,
        missing_update_b64: String,
    },
    SyncStateAck {
        file_id: String,
        peer_id: String,
        state: SyncState,
    },
    VersionsList {
        versions: Vec<VersionRecord>,
    },
    Ok,
    Error {
        code: String,
        message: String,
    },
}

/// Thread-safe IPC dispatcher serializing Tauri, CLI, and MCP clients through
/// the single-owner `VaultEngine`.
pub struct IpcDispatcher<F: Fs, C: Clock> {
    engine: Arc<Mutex<VaultEngine<F, C>>>,
}

impl<F: Fs, C: Clock> Clone for IpcDispatcher<F, C> {
    fn clone(&self) -> Self {
        Self {
            engine: Arc::clone(&self.engine),
        }
    }
}

impl<F: Fs, C: Clock> IpcDispatcher<F, C> {
    pub fn new(engine: Arc<Mutex<VaultEngine<F, C>>>) -> Self {
        Self { engine }
    }

    pub fn handle(&self, req: IpcRequest) -> IpcResponse {
        match req {
            IpcRequest::Hello {
                protocol_version, ..
            } => IpcResponse::HelloAck {
                protocol_version: IPC_PROTOCOL_VERSION,
                upgrade_required: protocol_version != IPC_PROTOCOL_VERSION,
            },
            IpcRequest::ReadFile { rel_path } => {
                let eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                let entry = match eng.db.get_live_entry_by_path(&rel_path) {
                    Ok(Some(e)) => e,
                    Ok(None) => {
                        return IpcResponse::Error {
                            code: "not_found".to_string(),
                            message: format!("file not found: {rel_path}"),
                        }
                    }
                    Err(e) => return Self::err_resp(e),
                };
                let bytes = match eng.fs.read(&entry.rel_path) {
                    Ok(b) => b,
                    Err(e) => return Self::err_resp(e),
                };
                IpcResponse::FileContent {
                    file_id: entry.file_id,
                    rel_path: entry.rel_path,
                    generation: entry.generation,
                    hash: entry.hash,
                    bytes_b64: BASE64.encode(bytes),
                }
            }
            IpcRequest::WriteFile {
                request_id,
                rel_path,
                base_generation,
                bytes_b64,
            } => {
                let bytes = match BASE64.decode(&bytes_b64) {
                    Ok(b) => b,
                    Err(e) => {
                        return IpcResponse::Error {
                            code: "bad_request".to_string(),
                            message: format!("invalid base64: {e}"),
                        }
                    }
                };
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.client_write(ClientWriteCmd {
                    request_id,
                    rel_path,
                    base_generation,
                    bytes,
                }) {
                    Ok(ack) => IpcResponse::WriteAck {
                        file_id: ack.file_id,
                        generation: ack.generation,
                        hash: ack.hash,
                        deduplicated: ack.deduplicated,
                    },
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::ResyncSession {
                file_id,
                client_state_vector_b64,
            } => {
                let eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                let entry = match eng.db.get_entry(&file_id) {
                    Ok(Some(e)) => e,
                    Ok(None) => {
                        return IpcResponse::Error {
                            code: "not_found".to_string(),
                            message: format!("unknown file_id: {file_id}"),
                        }
                    }
                    Err(e) => return Self::err_resp(e),
                };
                let sv_bytes = match BASE64.decode(&client_state_vector_b64) {
                    Ok(b) => b,
                    Err(e) => {
                        return IpcResponse::Error {
                            code: "bad_request".to_string(),
                            message: format!("invalid state vector base64: {e}"),
                        }
                    }
                };
                let client_sv = if sv_bytes.is_empty() {
                    StateVector::default()
                } else {
                    match StateVector::decode_v1(&sv_bytes) {
                        Ok(sv) => sv,
                        Err(e) => {
                            return IpcResponse::Error {
                                code: "bad_request".to_string(),
                                message: format!("invalid Yrs state vector: {e}"),
                            }
                        }
                    }
                };
                let missing = match eng.db.get_crdt_doc(&file_id) {
                    Ok(Some(rec)) => {
                        let doc = Doc::with_client_id(1);
                        if !rec.live_state.is_empty() {
                            if let Ok(u) = Update::decode_v1(&rec.live_state) {
                                let mut txn = doc.transact_mut();
                                let _ = txn.apply_update(u);
                            }
                        }
                        let txn = doc.transact();
                        txn.encode_state_as_update_v1(&client_sv)
                    }
                    Ok(None) => Vec::new(),
                    Err(e) => return Self::err_resp(e),
                };
                IpcResponse::ResyncAck {
                    file_id,
                    generation: entry.generation,
                    missing_update_b64: BASE64.encode(missing),
                }
            }
            IpcRequest::FileSyncState { file_id, peer_id } => {
                let eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.db.derive_sync_state(&file_id, &peer_id) {
                    Ok(state) => IpcResponse::SyncStateAck {
                        file_id,
                        peer_id,
                        state,
                    },
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::ApproveDelete { file_id } => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.approve_delete(&file_id) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::RejectDelete { file_id } => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.reject_delete(&file_id) {
                    Ok(_) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::ApproveDeleteFolder { folder_prefix } => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.approve_delete_folder(&folder_prefix) {
                    Ok(_) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::RejectDeleteFolder { folder_prefix } => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.reject_delete_folder(&folder_prefix) {
                    Ok(_) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::ApproveMassDelete => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.approve_mass_delete() {
                    Ok(_) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::RejectMassDelete => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                match eng.reject_mass_delete() {
                    Ok(_) => IpcResponse::Ok,
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::ListVersions { limit } => {
                let eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                let max_items = limit.unwrap_or(25);
                match eng.db.list_recent_versions(max_items.saturating_mul(4)) {
                    Ok(raw_versions) => {
                        let mut seen = std::collections::HashSet::<(String, String)>::new();
                        let mut versions = Vec::new();
                        for v in raw_versions {
                            // Hide backups whose content is already identical to the live file on disk.
                            let matches_live = eng
                                .db
                                .get_live_entry_by_path(&v.orig_path)
                                .ok()
                                .flatten()
                                .map(|e| e.hash == v.hash)
                                .unwrap_or(false);
                            if matches_live {
                                continue;
                            }
                            if seen.insert((v.orig_path.clone(), v.hash.clone())) {
                                versions.push(v);
                                if versions.len() >= max_items {
                                    break;
                                }
                            }
                        }
                        IpcResponse::VersionsList { versions }
                    }
                    Err(e) => Self::err_resp(e),
                }
            }
            IpcRequest::RestoreVersion {
                version_id,
                target_rel_path,
            } => {
                let mut eng = self.engine.lock().unwrap_or_else(|e| e.into_inner());
                let rec = match eng.db.get_version(&version_id) {
                    Ok(Some(r)) => r,
                    Ok(None) => {
                        return IpcResponse::Error {
                            code: "not_found".to_string(),
                            message: format!("version not found: {version_id}"),
                        };
                    }
                    Err(e) => return Self::err_resp(e),
                };
                let bytes = match VersionStore::read_version_bytes(&eng.fs, &version_id) {
                    Ok(b) => b,
                    Err(e) => return Self::err_resp(e),
                };
                let rel_path = target_rel_path.unwrap_or(rec.orig_path);
                let base_generation = eng
                    .db
                    .get_live_entry_by_path(&rel_path)
                    .ok()
                    .flatten()
                    .map(|e| e.generation)
                    .unwrap_or(0);
                let req_id = format!("restore-{version_id}-{}", eng.clock.now_ms());
                match eng.client_write(ClientWriteCmd {
                    request_id: req_id,
                    rel_path,
                    base_generation,
                    bytes,
                }) {
                    Ok(ack) => IpcResponse::WriteAck {
                        file_id: ack.file_id,
                        generation: ack.generation,
                        hash: ack.hash,
                        deduplicated: ack.deduplicated,
                    },
                    Err(e) => Self::err_resp(e),
                }
            }
        }
    }

    pub fn handle_json_line(&self, line: &str) -> String {
        let resp = match serde_json::from_str::<IpcRequest>(line) {
            Ok(req) => self.handle(req),
            Err(e) => IpcResponse::Error {
                code: "bad_json".to_string(),
                message: e.to_string(),
            },
        };
        serde_json::to_string(&resp).unwrap_or_else(|_| {
            r#"{"status":"error","code":"internal","message":"serialize failed"}"#.to_string()
        })
    }

    fn err_resp(e: SyncError) -> IpcResponse {
        let code = match &e {
            SyncError::StaleBaseVersion { .. } => "stale_base_version",
            SyncError::InvalidPath(_) => "invalid_path",
            SyncError::NotReady(_) => "not_ready",
            _ => "engine_error",
        };
        IpcResponse::Error {
            code: code.to_string(),
            message: e.to_string(),
        }
    }
}

#[cfg(unix)]
pub mod unix {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    use super::{IpcDispatcher, IpcRequest, IpcResponse};
    use crate::traits::{Clock, Fs};
    use crate::SyncResult;

    /// Serve one NDJSON request-response turn on an accepted Unix domain socket.
    pub fn serve_one_connection<F: Fs, C: Clock>(
        stream: UnixStream,
        dispatcher: &IpcDispatcher<F, C>,
    ) -> SyncResult<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let mut writer = stream;
        let mut line = String::new();
        while reader.read_line(&mut line)? > 0 {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                let out = dispatcher.handle_json_line(trimmed);
                writeln!(writer, "{out}")?;
                writer.flush()?;
            }
            line.clear();
        }
        Ok(())
    }

    pub fn bind_socket(socket_path: &Path) -> SyncResult<UnixListener> {
        if socket_path.exists() {
            let _ = std::fs::remove_file(socket_path);
        }
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(UnixListener::bind(socket_path)?)
    }

    pub fn send_request(socket_path: &Path, req: &IpcRequest) -> SyncResult<IpcResponse> {
        let mut stream = UnixStream::connect(socket_path)?;
        let payload = serde_json::to_string(req).map_err(|e| crate::SyncError::Io(e.to_string()))?;
        writeln!(stream, "{payload}")?;
        stream.flush()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        serde_json::from_str(&line).map_err(|e| crate::SyncError::Io(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexDb;
    use crate::traits::{SimClock, SimFs};

    #[test]
    fn ipc_concurrent_cli_tauri_mcp_writes_reject_stale_base_version_and_dedupe_retries() {
        let fs = SimFs::with_vault_id(10_000_000_000, "v-ipc");
        let clock = SimClock::new(20_000_000_000);
        let db = IndexDb::open_in_memory().unwrap();
        db.init_meta("dev-A", false).unwrap();
        let mut eng = VaultEngine::new(fs, clock, db);
        eng.startup().unwrap();

        let disp = IpcDispatcher::new(Arc::new(Mutex::new(eng)));

        // Protocol handshake check.
        assert_eq!(
            disp.handle(IpcRequest::Hello {
                client_name: "tauri".to_string(),
                protocol_version: IPC_PROTOCOL_VERSION,
            }),
            IpcResponse::HelloAck {
                protocol_version: IPC_PROTOCOL_VERSION,
                upgrade_required: false,
            }
        );
        assert_eq!(
            disp.handle(IpcRequest::Hello {
                client_name: "old-cli".to_string(),
                protocol_version: 99,
            }),
            IpcResponse::HelloAck {
                protocol_version: IPC_PROTOCOL_VERSION,
                upgrade_required: true,
            }
        );

        // Create file via Tauri client (base_generation = 0).
        let r1 = disp.handle(IpcRequest::WriteFile {
            request_id: "req-1".to_string(),
            rel_path: "notes/shared.md".to_string(),
            base_generation: 0,
            bytes_b64: BASE64.encode(b"v1 from tauri"),
        });
        let (file_id, gen1) = match r1 {
            IpcResponse::WriteAck {
                file_id,
                generation,
                deduplicated,
                ..
            } => {
                assert!(!deduplicated);
                (file_id, generation)
            }
            other => panic!("expected WriteAck, got {other:?}"),
        };

        // Retry same request_id (e.g. after timeout) -> deduplicated, no error!
        let r1_retry = disp.handle(IpcRequest::WriteFile {
            request_id: "req-1".to_string(),
            rel_path: "notes/shared.md".to_string(),
            base_generation: 0,
            bytes_b64: BASE64.encode(b"v1 from tauri"),
        });
        assert!(matches!(
            r1_retry,
            IpcResponse::WriteAck {
                deduplicated: true,
                ..
            }
        ));

        // Simulate CLI and MCP racing on gen1 concurrently across threads:
        // exactly ONE must succeed and the other MUST fail with `stale_base_version`.
        let d_cli = disp.clone();
        let d_mcp = disp.clone();
        let h1 = std::thread::spawn(move || {
            d_cli.handle(IpcRequest::WriteFile {
                request_id: "req-cli".to_string(),
                rel_path: "notes/shared.md".to_string(),
                base_generation: gen1,
                bytes_b64: BASE64.encode(b"v2 from cli"),
            })
        });
        let h2 = std::thread::spawn(move || {
            d_mcp.handle(IpcRequest::WriteFile {
                request_id: "req-mcp".to_string(),
                rel_path: "notes/shared.md".to_string(),
                base_generation: gen1,
                bytes_b64: BASE64.encode(b"v2 from mcp"),
            })
        });
        let res_a = h1.join().unwrap();
        let res_b = h2.join().unwrap();
        let successes = [&res_a, &res_b]
            .iter()
            .filter(|r| matches!(r, IpcResponse::WriteAck { .. }))
            .count();
        let stale_errs = [&res_a, &res_b]
            .iter()
            .filter(|r| matches!(r, IpcResponse::Error { code, .. } if code == "stale_base_version"))
            .count();
        assert_eq!(successes, 1);
        assert_eq!(stale_errs, 1);

        // Reconnect CRDT resync handshake delivers missing update from empty state vector.
        let resync = disp.handle(IpcRequest::ResyncSession {
            file_id,
            client_state_vector_b64: String::new(),
        });
        match resync {
            IpcResponse::ResyncAck {
                missing_update_b64, ..
            } => {
                assert!(!BASE64.decode(missing_update_b64).unwrap().is_empty());
            }
            other => panic!("expected ResyncAck, got {other:?}"),
        }
    }
}
