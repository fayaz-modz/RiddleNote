use super::*;
use super::tests_helpers::*;
use std::collections::HashMap;

// ---- version blob -------------------------------------------------------


#[test]
fn version_blob_roundtrip_and_compactness() {
    let tok0 = pack_token(1000, 0, "node0");
    let mut same: BTreeMap<i64, Token> = BTreeMap::new();
    for i in 0..20 {
        same.insert(i, tok0);
    }
    let blob = ver_encode(&same, 20);
    assert!(blob.len() <= 40, "shared-base blob too big: {}", blob.len());
    let (dec, del) = ver_decode(&blob, 20);
    assert_eq!(dec, same);
    assert_eq!(del, ZERO_TOKEN);
    let mut mixed = same.clone();
    mixed.insert(3, pack_token(2000, 5, "node1"));
    mixed.insert(-1, pack_token(3000, 0, "node2"));
    let (dec2, del2) = ver_decode(&ver_encode(&mixed, 20), 20);
    assert_eq!(dec2[&3], mixed[&3]);
    assert_eq!(del2, mixed[&-1]);
    assert_eq!(dec2[&0], tok0);
}

#[test]
fn token_ordering_is_canonical() {
    assert!(pack_token(100, 0, "a") < pack_token(101, 0, "a"));
    assert!(pack_token(100, 1, "a") > pack_token(100, 0, "z"));
    let x = pack_token(100, 0, "node-x");
    let y = pack_token(100, 0, "node-y");
    assert_ne!(x, y);
}

// ---- core merge ------------------------------------------------------------

#[test]
fn concurrent_different_columns_both_survive() {
    let dir = TestDir::new("diffcol");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let c_status = cid(&nodes[0], "tasks", "status");
    let c_prio = cid(&nodes[0], "tasks", "priority");
    let b = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_status, value: Value::Text("done".into()) }]).unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let b = nodes[1].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_prio, value: Value::Int(99) }]).unwrap();
    nodes[1].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(1);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let r = vis(n, "tasks", "t0").unwrap();
        assert_eq!(r.get("status"), Some(&Value::Text("done".into())));
        assert_eq!(r.get("priority"), Some(&Value::Int(99)));
    }
}

#[test]
fn same_column_concurrent_deterministic_winner() {
    let dir = TestDir::new("samecol");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let cs = cid(&nodes[0], "tasks", "status");
    let ba = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("from-a".into()) }]).unwrap();
    let bb = nodes[1].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("from-b".into()) }]).unwrap();
    let expected = if ba.ops[0].token() > bb.ops[0].token() { "from-a" } else { "from-b" };
    nodes[0].apply_bundle(ba).unwrap();
    nodes[1].apply_bundle(bb).unwrap();
    let mut rng = SimpleRng::new(2);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert_eq!(vis(n, "tasks", "t0").unwrap().get("status"), Some(&Value::Text(expected.into())));
    }
}

#[test]
fn out_of_order_older_does_not_overwrite_newer() {
    let dir = TestDir::new("ooo");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let cs = cid(&nodes[0], "tasks", "status");
    let base = now_ms() + 100_000;
    let newer = nodes[0].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("new".into()) }], Some(base + 10)).unwrap();
    let older = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("old".into()) }], Some(base)).unwrap();
    nodes[0].apply_bundle(newer).unwrap();
    nodes[0].apply_remote_ops(&older.ops).unwrap();
    assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("new".into())));
}

pub(super) fn insert_task(db: &mut Database, rid: &str, nat: i64, title: &str, amount: i64, proj: Option<i64>) -> String {
    let tt = tid(db, "tasks");
    let vals = vec![
        (cid(db, "tasks", "nat_id"), Value::Int(nat)),
        (cid(db, "tasks", "title"), Value::Text(title.into())),
        (cid(db, "tasks", "status"), Value::Text("open".into())),
        (cid(db, "tasks", "priority"), Value::Int(1)),
        (cid(db, "tasks", "amount"), Value::Int(amount)),
        (cid(db, "tasks", "project_ref"), match proj {
            Some(k) => Value::RefKey(Box::new(Value::Int(k))),
            None => Value::Null,
        }),
    ];
    let b = db.make_bundle(&[Action::Create { table_id: tt, row_id: rid.into(), values: vals }]).unwrap();
    db.apply_bundle(b).unwrap();
    rid.to_string()
}

