use std::collections::HashMap;
use std::sync::Arc;
use std::fs;
use std::path::{Path, PathBuf};

use iroh_docs::api::Doc as IrohDoc;
use iroh_docs::AuthorId;

use super::docs_sync::{all_member_addrs, is_delete_pending, is_locally_deleted};
use super::host::CollabHost;
use super::paths::{clean_rel, share_base_dir, vault_rel_to_share_rel};
use super::store::{
    is_authorized_for_path, is_excluded_nested, load_collab_file, load_docs_sync_state,
    now_unix_secs,
};
use super::types::{CollabFileState, DocsSyncLocalState, GossipMessage, ShareEntry};
use super::CollabEngine;
use crate::database::{Database, Op};

pub(crate) const PREFIX_DBOPS: &str = "dbops:";

fn vault_rel_from_abs(vault_path: &str, abs_path: &str) -> Option<String> {
    let vp = std::fs::canonicalize(vault_path).unwrap_or_else(|_| PathBuf::from(vault_path));
    let ap = std::fs::canonicalize(abs_path).unwrap_or_else(|_| PathBuf::from(abs_path));
    let rel = ap.strip_prefix(&vp).ok()?;
    Some(clean_rel(&rel.to_string_lossy().replace('\\', "/")))
}

/// Middleware called by `DatabasePool` after any mutating DB command.
/// Broadcasts ops live over gossip AND persists them into `iroh-docs` (`dbops:`)
/// so offline peers merge them on reconnect.
pub fn notify_db_ops(engine: &CollabEngine, host: &Arc<dyn CollabHost>, abs_db_path: &str, ops: Vec<Op>) {
    if ops.is_empty() {
        return;
    }
    let app_c = host.clone();
    let eng_c = engine.clone();
    let abs_c = abs_db_path.to_string();
    crate::spawn(async move {
        let engine = eng_c;
        let Some(vp) = engine.inner.active_vault.read().await.clone() else {
            return;
        };
        let Some(vault_rel) = vault_rel_from_abs(&vp, &abs_c) else {
            return;
        };
        let Ok(node) = engine.ensure_node(&app_c).await else {
            return;
        };
        let Ok(state) = load_collab_file(&vp) else {
            return;
        };
        let Ok(ops_json) = serde_json::to_string(&ops) else {
            return;
        };

        let sync_state = load_docs_sync_state(&vp);
        for share in &state.shares {
            let Some(share_rel) = vault_rel_to_share_rel(share, &node.node_id_str, &vault_rel) else {
                continue;
            };
            if is_locally_deleted(&sync_state, &share.id, &share_rel) {
                continue;
            }
            if !is_authorized_for_path(share, &node.node_id_str, &share_rel, true) {
                continue;
            }
            engine
                .broadcast_live_message(
                    &app_c,
                    share,
                    GossipMessage::DbOps {
                        share_id: share.id.clone(),
                        rel_path: share_rel.clone(),
                        sender_id: node.node_id_str.clone(),
                        ops_json: ops_json.clone(),
                    },
                )
                .await;

            if let Ok((doc, _)) = engine.ensure_share_doc(&app_c, &vp, &share.id).await {
                let batch_id = ops
                    .first()
                    .map(|o| o.op_id.clone())
                    .unwrap_or_else(|| format!("{}", now_unix_secs()));
                let key = format!("{PREFIX_DBOPS}{share_rel}/{batch_id}");
                let _ = doc
                    .set_bytes(node.my_author, key.into_bytes(), ops_json.as_bytes().to_vec())
                    .await;
                let addrs = all_member_addrs(share, &node.node_id_str);
                if !addrs.is_empty() {
                    let _ = doc.start_sync(addrs).await;
                }
            }
        }
    });
}

impl CollabEngine {
    pub(crate) async fn gc_share_databases(&self, host: &Arc<dyn CollabHost>, vault_path: &str, share_id: &str) {
        let local_id = {
            let guard = self.inner.node.lock().await;
            guard
                .as_ref()
                .map(|n| n.node_id_str.clone())
                .unwrap_or_default()
        };
        let Ok(state) = load_collab_file(vault_path) else {
            return;
        };
        let Some(share) = state.shares.iter().find(|s| s.id == share_id) else {
            return;
        };
        let Ok(base) = share_base_dir(vault_path, share, &local_id) else {
            return;
        };
        let Ok(files) = super::store::collect_share_files(vault_path, share, &local_id, None) else {
            return;
        };
        let Some(pool) = host.database_pool() else {
            return;
        };
        for rel in files {
            if !rel.to_lowercase().ends_with(".rdb") {
                continue;
            }
            let abs_str = base.join(&rel).to_string_lossy().to_string();
            let _ = pool.with_db(&abs_str, &local_id, |db| {
                let _ = db.gc_tombstones();
                let _ = db.gc_changed_index();
                Ok(())
            });
        }
    }

    pub(crate) async fn publish_db_ops(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share: &ShareEntry,
        share_rel: &str,
        ops: &[Op],
    ) {
        if ops.is_empty() {
            return;
        }
        let Ok(node) = self.ensure_node(host).await else {
            return;
        };
        if !is_authorized_for_path(share, &node.node_id_str, share_rel, true) {
            return;
        }
        let Ok(ops_json) = serde_json::to_string(ops) else {
            return;
        };
        self.broadcast_live_message(
            host,
            share,
            GossipMessage::DbOps {
                share_id: share.id.clone(),
                rel_path: share_rel.to_string(),
                sender_id: node.node_id_str.clone(),
                ops_json: ops_json.clone(),
            },
        )
        .await;
        if let Ok((doc, _)) = self.ensure_share_doc(host, vault_path, &share.id).await {
            let batch_id = ops
                .first()
                .map(|o| o.op_id.clone())
                .unwrap_or_else(|| format!("{}", now_unix_secs()));
            let key = format!("{PREFIX_DBOPS}{share_rel}/{batch_id}");
            let _ = doc
                .set_bytes(node.my_author, key.into_bytes(), ops_json.into_bytes())
                .await;
            let addrs = all_member_addrs(share, &node.node_id_str);
            if !addrs.is_empty() {
                let _ = doc.start_sync(addrs).await;
            }
        }
    }

