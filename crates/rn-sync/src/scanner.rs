use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::crdt::AdapterRegistry;
use crate::index::IndexDb;
use crate::paths::{is_ignored_temp_or_backup, validate_rel_path};
use crate::traits::{Clock, FileStat, Fs};
use crate::types::{Entry, FileKind, PendingItem, PendingKind, VersionVector};
use crate::{SyncError, SyncResult};

#[derive(Debug, Clone)]
pub struct ScanConfig {
    /// Block and ask for confirmation if at least this many files disappear
    /// AND the ratio meets `mass_delete_ratio`.
    pub mass_delete_min_count: usize,
    pub mass_delete_ratio: f64,
    /// Re-read & re-hash files modified within this recency window (nanoseconds)
    /// to guard against scanning mid-write.
    pub recent_mtime_guard_ns: i64,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            mass_delete_min_count: 10,
            mass_delete_ratio: 0.5,
            recent_mtime_guard_ns: 2_000_000_000, // 2 seconds
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanSummary {
    pub unchanged: usize,
    pub edited: usize,
    pub atomic_saved: usize,
    pub moved_by_inode: usize,
    pub moved_by_hash: usize,
    pub created: usize,
    pub deleted: usize,
    pub ignored: usize,
}

impl ScanSummary {
    pub fn total_changes(&self) -> usize {
        self.edited
            + self.atomic_saved
            + self.moved_by_inode
            + self.moved_by_hash
            + self.created
            + self.deleted
    }
}

#[derive(Debug, Clone)]
struct DiskFile {
    rel_path: String,
    name: String,
    stat: FileStat,
    hash: String,
    kind: FileKind,
}

fn split_name(rel_path: &str) -> String {
    rel_path
        .rsplit('/')
        .next()
        .unwrap_or(rel_path)
        .to_string()
}

fn hash_with_stability_check(
    fs: &dyn Fs,
    clock: &dyn Clock,
    rel_path: &str,
    initial_stat: FileStat,
    recent_guard_ns: i64,
) -> SyncResult<(FileStat, String)> {
    let mut stat = initial_stat;
    let bytes = fs.read(rel_path)?;
    let mut hash = hex::encode(blake3::hash(&bytes).as_bytes());
    let now_ns = clock.now_ns();
    let is_recent = now_ns.saturating_sub(stat.mtime_ns) < recent_guard_ns;

    if let Some(after) = fs.stat(rel_path)? {
        if after.size != stat.size || after.mtime_ns != stat.mtime_ns || is_recent {
            let bytes2 = fs.read(rel_path)?;
            hash = hex::encode(blake3::hash(&bytes2).as_bytes());
            stat = fs.stat(rel_path)?.unwrap_or(after);
        }
    }
    Ok((stat, hash))
}

/// Content-based watcher echo check (zero time windows).
/// Returns `true` iff the on-disk bytes currently match the indexed hash.
pub fn is_watcher_echo(fs: &dyn Fs, db: &IndexDb, rel_path: &str) -> SyncResult<bool> {
    let Some(entry) = db.get_live_entry_by_path(rel_path)? else {
        return Ok(false);
    };
    let Some(stat) = fs.stat(rel_path)? else {
        return Ok(false);
    };
    if stat.is_dir || stat.is_symlink || stat.size != entry.size {
        return Ok(false);
    }
    let bytes = fs.read(rel_path)?;
    let disk_hash = hex::encode(blake3::hash(&bytes).as_bytes());
    Ok(disk_hash == entry.hash)
}

/// Perform a full 5-step startup or periodic vault scan:
/// 1. Same path + same inode (or inode unavailable) -> unchanged or edited
/// 2. Known inode at a different path (confirmed by size+mtime or hash) -> moved
/// 3. Same path, new inode, old inode gone -> atomic-save edit
/// 4. Unique hash match between unmatched deleted & unmatched new -> moved
/// 5. Remaining unmatched -> deleted (unless join_mode or mass-delete guard) or created
pub fn scan_vault(
    fs: &dyn Fs,
    db: &IndexDb,
    clock: &dyn Clock,
    registry: &AdapterRegistry,
    cfg: &ScanConfig,
) -> SyncResult<ScanSummary> {
    scan_vault_with_options(fs, db, clock, registry, cfg, false)
}

pub fn scan_vault_with_options(
    fs: &dyn Fs,
    db: &IndexDb,
    clock: &dyn Clock,
    registry: &AdapterRegistry,
    cfg: &ScanConfig,
    allow_mass_delete: bool,
) -> SyncResult<ScanSummary> {
    // Guard: refuse to scan if `.riddlenote/vault.id` is missing (unmounted drive / wiped root).
    let vault_id_ok = fs
        .read(".riddlenote/vault.id")
        .map(|b| !b.is_empty())
        .unwrap_or(false);
    if !vault_id_ok {
        return Err(SyncError::MissingVaultId);
    }

    let meta = db.get_meta()?;
    let replica_id = meta.replica_id.clone();

    let walked = fs.walk()?;
    let mut summary = ScanSummary::default();
    let mut disk_files: Vec<DiskFile> = Vec::new();
    let mut disk_inodes: HashSet<u64> = HashSet::new();

    for (raw_rel, stat) in walked {
        if stat.is_dir || stat.is_symlink {
            continue;
        }
        if is_ignored_temp_or_backup(&raw_rel) {
            summary.ignored += 1;
            continue;
        }
        let rel_path = match validate_rel_path(&raw_rel) {
            Ok(p) => p,
            Err(_) => {
                summary.ignored += 1;
                continue;
            }
        };
        let (final_stat, hash) =
            hash_with_stability_check(fs, clock, &rel_path, stat, cfg.recent_mtime_guard_ns)?;
        if let Some(ino) = final_stat.inode {
            disk_inodes.insert(ino);
        }
        let kind = registry.classify_path(&rel_path);
        disk_files.push(DiskFile {
            name: split_name(&rel_path),
            rel_path,
            stat: final_stat,
            hash,
            kind,
        });
    }

    let live_entries = db.list_live_entries()?;
    let total_live = live_entries.len();

    let mut matched_old: HashSet<usize> = HashSet::new();
    let mut matched_new: HashSet<usize> = HashSet::new();
    let mut updates: Vec<Entry> = Vec::new();

    let old_by_path: HashMap<&str, usize> = live_entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.rel_path.as_str(), i))
        .collect();
    let old_by_inode: HashMap<u64, usize> = live_entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.inode.map(|ino| (ino, i)))
        .collect();

    // Step 1: Same path and same file identity (inode matches, or inode unavailable).
    for (ni, df) in disk_files.iter().enumerate() {
        if let Some(&oi) = old_by_path.get(df.rel_path.as_str()) {
            let old = &live_entries[oi];
            let same_identity = match (old.inode, df.stat.inode) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            if same_identity {
                matched_old.insert(oi);
                matched_new.insert(ni);
                if old.hash == df.hash && old.size == df.stat.size {
                    summary.unchanged += 1;
                } else {
                    crate::debug_log::log(
                        "scanner",
                        format!(
                            "EDITED rel={} old_hash={} new_hash={} old_sz={} new_sz={} old_mt={} new_mt={}",
                            df.rel_path,
                            &old.hash[..old.hash.len().min(10)],
                            &df.hash[..df.hash.len().min(10)],
                            old.size,
                            df.stat.size,
                            old.mtime_ns,
                            df.stat.mtime_ns,
                        ),
                    );
                    let mut next = old.clone();
                    next.hash = df.hash.clone();
                    next.size = df.stat.size;
                    next.mtime_ns = df.stat.mtime_ns;
                    next.inode = df.stat.inode;
                    next.kind = df.kind;
                    next.content_vv.increment(&replica_id);
                    next.local_seq = db.alloc_local_seq()?;
                    next.generation += 1;
                    next.last_writer = replica_id.clone();
                    updates.push(next);
                    summary.edited += 1;
                }
            }
        }
    }

    // Step 2: Known inode at a different path, confirmed by (size & mtime) or hash.
    for (ni, df) in disk_files.iter().enumerate() {
        if matched_new.contains(&ni) {
            continue;
        }
        if let Some(ino) = df.stat.inode {
            if let Some(&oi) = old_by_inode.get(&ino) {
                if !matched_old.contains(&oi) {
                    let old = &live_entries[oi];
                    let confirmed = (old.size == df.stat.size && old.mtime_ns == df.stat.mtime_ns)
                        || old.hash == df.hash;
                    if confirmed {
                        matched_old.insert(oi);
                        matched_new.insert(ni);
                        let mut next = old.clone();
                        next.rel_path = df.rel_path.clone();
                        next.name = df.name.clone();
                        next.loc_vv.increment(&replica_id);
                        if old.hash != df.hash {
                            next.hash = df.hash.clone();
                            next.size = df.stat.size;
                            next.mtime_ns = df.stat.mtime_ns;
                            next.content_vv.increment(&replica_id);
                        }
                        next.local_seq = db.alloc_local_seq()?;
                        next.generation += 1;
                        next.last_writer = replica_id.clone();
                        updates.push(next);
                        summary.moved_by_inode += 1;
                    }
                }
            }
        }
    }

    // Step 3: Same path, new inode, old inode gone -> atomic save edit.
    for (ni, df) in disk_files.iter().enumerate() {
        if matched_new.contains(&ni) {
            continue;
        }
        if let Some(&oi) = old_by_path.get(df.rel_path.as_str()) {
            if !matched_old.contains(&oi) {
                let old = &live_entries[oi];
                let old_inode_gone = old.inode.is_none_or(|ino| !disk_inodes.contains(&ino));
                if old_inode_gone {
                    matched_old.insert(oi);
                    matched_new.insert(ni);
                    let mut next = old.clone();
                    next.inode = df.stat.inode;
                    next.mtime_ns = df.stat.mtime_ns;
                    next.size = df.stat.size;
                    next.kind = df.kind;
                    if old.hash != df.hash {
                        next.hash = df.hash.clone();
                        next.content_vv.increment(&replica_id);
                        next.local_seq = db.alloc_local_seq()?;
                        next.generation += 1;
                        next.last_writer = replica_id.clone();
                        updates.push(next);
                        summary.atomic_saved += 1;
                    } else {
                        // Same content rewritten atomically: update inode/mtime silently.
                        updates.push(next);
                        summary.unchanged += 1;
                    }
                }
            }
        }
    }

    // Step 4: Unique hash match between remaining unmatched old & unmatched new -> moved.
    let mut old_hash_buckets: HashMap<&str, Vec<usize>> = HashMap::new();
    for (oi, e) in live_entries.iter().enumerate() {
        if !matched_old.contains(&oi) && !e.hash.is_empty() {
            old_hash_buckets.entry(e.hash.as_str()).or_default().push(oi);
        }
    }
    let mut new_hash_buckets: HashMap<&str, Vec<usize>> = HashMap::new();
    for (ni, df) in disk_files.iter().enumerate() {
        if !matched_new.contains(&ni) && !df.hash.is_empty() {
            new_hash_buckets.entry(df.hash.as_str()).or_default().push(ni);
        }
    }
    for (hash, old_idxs) in &old_hash_buckets {
        if old_idxs.len() == 1 {
            if let Some(new_idxs) = new_hash_buckets.get(hash) {
                if new_idxs.len() == 1 {
                    let oi = old_idxs[0];
                    let ni = new_idxs[0];
                    matched_old.insert(oi);
                    matched_new.insert(ni);
                    let old = &live_entries[oi];
                    let df = &disk_files[ni];
                    let mut next = old.clone();
                    next.rel_path = df.rel_path.clone();
                    next.name = df.name.clone();
                    next.inode = df.stat.inode;
                    next.mtime_ns = df.stat.mtime_ns;
                    next.loc_vv.increment(&replica_id);
                    next.local_seq = db.alloc_local_seq()?;
                    next.generation += 1;
                    next.last_writer = replica_id.clone();
                    updates.push(next);
                    summary.moved_by_hash += 1;
                }
            }
        }
    }

    // Step 5a: Remaining unmatched old entries -> deleted (guarded by join_mode & mass-delete).
    let unmatched_old: Vec<usize> = (0..live_entries.len())
        .filter(|oi| !matched_old.contains(oi))
        .collect();

    if !meta.join_mode && !unmatched_old.is_empty() {
        let del_count = unmatched_old.len();
        let ratio = if total_live > 0 {
            del_count as f64 / total_live as f64
        } else {
            0.0
        };
        if !allow_mass_delete && del_count >= cfg.mass_delete_min_count && ratio >= cfg.mass_delete_ratio {
            let mut folder_counts: HashMap<String, usize> = HashMap::new();
            let mut sample_paths: Vec<String> = Vec::new();
            for &oi in &unmatched_old {
                let rel = &live_entries[oi].rel_path;
                if sample_paths.len() < 12 {
                    sample_paths.push(rel.clone());
                }
                let folder = match rel.rsplit_once('/') {
                    Some((parent, _)) if !parent.is_empty() => parent.to_string(),
                    _ => "(root)".to_string(),
                };
                *folder_counts.entry(folder).or_insert(0) += 1;
            }
            let mut folders: Vec<(String, usize)> = folder_counts.into_iter().collect();
            folders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let folders_json: Vec<serde_json::Value> = folders
                .into_iter()
                .map(|(folder, count)| serde_json::json!({ "folder": folder, "count": count }))
                .collect();
            let payload_json = serde_json::json!({
                "deleted": del_count,
                "total": total_live,
                "folders": folders_json,
                "samplePaths": sample_paths,
            })
            .to_string();
            if let Ok(existing) = db.list_pending() {
                for item in existing {
                    if item.kind == PendingKind::MassDelete {
                        let _ = db.delete_pending(&item.id);
                    }
                }
            }
            db.insert_pending(&PendingItem {
                id: "mass-delete-__vault__".to_string(),
                kind: PendingKind::MassDelete,
                file_id: "__vault__".to_string(),
                peer_id: None,
                payload_json,
                created_at_ms: clock.now_ms(),
            })?;
            return Err(SyncError::MassDeleteBlocked {
                deleted: del_count,
                total: total_live,
            });
        }

        for oi in unmatched_old {
            let mut next = live_entries[oi].clone();
            next.deleted = true;
            next.inode = None;
            next.content_vv.increment(&replica_id);
            next.local_seq = db.alloc_local_seq()?;
            next.generation += 1;
            next.last_writer = replica_id.clone();
            updates.push(next);
            summary.deleted += 1;
        }
    }

    // Step 5b: Remaining unmatched disk files -> created (or unadopted baseline in join_mode).
    for (ni, df) in disk_files.iter().enumerate() {
        if matched_new.contains(&ni) {
            continue;
        }
        let mut loc_vv = VersionVector::new();
        let mut content_vv = VersionVector::new();
        let seq = if meta.join_mode {
            // Unadopted baseline from an existing vault folder (e.g. reinstall / re-join):
            // empty version vectors and seq=0 so we adopt remote IDs/VVs on first sync
            // without creating false conflicts or resurrecting remote deletes.
            0
        } else {
            loc_vv.increment(&replica_id);
            content_vv.increment(&replica_id);
            db.alloc_local_seq()?
        };
        updates.push(Entry {
            file_id: Uuid::now_v7().to_string(),
            parent_id: String::new(),
            name: df.name.clone(),
            rel_path: df.rel_path.clone(),
            kind: df.kind,
            hash: df.hash.clone(),
            size: df.stat.size,
            mtime_ns: df.stat.mtime_ns,
            inode: df.stat.inode,
            loc_vv,
            content_vv,
            deleted: false,
            local_seq: seq,
            generation: 1,
            last_writer: replica_id.clone(),
        });
        summary.created += 1;
    }

    for entry in &updates {
        db.upsert_entry(entry)?;
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traits::{SimClock, SimFs};

    #[test]
    fn scanner_classifies_offline_edit_rename_atomic_save_replace_delete() {
        let fs = SimFs::with_vault_id(10_000_000_000, "vault-1");
        let clock = SimClock::new(20_000_000_000);
        let db = IndexDb::open_in_memory().unwrap();
        db.init_meta("dev-A", false).unwrap();
        let reg = AdapterRegistry::default();
        let cfg = ScanConfig::default();

        fs.external_edit_in_place("notes/a.md", b"alpha");
        fs.external_edit_in_place("notes/b.md", b"beta-unique-content");
        fs.external_edit_in_place("notes/c.md", b"gamma-atomic");
        fs.external_edit_in_place("notes/d.md", b"delta-copy-move");
        fs.external_edit_in_place("notes/e.md", b"epsilon-delete");

        let s1 = scan_vault(&fs, &db, &clock, &reg, &cfg).unwrap();
        assert_eq!(s1.created, 5);
        assert!(is_watcher_echo(&fs, &db, "notes/a.md").unwrap());

        let id_a = db.get_live_entry_by_path("notes/a.md").unwrap().unwrap().file_id;
        let id_b = db.get_live_entry_by_path("notes/b.md").unwrap().unwrap().file_id;
        let id_c = db.get_live_entry_by_path("notes/c.md").unwrap().unwrap().file_id;
        let id_d = db.get_live_entry_by_path("notes/d.md").unwrap().unwrap().file_id;

        // Offline operations while app is closed:
        fs.advance_ms(5_000);
        clock.advance_ms(5_000);
        fs.external_edit_in_place("notes/a.md", b"alpha-edited");
        fs.external_rename("notes/b.md", "archive/b-renamed.md");
        fs.external_atomic_save("notes/c.md", b"gamma-atomic-v2");
        fs.external_copy_move("notes/d.md", "archive/d-copied.md");
        fs.external_delete("notes/e.md");
        // Ignored temp file should not be tracked or matched as move target:
        fs.external_edit_in_place("notes/.a.md.swp", b"epsilon-delete");

        assert!(!is_watcher_echo(&fs, &db, "notes/a.md").unwrap());

        let s2 = scan_vault(&fs, &db, &clock, &reg, &cfg).unwrap();
        assert_eq!(s2.edited, 1);
        assert_eq!(s2.moved_by_inode, 1);
        assert_eq!(s2.atomic_saved, 1);
        assert_eq!(s2.moved_by_hash, 1);
        assert_eq!(s2.deleted, 1);
        assert_eq!(s2.ignored, 1);

        // File IDs must be preserved across edit, inode-move, atomic-save, and hash-move!
        assert_eq!(db.get_live_entry_by_path("notes/a.md").unwrap().unwrap().file_id, id_a);
        assert_eq!(db.get_live_entry_by_path("archive/b-renamed.md").unwrap().unwrap().file_id, id_b);
        assert_eq!(db.get_live_entry_by_path("notes/c.md").unwrap().unwrap().file_id, id_c);
        assert_eq!(db.get_live_entry_by_path("archive/d-copied.md").unwrap().unwrap().file_id, id_d);
        assert!(db.get_live_entry_by_path("notes/e.md").unwrap().is_none());

        // Rescan after settle must be a strict no-op.
        let s3 = scan_vault(&fs, &db, &clock, &reg, &cfg).unwrap();
        assert_eq!(s3.total_changes(), 0);
        assert_eq!(s3.unchanged, 4);
    }

    #[test]
    fn scanner_halts_on_missing_vault_id_and_flags_mass_delete() {
        let fs_no_id = SimFs::new(10_000_000_000);
        let clock = SimClock::new(20_000_000_000);
        let db = IndexDb::open_in_memory().unwrap();
        db.init_meta("dev-A", false).unwrap();
        let reg = AdapterRegistry::default();
        let cfg = ScanConfig {
            mass_delete_min_count: 3,
            mass_delete_ratio: 0.5,
            ..Default::default()
        };

        assert!(matches!(
            scan_vault(&fs_no_id, &db, &clock, &reg, &cfg),
            Err(SyncError::MissingVaultId)
        ));

        let fs = SimFs::with_vault_id(10_000_000_000, "vault-mass");
        for i in 0..4 {
            fs.external_edit_in_place(&format!("n{i}.md"), format!("body-{i}").as_bytes());
        }
        scan_vault(&fs, &db, &clock, &reg, &cfg).unwrap();

        // Wipe 3 of 4 files -> should block mass delete without marking tombstones.
        for i in 0..3 {
            fs.external_delete(&format!("n{i}.md"));
        }
        let err = scan_vault(&fs, &db, &clock, &reg, &cfg).unwrap_err();
        assert!(matches!(
            err,
            SyncError::MassDeleteBlocked { deleted: 3, total: 4 }
        ));
        assert_eq!(db.list_live_entries().unwrap().len(), 4);
        assert_eq!(db.list_pending_for_file("__vault__").unwrap().len(), 1);
    }
}