#[test]
fn identical_rows_merge_visibly_not_destructively() {
    let dir = TestDir::new("identical");
    let mut nodes = seed_cluster(&dir, 2, None, true);
    insert_task(&mut nodes[0], "dup-a", 500, "dup", 1, Some(1));
    insert_task(&mut nodes[1], "dup-b", 500, "dup", 1, Some(1));
    let mut rng = SimpleRng::new(3);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let dump = n.canonical_dump(true).unwrap();
        let tt = tid(n, "tasks");
        assert!(dump[&tt].get("dup-a").is_some(), "survivor visible");
        assert!(dump[&tt].get("dup-b").is_none(), "duplicate hidden");
        let full = n.canonical_dump(false).unwrap();
        assert!(full[&tt].get("dup-b").is_some(), "duplicate retained in full state");
    }
}

#[test]
fn duplicate_natural_pk_different_content_both_visible() {
    let dir = TestDir::new("duppk");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    insert_task(&mut nodes[0], "x1", 700, "one", 1, None);
    insert_task(&mut nodes[1], "x2", 700, "two", 1, None);
    let mut rng = SimpleRng::new(4);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert!(vis(n, "tasks", "x1").is_some());
        assert!(vis(n, "tasks", "x2").is_some());
    }
}

#[test]
fn delete_vs_concurrent_edit_and_restore() {
    let dir = TestDir::new("delvsedit");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    nodes[0].set_deleted("tasks", "t1", true).unwrap();
    nodes[1].update_cells("tasks", "t1", &[("status".into(), Value::Text("edited-offline".into()))]).unwrap();
    let mut rng = SimpleRng::new(5);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert!(vis(n, "tasks", "t1").is_none());
    }
    nodes[0].set_deleted("tasks", "t1", false).unwrap();
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let r = vis(n, "tasks", "t1").unwrap();
        assert_eq!(r.get("status"), Some(&Value::Text("edited-offline".into())));
    }
}

#[test]
fn stale_delete_after_restore_and_normal_edit_stays_restored() {
    // Regression (lab bug #7): re-encoding a row's version blob for a
    // normal cell must preserve the __deleted token.
    let dir = TestDir::new("staledelete");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let base = now_ms() + 100_000;
    let tt = tid(&nodes[0], "tasks");
    let del = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: DELETED_COL.into(), value: Value::Bool(true) }], Some(base)).unwrap();
    let c_title = cid(&nodes[1], "tasks", "title");
    let normal = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_title, value: Value::Text("edited".into()) }], Some(base + 1)).unwrap();
    let restore = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: DELETED_COL.into(), value: Value::Bool(false) }], Some(base + 2)).unwrap();
    nodes[1].apply_bundle(del.clone()).unwrap();
    nodes[1].apply_bundle(normal.clone()).unwrap();
    nodes[1].apply_bundle(restore.clone()).unwrap();
    // poison delivery order to node 0
    nodes[0].apply_remote_ops(&restore.ops).unwrap();
    nodes[0].apply_remote_ops(&normal.ops).unwrap();
    nodes[0].apply_remote_ops(&del.ops).unwrap();
    let r = vis(&nodes[0], "tasks", "t0").expect("row restored");
    assert_eq!(r.get("title"), Some(&Value::Text("edited".into())));
}