    pub(crate) async fn apply_remote_db_ops_to_share(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        share: &ShareEntry,
        local_id: &str,
        share_rel: &str,
        ops: &[Op],
    ) -> usize {
        if ops.is_empty() {
            return 0;
        }
        let Ok(base) = share_base_dir(vault_path, share, local_id) else {
            return 0;
        };
        let clean = clean_rel(share_rel);
        if clean.is_empty() {
            return 0;
        }
        let sync_state = load_docs_sync_state(vault_path);
        let collab_state = load_collab_file(vault_path).unwrap_or_default();
        if is_locally_deleted(&sync_state, &share.id, &clean)
            || is_delete_pending(&collab_state, &share.id, &clean)
        {
            return 0;
        }
        let abs = base.join(&clean);
        let created_new = !abs.exists();
        if created_new {
            if let Some(parent) = abs.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if Database::create(&abs, local_id).is_err() {
                return 0;
            }
        }
        let abs_str = abs.to_string_lossy().replace('\\', "/");
        let applied = match host.database_pool() {
            Some(pool) => pool
                .with_db(&abs_str, local_id, |db| {
                    let n = db.apply_remote_ops(ops)?;
                    if n > 0 {
                        let _ = db.checkpoint();
                    }
                    Ok(n)
                })
                .unwrap_or(0),
            None => Database::open(&abs, local_id)
                .and_then(|mut db| {
                    let n = db.apply_remote_ops(ops)?;
                    if n > 0 {
                        let _ = db.checkpoint();
                    }
                    Ok(n)
                })
                .unwrap_or(0),
        };
        if created_new {
            let _ = host.emit_event("vault-fs-changed", serde_json::to_value(serde_json::json!({})).unwrap_or(serde_json::Value::Null));
        }
        if applied > 0 || created_new {
            let _ = host.emit_event("db-changed", serde_json::to_value(serde_json::json!({ "path": abs_str })).unwrap_or(serde_json::Value::Null));
        }
        applied
    }

    pub(crate) async fn reconcile_db_ops_with_host(
        &self,
        host: &Arc<dyn CollabHost>,
        vault_path: &str,
        doc: &IrohDoc,
        base: &Path,
        share: &ShareEntry,
        local_id: &str,
        author_to_node: &HashMap<AuthorId, String>,
        excluded_nested: &[String],
        local_sync_state: &DocsSyncLocalState,
        collab_file_snapshot: &CollabFileState,
        remaining_doc_rels: &mut std::collections::HashSet<String>,
        disk_changed: &mut bool,
        updated_files: &mut Vec<String>,
    ) {
        let dbops_entries = self.read_entries_with_prefix(doc, PREFIX_DBOPS).await;
        let mut dbops_by_rel: HashMap<String, Vec<Op>> = HashMap::new();
        for entry in dbops_entries {
            let Ok(key_str) = std::str::from_utf8(entry.key()) else {
                continue;
            };
            let Some(rest) = key_str.strip_prefix(PREFIX_DBOPS) else {
                continue;
            };
            let Some((raw_rel, _batch_id)) = rest.rsplit_once('/') else {
                continue;
            };
            let rel = clean_rel(raw_rel);
            if rel.is_empty() || is_excluded_nested(&rel, excluded_nested) {
                continue;
            }
            remaining_doc_rels.insert(rel.clone());
            if is_delete_pending(collab_file_snapshot, &share.id, &rel)
                || is_locally_deleted(local_sync_state, &share.id, &rel)
            {
                continue;
            }
            let Some(sender_node) = author_to_node.get(&entry.author()) else {
                continue;
            };
            if sender_node == local_id || !is_authorized_for_path(share, sender_node, &rel, true) {
                continue;
            }
            if let Some(bytes) = self.read_entry_bytes_with_host(host, &entry).await {
                if let Ok(mut ops) = serde_json::from_slice::<Vec<Op>>(&bytes) {
                    dbops_by_rel.entry(rel).or_default().append(&mut ops);
                }
            }
        }
        for (rel, ops) in dbops_by_rel {
            if ops.is_empty() {
                continue;
            }
            if is_locally_deleted(&load_docs_sync_state(vault_path), &share.id, &rel) {
                continue;
            }
            let abs = base.join(&rel);
            let created_new = !abs.exists();
            if created_new {
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if Database::create(&abs, local_id).is_err() {
                    continue;
                }
                *disk_changed = true;
            }
            let abs_str = abs.to_string_lossy().replace('\\', "/");
            let applied = if let Some(pool) = host.database_pool() {
                pool.with_db(&abs_str, local_id, |db| {
                        let n = db.apply_remote_ops(&ops)?;
                        if n > 0 {
                            let _ = db.checkpoint();
                        }
                        Ok(n)
                    })
                    .unwrap_or(0)
            } else {
                Database::open(&abs, local_id)
                    .and_then(|mut db| {
                        let n = db.apply_remote_ops(&ops)?;
                        if n > 0 {
                            let _ = db.checkpoint();
                        }
                        Ok(n)
                    })
                    .unwrap_or(0)
            };
            if applied > 0 || created_new {
                host.emit_event("db-changed", serde_json::json!({ "path": abs_str }));
                updated_files.push(rel);
            }
        }
    }
}
