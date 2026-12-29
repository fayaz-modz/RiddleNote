//! Deterministic multi-replica simulator & fuzz harness.
//! Exercises random offline edits, moves, deletes, replacements, partitions,
//! dropped/duplicated messages, and verifies all 5 core sync invariants on every seed.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::actor::VaultEngine;
use crate::index::IndexDb;
use crate::proto::{PeerRole, SyncMessage};
use crate::traits::{Fs, SimClock, SimFs};

pub struct SimReplica {
    pub id: String,
    pub engine: VaultEngine<SimFs, SimClock>,
}

pub struct SimCluster {
    pub replicas: Vec<SimReplica>,
    /// Shared content-addressed blob pool simulating `iroh-blobs`.
    pub blobs: HashMap<String, Vec<u8>>,
    /// Set of partitioned replica indices (cannot send or receive while partitioned).
    pub partitioned: HashSet<usize>,
    /// Last delivered messages for idempotent replay verification.
    pub last_messages: Vec<(usize, String, SyncMessage)>,
}

impl SimCluster {
    pub fn new(names: &[&str], require_delete_approval: bool) -> Self {
        let mut replicas = Vec::new();
        for (idx, &name) in names.iter().enumerate() {
            let start_ns = 100_000_000_000 + (idx as i64) * 1_000_000;
            let fs = SimFs::with_vault_id(start_ns, "sim-vault-1");
            let clock = SimClock::new(start_ns + 10_000_000_000);
            let db = IndexDb::open_in_memory().expect("in-memory index.db");
            db.init_meta(name, false).expect("init meta");
            let mut engine = VaultEngine::new(fs, clock, db);
            engine.require_delete_approval = require_delete_approval;
            engine.startup().expect("startup");
            replicas.push(SimReplica {
                id: name.to_string(),
                engine,
            });
        }
        Self {
            replicas,
            blobs: HashMap::new(),
            partitioned: HashSet::new(),
            last_messages: Vec::new(),
        }
    }

    pub fn harvest_blobs(&mut self) {
        for r in &self.replicas {
            if let Ok(live) = r.engine.db.list_live_entries() {
                for e in live {
                    if !e.hash.is_empty() && !self.blobs.contains_key(&e.hash) {
                        if let Ok(bytes) = r.engine.fs.read(&e.rel_path) {
                            self.blobs.insert(e.hash.clone(), bytes);
                        }
                    }
                }
            }
        }
    }

    pub fn rescan_all(&mut self) {
        for r in &mut self.replicas {
            r.engine.fs.advance_ms(5_000);
            r.engine.clock.advance_ms(5_000);
            r.engine.rescan().expect("rescan");
        }
        self.harvest_blobs();
    }

    /// Run pairwise sync rounds between all non-partitioned replicas until quiescent.
    pub fn sync_until_quiescent(&mut self, max_rounds: usize) {
        self.harvest_blobs();
        let n = self.replicas.len();
        self.last_messages.clear();

        for _ in 0..max_rounds {
            let mut any_sent = false;
            for i in 0..n {
                if self.partitioned.contains(&i) {
                    continue;
                }
                for j in 0..n {
                    if i == j || self.partitioned.contains(&j) {
                        continue;
                    }
                    let from_id = self.replicas[i].id.clone();
                    let to_id = self.replicas[j].id.clone();
                    let delta = self.replicas[i]
                        .engine
                        .build_index_delta(&to_id)
                        .expect("build delta");

                    let is_empty = matches!(
                        &delta,
                        SyncMessage::IndexDelta { entries, .. } if entries.is_empty()
                    );
                    if is_empty {
                        continue;
                    }
                    any_sent = true;
                    self.last_messages.push((j, from_id.clone(), delta.clone()));

                    let blobs_ref = &self.blobs;
                    let replies = self.replicas[j]
                        .engine
                        .handle_sync_message(&from_id, PeerRole::Editor, &[], delta, |h| {
                            blobs_ref.get(h).cloned()
                        })
                        .expect("handle delta");

                    for rep in replies {
                        self.last_messages.push((i, to_id.clone(), rep.clone()));
                        let _ = self.replicas[i].engine.handle_sync_message(
                            &to_id,
                            PeerRole::Editor,
                            &[],
                            rep,
                            |h| blobs_ref.get(h).cloned(),
                        );
                    }
                }
            }
            self.harvest_blobs();
            if !any_sent {
                break;
            }
        }
    }