#[test]
fn torn_bundle_invisible_until_complete() {
    let dir = TestDir::new("torn");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let mk = |db: &Database, rid: &str, nat: i64, title: &str| Action::Create {
        table_id: tt.clone(), row_id: rid.into(),
        values: vec![
            (cid(db, "tasks", "nat_id"), Value::Int(nat)),
            (cid(db, "tasks", "title"), Value::Text(title.into())),
        ],
    };
    let a1 = mk(&nodes[0], "atomic1", 900, "A");
    let a2 = mk(&nodes[0], "atomic2", 901, "B");
    let bundle = nodes[0].make_bundle(&[a1, a2]).unwrap();
    nodes[1].apply_remote_ops(&bundle.ops[..2]).unwrap();
    assert!(vis(&nodes[1], "tasks", "atomic1").is_none());
    assert!(vis(&nodes[1], "tasks", "atomic2").is_none());
    nodes[1].apply_remote_ops(&bundle.ops[2..]).unwrap();
    assert!(vis(&nodes[1], "tasks", "atomic1").is_some());
    assert!(vis(&nodes[1], "tasks", "atomic2").is_some());
}

#[test]
fn idempotent_redelivery() {
    let dir = TestDir::new("idem");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    nodes[0].update_cells("tasks", "t0", &[("status".into(), Value::Text("x".into()))]).unwrap();
    let ops = nodes[0].export_delta(&nodes[1].frontier().unwrap()).unwrap();
    let ops = match ops { DeltaExport::Ops(o) => o, _ => panic!("expected ops") };
    for _ in 0..3 {
        nodes[1].apply_remote_ops(&ops).unwrap();
    }
    let h1 = nodes[1].dump_hash(true).unwrap();
    nodes[1].apply_remote_ops(&ops).unwrap();
    assert_eq!(nodes[1].dump_hash(true).unwrap(), h1);
}

// ---- ACID ------------------------------------------------------------------

#[test]
fn failed_bundle_rolls_back_atomically() {
    let dir = TestDir::new("rollback");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let cs = cid(&nodes[0], "tasks", "status");
    let bundle = nodes[0].make_bundle(&[
        Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
        Action::Set { table_id: tt.clone(), row_id: "t1".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
        Action::Set { table_id: tt.clone(), row_id: "t2".into(), column_id: cs.clone(), value: Value::Text("boom".into()) },
    ]).unwrap();
    let before_hash = nodes[0].dump_hash(true).unwrap();
    let before_delta = nodes[0].delta_count().unwrap();
    nodes[0].fail_after = Some(1);
    assert!(nodes[0].apply_bundle(bundle.clone()).is_err());
    nodes[0].fail_after = None;
    assert_eq!(nodes[0].dump_hash(true).unwrap(), before_hash);
    assert_eq!(nodes[0].delta_count().unwrap(), before_delta);
    nodes[0].apply_bundle(bundle).unwrap();
    assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("boom".into())));
}

#[test]
fn wal_reader_sees_snapshot_during_write_txn() {
    let dir = TestDir::new("wal");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let dt = phys_table_name(&tt);
    let raw = Connection::open(&nodes[0].path).unwrap();
    let count = |c: &Connection| -> i64 {
        c.query_row(&format!("SELECT COUNT(*) FROM {}", qident(&dt)), [], |r| r.get(0)).unwrap()
    };
    let before = count(&raw);
    nodes[0].conn.execute("BEGIN IMMEDIATE", []).unwrap();
    nodes[0].conn.execute(
        &format!("INSERT INTO {}(row_id,_deleted,_rn_ver) VALUES('wal-probe',0,x'')", qident(&dt)), []).unwrap();
    let during = count(&raw);
    nodes[0].conn.execute("ROLLBACK", []).unwrap();
    let after = count(&raw);
    assert_eq!(before, during);
    assert_eq!(before, after);
}

// ---- FK ------------------------------------------------------------------------

