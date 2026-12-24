use super::*;
use rusqlite::params;
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) struct TestDir(pub PathBuf);
impl TestDir {
    pub fn new(tag: &str) -> TestDir {
        let p = std::env::temp_dir().join(format!("rn-db-test-{}-{}-{}", tag, std::process::id(), new_id()));
        std::fs::create_dir_all(&p).unwrap();
        TestDir(p)
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(super) struct SimpleRng(u64);
impl SimpleRng {
    pub fn new(seed: u64) -> SimpleRng {
        SimpleRng(seed ^ 0x9E3779B97F4A7C15)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    pub fn range(&mut self, n: usize) -> usize {
        (self.next_u64() % (n as u64)) as usize
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.range(i + 1);
            v.swap(i, j);
        }
    }
}
pub(super) fn make_db(dir: &TestDir, file: &str, node: &str, cap: Option<usize>) -> Database {
    Database::create_with(dir.path(file), node, cap, "NORMAL").unwrap()
}

pub(super) fn clone_db(src: &Database, dir: &TestDir, file: &str, new_node: &str) -> Database {
    src.checkpoint().unwrap();
    std::fs::copy(&src.path, dir.path(file)).unwrap();
    let mut db = Database::open_with(dir.path(file), new_node, src.delta_cap, "NORMAL").unwrap();
    db.conn.execute(
        "UPDATE _rn_local_state SET node_id=?1,next_seq=1,last_phys=0,last_logical=0 WHERE id=1",
        params![new_node]).unwrap();
    db.reload_local_state().unwrap();
    let fr = db.frontier().unwrap();
    db.set_member_ack(new_node, &fr, false).unwrap();
    db.set_member_ack(&src.node_id, &fr, false).unwrap();
    db
}

pub(super) fn tid(db: &Database, table: &str) -> String {
    db.resolve_table(table).unwrap().table_id
}
pub(super) fn cid(db: &Database, table: &str, col: &str) -> String {
    db.resolve_column(&tid(db, table), col).unwrap().column_id
}

pub(super) fn seed_cluster(dir: &TestDir, count: usize, cap: Option<usize>, dedup_exact: bool) -> Vec<Database> {
    let mut n0 = make_db(dir, "n0.db", "n0", cap);
    let (b, _, _) = n0.add_table("projects", &[
        ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
    ], "none").unwrap();
    n0.apply_bundle(b).unwrap();
    let (b, _, _) = n0.add_table("tasks", &[
        ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "title".into(), kind: "text".into(), target_table: None, target_column: None },
        ColumnSpec { name: "status".into(), kind: "text".into(), target_table: None, target_column: None },
        ColumnSpec { name: "priority".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "project_ref".into(), kind: "ref".into(),
                     target_table: Some("projects".into()), target_column: Some("nat_id".into()) },
    ], if dedup_exact { "exact" } else { "none" }).unwrap();
    n0.apply_bundle(b).unwrap();
    let (b, _, _) = n0.add_table("ledger", &[
        ColumnSpec { name: "task_nat".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "delta".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "note".into(), kind: "text".into(), target_table: None, target_column: None },
    ], "none").unwrap();
    n0.apply_bundle(b).unwrap();

    let pt = tid(&n0, "projects");
    let p_nat = cid(&n0, "projects", "nat_id");
    let p_name = cid(&n0, "projects", "name");
    let acts: Vec<Action> = (0..3).map(|i| Action::Create {
        table_id: pt.clone(), row_id: format!("p{i}"),
        values: vec![(p_nat.clone(), Value::Int(i + 1)), (p_name.clone(), Value::Text(format!("P{i}")))],
    }).collect();
    let b = n0.make_bundle(&acts).unwrap();
    n0.apply_bundle(b).unwrap();

    let tt = tid(&n0, "tasks");
    let cols = ["nat_id", "title", "status", "priority", "amount", "project_ref"]
        .map(|c| cid(&n0, "tasks", c));
    let acts: Vec<Action> = (0..6).map(|i| Action::Create {
        table_id: tt.clone(), row_id: format!("t{i}"),
        values: vec![
            (cols[0].clone(), Value::Int(100 + i)),
            (cols[1].clone(), Value::Text(format!("T{i}"))),
            (cols[2].clone(), Value::Text("open".into())),
            (cols[3].clone(), Value::Int(i)),
            (cols[4].clone(), Value::Int(10 * i)),
            (cols[5].clone(), Value::RefKey(Box::new(Value::Int(i % 3 + 1)))),
        ],
    }).collect();
    let b = n0.make_bundle(&acts).unwrap();
    n0.apply_bundle(b).unwrap();

    let mut nodes = vec![n0];
    for k in 1..count {
        let src_path_node = nodes[0].node_id.clone();
        let _ = src_path_node;
        nodes.push(clone_db(&nodes[0], dir, &format!("n{k}.db"), &format!("n{k}")));
    }
    nodes
}

pub(super) fn vis(db: &Database, table: &str, rid: &str) -> Option<BTreeMap<String, Value>> {
    db.visible_rows_named(table).unwrap().get(rid).cloned()
}

pub(super) fn assert_converged(nodes: &[Database]) {
    let hashes: std::collections::HashSet<String> = nodes.iter().map(|n| n.dump_hash(true).unwrap()).collect();
    assert!(hashes.len() <= 1, "visible dumps diverged: {hashes:?}");
    let full: std::collections::HashSet<String> = nodes.iter().map(|n| n.dump_hash(false).unwrap()).collect();
    assert!(full.len() <= 1, "full dumps diverged: {full:?}");
}

pub(super) fn sync_dir(src: &mut Database, dst: &mut Database, rng: &mut SimpleRng, shuffle: bool, duplicate: bool) {
    let peer_vec = dst.frontier().unwrap();
    match src.export_delta(&peer_vec).unwrap() {
        DeltaExport::Ops(ops) => {
            let mut by_bundle: BTreeMap<String, Vec<Op>> = BTreeMap::new();
            for op in ops {
                by_bundle.entry(op.bundle.clone()).or_default().push(op);
            }
            let mut bundles: Vec<Vec<Op>> = by_bundle.into_values().collect();
            if shuffle {
                rng.shuffle(&mut bundles);
                for b in &mut bundles {
                    rng.shuffle(b);
                }
            }
            for (i, bops) in bundles.iter().enumerate() {
                dst.apply_remote_ops(bops).unwrap();
                if duplicate && i == 0 {
                    dst.apply_remote_ops(bops).unwrap();
                }
            }
        }
        DeltaExport::ChangedRows { from, .. } => {
            dst.pull_changed_rows_from(src, &from).unwrap();
        }
        DeltaExport::SnapshotRequired => {
            dst.pull_snapshot_from(src, 512, None, None).unwrap();
        }
    }
    let f = dst.frontier().unwrap();
    dst.set_member_ack(&src.node_id.clone(), &f, false).unwrap();
    let f2 = src.frontier().unwrap();
    src.set_member_ack(&dst.node_id.clone(), &f2, false).unwrap();
}

pub(super) fn sync_pair_idx(nodes: &mut Vec<Database>, i: usize, j: usize, rng: &mut SimpleRng,
                 shuffle: bool, duplicate: bool) {
    assert!(i < j);
    let (left, right) = nodes.split_at_mut(j);
    sync_dir(&mut left[i], &mut right[0], rng, shuffle, duplicate);
    // second direction needs the other split
    let (left2, right2) = nodes.split_at_mut(j);
    sync_dir(&mut right2[0], &mut left2[i], rng, shuffle, duplicate);
}

pub(super) fn pair_converged(a: &Database, b: &Database) -> bool {
    a.dump_hash(true).unwrap() == b.dump_hash(true).unwrap()
        && a.frontier().unwrap() == b.frontier().unwrap()
}

pub(super) fn gossip_pair(nodes: &mut Vec<Database>, i: usize, j: usize, rng: &mut SimpleRng) {
    for _ in 0..30 {
        sync_pair_idx(nodes, i, j, rng, true, true);
        if pair_converged(&nodes[i], &nodes[j]) {
            return;
        }
    }
}

pub(super) fn gossip(nodes: &mut Vec<Database>, edges: &[(usize, usize)], rng: &mut SimpleRng) {
    for _round in 0..30 {
        let mut order: Vec<(usize, usize)> = edges.to_vec();
        rng.shuffle(&mut order);
        for (i, j) in order {
            sync_pair_idx(nodes, i, j, rng, true, true);
        }
        let h0 = nodes[0].dump_hash(true).unwrap();
        let f0 = nodes[0].frontier().unwrap();
        if nodes.iter().all(|n| n.dump_hash(true).unwrap() == h0 && n.frontier().unwrap() == f0) {
            return;
        }
    }
}

pub(super) fn mesh_edges(n: usize) -> Vec<(usize, usize)> {
    let mut e = Vec::new();
    for i in 0..n {
        for j in i + 1..n {
            e.push((i, j));
        }
    }
    e
}

pub(super) fn dump_ref_uuid(db: &Database, table: &str, row: &str, col: &str) -> Option<String> {
    let dump = db.canonical_dump(true).unwrap();
    let t = tid(db, table);
    let c = cid(db, table, col);
    dump[&t][row]["values"][&c]["uuid"].as_str().map(|s| s.to_string())
}