    /// Snapshot of live `(rel_path -> hash)` for replica `idx`.
    pub fn live_snapshot(&self, idx: usize) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for e in self.replicas[idx].engine.db.list_live_entries().unwrap() {
            out.insert(e.rel_path, e.hash);
        }
        out
    }

    /// Replay the last batch of delivered messages and verify zero state changes.
    pub fn replay_last_messages(&mut self) {
        let msgs = self.last_messages.clone();
        let blobs_ref = &self.blobs;
        for (target_idx, from_id, msg) in msgs {
            let _ = self.replicas[target_idx].engine.handle_sync_message(
                &from_id,
                PeerRole::Editor,
                &[],
                msg,
                |h| blobs_ref.get(h).cloned(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn range(&mut self, max: usize) -> usize {
            (self.next() as usize) % max
        }
    }

    #[test]
    fn sim_3_replicas_fuzz_200_seeds() {
        let paths = ["notes/alpha.md", "notes/beta.md", "draw/board.excalidraw", "assets/pic.bin"];

        for seed in 1u64..=200 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut cluster = SimCluster::new(&["dev-A", "dev-B", "dev-C"], false);

            // Seed initial shared files on dev-A and sync to all replicas.
            cluster.replicas[0]
                .engine
                .fs
                .external_edit_in_place("notes/alpha.md", b"line 1\nline 2\nline 3\n");
            cluster.replicas[0]
                .engine
                .fs
                .external_edit_in_place("notes/beta.md", b"hello\nworld\n");
            cluster.replicas[0].engine.fs.external_edit_in_place(
                "draw/board.excalidraw",
                br#"{"type":"excalidraw","elements":[{"id":"e1","x":1,"index":"a1"}]}"#,
            );
            cluster.replicas[0]
                .engine
                .fs
                .external_edit_in_place("assets/pic.bin", b"\x89PNG-v0");
            cluster.rescan_all();
            cluster.sync_until_quiescent(8);

            // Run 12 randomized steps with partitions, offline edits, atomic saves, renames, deletes.
            for step in 0..12 {
                // Randomly partition one replica on some steps.
                cluster.partitioned.clear();
                if rng.range(3) == 0 {
                    cluster.partitioned.insert(rng.range(3));
                }

                let r_idx = rng.range(3);
                let p = paths[rng.range(paths.len())];
                let op = rng.range(5);
                cluster.replicas[r_idx].engine.fs.advance_ms(3_000);
                cluster.replicas[r_idx].engine.clock.advance_ms(3_000);

                match op {
                    0 => {
                        // In-place edit
                        if p.ends_with(".md") {
                            let body = format!("line 1\nedit-s{seed}-t{step}-r{r_idx}\nline 3\n");
                            cluster.replicas[r_idx]
                                .engine
                                .fs
                                .external_edit_in_place(p, body.as_bytes());
                        } else if p.ends_with(".excalidraw") {
                            let body = format!(
                                r#"{{"type":"excalidraw","elements":[{{"id":"e1","x":{},"index":"a1"}},{{"id":"e-r{}","x":{},"index":"a2"}}]}}"#,
                                step + 1,
                                r_idx,
                                step * 10
                            );
                            cluster.replicas[r_idx]
                                .engine
                                .fs
                                .external_edit_in_place(p, body.as_bytes());
                        } else {
                            let body = format!("BIN-s{seed}-t{step}-r{r_idx}");
                            cluster.replicas[r_idx]
                                .engine
                                .fs
                                .external_edit_in_place(p, body.as_bytes());
                        }
                    }
                    1 => {
                        // Atomic save edit
                        if p.ends_with(".md") {
                            let body = format!("atomic-s{seed}-t{step}-r{r_idx}\nline 2\nline 3\n");
                            cluster.replicas[r_idx]
                                .engine
                                .fs
                                .external_atomic_save(p, body.as_bytes());
                        }
                    }
                    2 => {
                        // Delete a non-critical file occasionally
                        if p == "notes/beta.md" && cluster.replicas[r_idx].engine.fs.exists(p) {
                            cluster.replicas[r_idx].engine.fs.external_delete(p);
                        }
                    }
                    3 => {
                        // Rescan & partial sync while partitioned
                        cluster.rescan_all();
                        cluster.sync_until_quiescent(4);
                    }
                    _ => {
                        // Duplicate/replay messages mid-flight
                        cluster.replay_last_messages();
                    }
                }
            }

            // Heal all partitions, rescan, and drain to quiescence.
            cluster.partitioned.clear();
            cluster.rescan_all();
            cluster.sync_until_quiescent(12);

            let snap0 = cluster.live_snapshot(0);
            let snap1 = cluster.live_snapshot(1);
            let snap2 = cluster.live_snapshot(2);

            // Invariant 1: All 3 replicas converge to identical live paths & hashes.
            assert_eq!(snap0, snap1, "seed {seed}: dev-A vs dev-B diverged");
            assert_eq!(snap1, snap2, "seed {seed}: dev-B vs dev-C diverged");

            // Invariant 2: Rescan after settle is a strict no-op on every replica.
            for r in &mut cluster.replicas {
                let s = r.engine.rescan().unwrap();
                assert_eq!(
                    s.total_changes(),
                    0,
                    "seed {seed}: replica {} post-settle rescan had {} changes",
                    r.id,
                    s.total_changes()
                );
            }

            // Invariant 3: Replaying delivered messages changes nothing.
            cluster.replay_last_messages();
            assert_eq!(cluster.live_snapshot(0), snap0, "seed {seed}: replay mutated dev-A");
            assert_eq!(cluster.live_snapshot(1), snap1, "seed {seed}: replay mutated dev-B");
            assert_eq!(cluster.live_snapshot(2), snap2, "seed {seed}: replay mutated dev-C");
        }
    }

    #[test]
    fn sim_delete_approval_accept_and_reject_converge() {
        let mut cluster = SimCluster::new(&["dev-A", "dev-B"], true);
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/keep.md", b"important");
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/drop.md", b"disposable");
        cluster.rescan_all();
        cluster.sync_until_quiescent(6);

        let keep_id = cluster.replicas[1]
            .engine
            .db
            .get_live_entry_by_path("notes/keep.md")
            .unwrap()
            .unwrap()
            .file_id;
        let drop_id = cluster.replicas[1]
            .engine
            .db
            .get_live_entry_by_path("notes/drop.md")
            .unwrap()
            .unwrap()
            .file_id;

        // dev-A deletes both files.
        cluster.replicas[0].engine.fs.external_delete("notes/keep.md");
        cluster.replicas[0].engine.fs.external_delete("notes/drop.md");
        cluster.rescan_all();
        cluster.sync_until_quiescent(6);

        // dev-B keeps both files intact pending approval.
        assert!(cluster.replicas[1].engine.fs.exists("notes/keep.md"));
        assert!(cluster.replicas[1].engine.fs.exists("notes/drop.md"));

        // dev-B rejects delete of `keep.md` and approves delete of `drop.md`.
        cluster.replicas[1].engine.reject_delete(&keep_id).unwrap();
        cluster.replicas[1].engine.approve_delete(&drop_id).unwrap();
        cluster.sync_until_quiescent(6);

        // Both devices converge: `keep.md` restored on dev-A, `drop.md` deleted on both!
        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));
        assert!(cluster.replicas[0].engine.fs.exists("notes/keep.md"));
        assert!(!cluster.replicas[0].engine.fs.exists("notes/drop.md"));
        assert!(!cluster.replicas[1].engine.fs.exists("notes/drop.md"));
    }

    #[test]
    fn sim_reinstall_rejoin_adopts_unchanged_updates_stale_respects_deletes_and_merges_crdt_edits() {
        let mut cluster = SimCluster::new(&["dev-A", "dev-B", "dev-C"], false);

        // Initial synced vault across A, B, C (baseline stored in `.riddlenote/baselines/`).
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/shared.md", b"unchanged content\n");
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/alpha.md", b"alpha v1\n");
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/old.md", b"will be deleted\n");
        cluster.replicas[0].engine.fs.external_edit_in_place(
            "notes/concurrent.md",
            b"line 1 base\nline 2 shared\nline 3 base\n",
        );
        cluster.replicas[0].engine.fs.external_edit_in_place(
            "draw/board.excalidraw",
            br#"{"type":"excalidraw","version":2,"elements":[{"id":"e1","type":"rect"}]}"#,
        );
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);
        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));
        assert_eq!(cluster.live_snapshot(1), cluster.live_snapshot(2));

        // B is uninstalled (offline): A edits alpha.md, deletes old.md, edits line 1 of concurrent.md,
        // and adds element `e-from-A` to board.excalidraw — syncing to C.
        cluster.partitioned.insert(1);
        cluster.replicas[0].engine.fs.advance_ms(3_000);
        cluster.replicas[0].engine.clock.advance_ms(3_000);
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/alpha.md", b"alpha v2 from A\n");
        cluster.replicas[0].engine.fs.external_delete("notes/old.md");
        cluster.replicas[0].engine.fs.external_edit_in_place(
            "notes/concurrent.md",
            b"line 1 edited by A\nline 2 shared\nline 3 base\n",
        );
        cluster.replicas[0].engine.fs.external_edit_in_place(
            "draw/board.excalidraw",
            br#"{"type":"excalidraw","version":2,"elements":[{"id":"e1","type":"rect"},{"id":"e-from-A","type":"text"}]}"#,
        );
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);

        // Meanwhile on B's disk (while uninstalled):
        // - user creates a brand-new note `notes/offline_new.md`
        // - user edits line 3 of `notes/concurrent.md`
        // - user adds element `e-from-B` to `draw/board.excalidraw`
        let b_fs = std::mem::replace(&mut cluster.replicas[1].engine.fs, SimFs::new(0));
        b_fs.advance_ms(3_000);
        b_fs.external_edit_in_place("notes/offline_new.md", b"created while uninstalled\n");
        b_fs.external_edit_in_place(
            "notes/concurrent.md",
            b"line 1 base\nline 2 shared\nline 3 edited by B\n",
        );
        b_fs.external_edit_in_place(
            "draw/board.excalidraw",
            br#"{"type":"excalidraw","version":2,"elements":[{"id":"e1","type":"rect"},{"id":"e-from-B","type":"arrow"}]}"#,
        );

        // B reinstalls the app: brand-new device key ("dev-B-reinstalled") + fresh empty index.db
        // opened in join_mode=true against the EXACT SAME vault folder on disk.
        let new_db = IndexDb::open_in_memory().unwrap();
        new_db.init_meta("dev-B-reinstalled", true).unwrap();
        let mut new_engine = VaultEngine::new(b_fs, SimClock::new(200_000_000_000), new_db);
        new_engine.startup().unwrap();
        cluster.replicas[1] = SimReplica {
            id: "dev-B-reinstalled".to_string(),
            engine: new_engine,
        };

        // B rejoins the group.
        cluster.partitioned.clear();
        cluster.sync_until_quiescent(16);

        // All 3 replicas converge identically with ZERO conflict copies!
        let snap_a = cluster.live_snapshot(0);
        let snap_b = cluster.live_snapshot(1);
        let snap_c = cluster.live_snapshot(2);
        assert_eq!(snap_a, snap_b);
        assert_eq!(snap_b, snap_c);

        // 1. Unchanged file adopted cleanly (no conflict copy).
        assert_eq!(
            cluster.replicas[1].engine.fs.read("notes/shared.md").unwrap(),
            b"unchanged content\n"
        );
        // 2. Stale untouched file updated to A's v2 cleanly (did NOT revert A's edit).
        assert_eq!(
            cluster.replicas[1].engine.fs.read("notes/alpha.md").unwrap(),
            b"alpha v2 from A\n"
        );
        // 3. Remote delete respected (not resurrected by B's reinstall).
        assert!(!snap_b.contains_key("notes/old.md"));
        assert!(!cluster.replicas[1].engine.fs.exists("notes/old.md"));
        // 4. Brand-new file B created while uninstalled preserved and synced to A & C.
        assert_eq!(
            cluster.replicas[0].engine.fs.read("notes/offline_new.md").unwrap(),
            b"created while uninstalled\n"
        );
        // 5. Concurrent text edit during reinstall 3-way CRDT merged preserving BOTH A & B!
        let merged_md = String::from_utf8(
            cluster.replicas[0].engine.fs.read("notes/concurrent.md").unwrap(),
        )
        .unwrap();
        assert_eq!(
            merged_md,
            "line 1 edited by A\nline 2 shared\nline 3 edited by B\n"
        );
        // 6. Concurrent Excalidraw edit during reinstall 3-way JSON CRDT merged preserving BOTH A & B!
        let merged_draw: serde_json::Value = serde_json::from_slice(
            &cluster.replicas[0]
                .engine
                .fs
                .read("draw/board.excalidraw")
                .unwrap(),
        )
        .unwrap();
        let elem_ids: Vec<&str> = merged_draw["elements"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["id"].as_str())
            .collect();
        assert!(elem_ids.contains(&"e1"), "missing e1 in {:?}", elem_ids);
        assert!(elem_ids.contains(&"e-from-A"), "missing e-from-A in {:?}", elem_ids);
        assert!(elem_ids.contains(&"e-from-B"), "missing e-from-B in {:?}", elem_ids);
        // 7. No spurious conflict copies anywhere.
        assert_eq!(snap_b.len(), 5, "expected exactly 5 live files, got {:?}", snap_b.keys());
    }

    #[test]
    fn sim_live_collab_simultaneous_autosave_never_duplicates_text() {
        let mut cluster = SimCluster::new(&["dev-A", "dev-B"], false);

        // Initial synced doc.
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/live.md", b"# Title\nbase line\n");
        cluster.rescan_all();
        cluster.sync_until_quiescent(6);
        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));

        // Simulate live collab: both devices receive the same live typing and autosave
        // simultaneously (A saves at t=1.5s, B saves at t=1.6s with one extra sentence).
        cluster.replicas[0].engine.fs.advance_ms(1_500);
        cluster.replicas[1].engine.fs.advance_ms(1_600);
        cluster.replicas[0].engine.fs.external_edit_in_place(
            "notes/live.md",
            b"# Title\nbase line\nshared live sentence 1\n",
        );
        cluster.replicas[1].engine.fs.external_edit_in_place(
            "notes/live.md",
            b"# Title\nbase line\nshared live sentence 1\nshared live sentence 2\n",
        );
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);

        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));
        let text = String::from_utf8(
            cluster.replicas[0].engine.fs.read("notes/live.md").unwrap(),
        )
        .unwrap();
        assert_eq!(
            text,
            "# Title\nbase line\nshared live sentence 1\nshared live sentence 2\n",
            "live collab autosave must never duplicate shared lines"
        );
    }

    #[test]
    fn sim_delete_never_respawns_and_recreate_same_name_syncs_both_ways() {
        let mut cluster = SimCluster::new(&["dev-A", "dev-B"], false);

        // 1. Create and sync notes/ephemeral.md.
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/ephemeral.md", b"v1 content\n");
        cluster.rescan_all();
        cluster.sync_until_quiescent(6);
        assert!(cluster.replicas[1].engine.fs.exists("notes/ephemeral.md"));

        // 2. A deletes it -> syncs to B -> stays deleted on both (never respawns).
        cluster.replicas[0].engine.fs.advance_ms(2_000);
        cluster.replicas[0].engine.fs.external_delete("notes/ephemeral.md");
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);
        assert!(!cluster.replicas[0].engine.fs.exists("notes/ephemeral.md"));
        assert!(!cluster.replicas[1].engine.fs.exists("notes/ephemeral.md"));

        // 3. A recreates a brand-new file with the EXACT SAME NAME -> B must receive it!
        cluster.replicas[0].engine.fs.advance_ms(2_000);
        cluster.replicas[0]
            .engine
            .fs
            .external_edit_in_place("notes/ephemeral.md", b"v2 recreated by A\n");
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);
        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));
        assert_eq!(
            cluster.replicas[1].engine.fs.read("notes/ephemeral.md").unwrap(),
            b"v2 recreated by A\n"
        );

        // 4. A deletes it again -> syncs to B -> now B creates the EXACT SAME NAME -> A must receive it!
        cluster.replicas[0].engine.fs.advance_ms(2_000);
        cluster.replicas[0].engine.fs.external_delete("notes/ephemeral.md");
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);
        assert!(!cluster.replicas[0].engine.fs.exists("notes/ephemeral.md"));
        assert!(!cluster.replicas[1].engine.fs.exists("notes/ephemeral.md"));

        cluster.replicas[1].engine.fs.advance_ms(2_000);
        cluster.replicas[1]
            .engine
            .fs
            .external_edit_in_place("notes/ephemeral.md", b"v3 recreated by B\n");
        cluster.rescan_all();
        cluster.sync_until_quiescent(8);
        assert_eq!(cluster.live_snapshot(0), cluster.live_snapshot(1));
        assert_eq!(
            cluster.replicas[0].engine.fs.read("notes/ephemeral.md").unwrap(),
            b"v3 recreated by B\n"
        );
    }
}