#[test]
fn fk_dangling_then_parent_arrives_links() {
    let dir = TestDir::new("fkdangle");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    insert_task(&mut nodes[0], "orphan", 300, "o", 1, Some(4242));
    nodes[1].insert_row("projects", &[("nat_id".into(), Value::Int(4242)), ("name".into(), Value::Text("Future".into()))]).unwrap();
    // give the future project the deterministic row id other node expects
    // (insert_row mints random ids; instead rename: check via dump helper)
    let mut rng = SimpleRng::new(6);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let u = dump_ref_uuid(n, "tasks", "orphan", "project_ref");
        assert!(u.is_some(), "dangling ref linked after parent arrived");
    }
}

#[test]
fn fk_duplicate_parent_picks_lowest_pseudo_key() {
    let dir = TestDir::new("fkdup");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let pt = tid(&nodes[0], "projects");
    let mk = |db: &mut Database, rid: &str, name: &str| {
        let b = db.make_bundle(&[Action::Create { table_id: pt.clone(), row_id: rid.into(),
            values: vec![(cid(db, "projects", "nat_id"), Value::Int(77)),
                         (cid(db, "projects", "name"), Value::Text(name.into()))] }]).unwrap();
        db.apply_bundle(b).unwrap();
    };
    mk(&mut nodes[0], "pz", "Z");
    mk(&mut nodes[1], "pa", "A");
    insert_task(&mut nodes[0], "child", 301, "c", 1, Some(77));
    let mut rng = SimpleRng::new(7);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert_eq!(dump_ref_uuid(n, "tasks", "child", "project_ref").as_deref(), Some("pa"));
    }
}

#[test]
fn fk_link_stable_after_parent_natural_key_edit() {
    let dir = TestDir::new("fkedit");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    nodes[0].update_cells("projects", "p0", &[("nat_id".into(), Value::Int(111))]).unwrap();
    let mut rng = SimpleRng::new(8);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert_eq!(dump_ref_uuid(n, "tasks", "t0", "project_ref").as_deref(), Some("p0"));
    }
}

// ---- schema ----------------------------------------------------------------------

#[test]
fn add_column_on_two_nodes_offline_both_survive() {
    let dir = TestDir::new("addcol");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let (b, _) = nodes[0].add_column("tasks", &ColumnSpec { name: "due".into(), kind: "text".into(), target_table: None, target_column: None }).unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let (b, _) = nodes[1].add_column("tasks", &ColumnSpec { name: "reviewer".into(), kind: "text".into(), target_table: None, target_column: None }).unwrap();
    nodes[1].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(9);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
        assert!(cols.contains(&"due".to_string()));
        assert!(cols.contains(&"reviewer".to_string()));
    }
    nodes[0].update_cells("tasks", "t0", &[("due".into(), Value::Text("2025-06-01".into()))]).unwrap();
    nodes[1].update_cells("tasks", "t0", &[("reviewer".into(), Value::Text("sam".into()))]).unwrap();
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let r = vis(n, "tasks", "t0").unwrap();
        assert_eq!(r.get("due"), Some(&Value::Text("2025-06-01".into())));
        assert_eq!(r.get("reviewer"), Some(&Value::Text("sam".into())));
    }
}

#[test]
fn add_same_name_column_concurrently_both_kept() {
    let dir = TestDir::new("samename");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let spec = || ColumnSpec { name: "tagx".into(), kind: "text".into(), target_table: None, target_column: None };
    let (b, _) = nodes[0].add_column("tasks", &spec()).unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let (b, _) = nodes[1].add_column("tasks", &spec()).unwrap();
    nodes[1].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(10);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let count = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped && c.name == "tagx").count();
        assert_eq!(count, 2);
    }
}

#[test]
fn rename_column_concurrent_deterministic_by_ordinal() {
    let dir = TestDir::new("rename");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let ba = nodes[0].rename_column("tasks", "status", "state").unwrap();
    let bb = nodes[1].rename_column("tasks", "status", "phase").unwrap();
    let expected = if ba.ops[0].token() > bb.ops[0].token() { "state" } else { "phase" };
    // rename bundles already carry new_name from the builder call above
    nodes[0].apply_bundle(ba).unwrap();
    nodes[1].apply_bundle(bb).unwrap();
    let mut rng = SimpleRng::new(11);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
        assert!(cols.contains(&expected.to_string()), "expected {expected} in {cols:?}");
    }
}

#[test]
fn drop_column_hides_data_other_columns_intact() {
    let dir = TestDir::new("dropcol");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let b = nodes[0].drop_column("tasks", "amount").unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(12);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let cols: Vec<String> = n.columns(&tid(n, "tasks")).unwrap().iter().filter(|c| !c.dropped).map(|c| c.name.clone()).collect();
        assert!(!cols.contains(&"amount".to_string()));
        let r = vis(n, "tasks", "t0").unwrap();
        assert_eq!(r.get("title"), Some(&Value::Text("T0".into())));
        assert!(!r.contains_key("amount"));
    }
}

#[test]
fn set_column_indexed_syncs_and_creates_indexes() {
    let dir = TestDir::new("colidx");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let b = nodes[0].set_column_indexed("tasks", "title", true).unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(21);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let col = n.columns(&tid(n, "tasks")).unwrap().into_iter()
            .find(|c| c.name == "title").unwrap();
        assert!(col.indexed);
        let idx_name = format!("idx_{}_{}", tid(n, "tasks"), col.ordinal);
        let cnt: i64 = n.conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
            params![idx_name], |r| r.get(0)).unwrap();
        assert_eq!(cnt, 1);
    }
    // Toggling off drops the physical index again.
    let b = nodes[0].set_column_indexed("tasks", "title", false).unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let col = nodes[0].columns(&tid(&nodes[0], "tasks")).unwrap().into_iter()
        .find(|c| c.name == "title").unwrap();
    assert!(!col.indexed);
    let idx_name = format!("idx_{}_{}", tid(&nodes[0], "tasks"), col.ordinal);
    let cnt: i64 = nodes[0].conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
        params![idx_name], |r| r.get(0)).unwrap();
    assert_eq!(cnt, 0);
}

#[test]
fn add_new_table_via_schema_op_syncs() {
    let dir = TestDir::new("newtable");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let (b, _, _) = nodes[0].add_table("extra", &[
        ColumnSpec { name: "label".into(), kind: "text".into(), target_table: None, target_column: None }], "none").unwrap();
    nodes[0].apply_bundle(b).unwrap();
    let mut rng = SimpleRng::new(13);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert!(nodes[1].resolve_table("extra").is_ok());
    nodes[0].insert_row("extra", &[("label".into(), Value::Text("hi".into()))]).unwrap();
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert_eq!(nodes[1].visible_rows_named("extra").unwrap().len(), 1);
}

// ---- ledger / clock skew --------------------------------------------------------------

#[test]
fn ledger_rows_converge() {
    let dir = TestDir::new("ledger");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    nodes[0].insert_row("ledger", &[
        ("task_nat".into(), Value::Int(100)), ("delta".into(), Value::Int(5)), ("note".into(), Value::Text("in".into()))]).unwrap();
    nodes[1].insert_row("ledger", &[
        ("task_nat".into(), Value::Int(100)), ("delta".into(), Value::Int(-2)), ("note".into(), Value::Text("out".into()))]).unwrap();
    let mut rng = SimpleRng::new(14);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        let total: i64 = n.visible_rows_named("ledger").unwrap().values()
            .filter_map(|r| r.get("delta")).map(|v| match v { Value::Int(i) => *i, _ => 0 }).sum();
        assert_eq!(total, 3);
    }
}

#[test]
fn clock_skew_fast_clock_wins_same_cell() {
    let dir = TestDir::new("skew");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let tt = tid(&nodes[0], "tasks");
    let cs = cid(&nodes[0], "tasks", "status");
    let now = now_ms();
    let fast = nodes[0].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("fast".into()) }], Some(now + 10_000_000)).unwrap();
    let slow = nodes[1].make_bundle_phys(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: cs.clone(), value: Value::Text("slow".into()) }], Some(now)).unwrap();
    nodes[0].apply_bundle(fast).unwrap();
    nodes[1].apply_bundle(slow).unwrap();
    let mut rng = SimpleRng::new(15);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    for n in &nodes {
        assert_eq!(vis(n, "tasks", "t0").unwrap().get("status"), Some(&Value::Text("fast".into())));
    }
}

// ---- chaos ---------------------------------------------------------------------------

pub(super) fn random_actions(db: &Database, rng: &mut SimpleRng, counters: &mut HashMap<String, i64>, n: usize) -> Vec<Action> {
    let mut acts = Vec::new();
    for _ in 0..n {
        let table = ["projects", "tasks", "ledger"][rng.range(3)];
        let roll = rng.next_u64() % 100;
        let visible = db.visible_rows_named(table).unwrap();
        if roll < 30 || visible.is_empty() {
            let c = counters.entry(db.node_id.clone()).or_insert(0);
            *c += 1;
            let rid = format!("{}-r{}", db.node_id, *c);
            let tt = tid(db, table);
            let values: Vec<(String, Value)> = match table {
                "projects" => vec![
                    (cid(db, table, "nat_id"), Value::Int(rng.range(9999) as i64 + 1)),
                    (cid(db, table, "name"), Value::Text(format!("P{rid}")))],
                "tasks" => vec![
                    (cid(db, table, "nat_id"), Value::Int(rng.range(99999) as i64 + 100)),
                    (cid(db, table, "title"), Value::Text(format!("T{rid}"))),
                    (cid(db, table, "status"), Value::Text(["open", "done", "wip"][rng.range(3)].into())),
                    (cid(db, table, "priority"), Value::Int(rng.range(10) as i64)),
                    (cid(db, table, "amount"), Value::Int(rng.range(500) as i64)),
                    (cid(db, table, "project_ref"), Value::RefKey(Box::new(Value::Int([1, 2, 3, 424242][rng.range(4)]))))],
                _ => vec![
                    (cid(db, table, "task_nat"), Value::Int(rng.range(99999) as i64 + 100)),
                    (cid(db, table, "delta"), Value::Int(rng.range(101) as i64 - 50)),
                    (cid(db, table, "note"), Value::Text(format!("L{rid}")))],
            };
            acts.push(Action::Create { table_id: tt, row_id: rid, values });
        } else if roll < 80 {
            let ids: Vec<String> = visible.keys().cloned().collect();
            let rid = ids[rng.range(ids.len())].clone();
            let tt = tid(db, table);
            let (col, val): (&str, Value) = match table {
                "tasks" => match rng.range(4) {
                    0 => ("status", Value::Text(["open", "done", "wip", "blocked"][rng.range(4)].into())),
                    1 => ("priority", Value::Int(rng.range(10) as i64)),
                    2 => ("amount", Value::Int(rng.range(500) as i64)),
                    _ => ("title", Value::Text(format!("U{rid}-{}", rng.range(1000)))),
                },
                "projects" => ("name", Value::Text(format!("U{rid}-{}", rng.range(1000)))),
                _ => ("note", Value::Text(format!("U{rid}"))),
            };
            acts.push(Action::Set { table_id: tt, row_id: rid, column_id: cid(db, table, col), value: val });
        } else if roll < 88 {
            let ids: Vec<String> = visible.keys().cloned().collect();
            let rid = ids[rng.range(ids.len())].clone();
            acts.push(Action::Set { table_id: tid(db, table), row_id: rid, column_id: DELETED_COL.into(), value: Value::Bool(true) });
        } else {
            let raw = db.raw_rows(&tid(db, table)).unwrap();
            let deleted: Vec<String> = raw.iter().filter(|(_, r)| r.deleted).map(|(id, _)| id.clone()).collect();
            if !deleted.is_empty() {
                let rid = deleted[rng.range(deleted.len())].clone();
                acts.push(Action::Set { table_id: tid(db, table), row_id: rid, column_id: DELETED_COL.into(), value: Value::Bool(false) });
            }
        }
    }
    acts
}

fn chaos(dir: &TestDir, heal: &str, seed: u64, node_count: usize, cap: Option<usize>) {
    let mut rng = SimpleRng::new(seed);
    let mut nodes = seed_cluster(dir, node_count, cap, false);
    let mut counters: HashMap<String, i64> = HashMap::new();
    for _round in 0..3 {
        for ni in 0..nodes.len() {
            for _ in 0..20 {
                let nact = 1 + rng.range(3);
                let acts = random_actions(&nodes[ni], &mut rng, &mut counters, nact);
                if !acts.is_empty() {
                    let b = nodes[ni].make_bundle(&acts).unwrap();
                    nodes[ni].apply_bundle(b).unwrap();
                }
            }
        }
        match heal {
            "all-at-once" => { let e = mesh_edges(nodes.len()); gossip(&mut nodes, &e, &mut rng) }
            "one-by-one" => {
                for i in 0..nodes.len() {
                    for j in i + 1..nodes.len() {
                        gossip_pair(&mut nodes, i, j, &mut rng);
                    }
                }
                let e = mesh_edges(nodes.len());
                gossip(&mut nodes, &e, &mut rng);
            }
            _ => { // chain cycle
                let mut edges: Vec<(usize, usize)> = (0..nodes.len() - 1).map(|i| (i, i + 1)).collect();
                edges.push((0, nodes.len() - 1));
                gossip(&mut nodes, &edges, &mut rng);
            }
        }
        assert_converged(&nodes);
    }
}

#[test]
fn chaos_all_at_once() {
    let dir = TestDir::new("chaos-all");
    chaos(&dir, "all-at-once", 7, 5, None);
}

#[test]
fn chaos_one_by_one() {
    let dir = TestDir::new("chaos-one");
    chaos(&dir, "one-by-one", 7, 5, None);
}

#[test]
fn chaos_chain() {
    let dir = TestDir::new("chaos-chain");
    chaos(&dir, "chain", 7, 5, None);
}

#[test]
fn chaos_with_delta_pruning() {
    let dir = TestDir::new("chaos-prune");
    chaos(&dir, "one-by-one", 11, 4, Some(30));
}

#[test]
fn complex_relations_after_chaos() {
    let dir = TestDir::new("chaos-rel");
    let mut rng = SimpleRng::new(3);
    let mut nodes = seed_cluster(&dir, 4, None, false);
    let mut counters: HashMap<String, i64> = HashMap::new();
    for ni in 0..nodes.len() {
        for _ in 0..30 {
            let nact = 1 + rng.range(3);
            let acts = random_actions(&nodes[ni], &mut rng, &mut counters, nact);
            if !acts.is_empty() {
                let b = nodes[ni].make_bundle(&acts).unwrap();
                nodes[ni].apply_bundle(b).unwrap();
            }
        }
    }
    { let e = mesh_edges(nodes.len()); gossip(&mut nodes, &e, &mut rng); }
    assert_converged(&nodes);
    let dump = nodes[0].canonical_dump(true).unwrap();
    let full = nodes[0].canonical_dump(false).unwrap();
    let tt = tid(&nodes[0], "tasks");
    let pt = tid(&nodes[0], "projects");
    let cref = cid(&nodes[0], "tasks", "project_ref");
    if let Some(tasks) = dump[&tt].as_object() {
        for (rid, entry) in tasks {
            let r = &entry["values"][&cref];
            if let Some(u) = r["uuid"].as_str() {
                if r["broken"].as_bool().unwrap_or(false) {
                    assert!(full[&pt].get(u).is_some(), "task {rid} broken hint parent missing from full state");
                } else {
                    assert!(dump[&pt].get(u).is_some(), "task {rid} resolved to missing project");
                }
            }
        }
    }
}

