use super::*;
use super::tests_crdt::{insert_task, random_actions};
use super::tests_helpers::*;
use std::collections::HashMap;

// ---- snapshot / pruning / GC ----------------------------------------------------


fn bulk_big(db: &mut Database, rows: usize) {
    let (b, _, _) = db.add_table("big", &[
        ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
        ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
    ], "none").unwrap();
    db.apply_bundle(b).unwrap();
    let tt = tid(db, "big");
    let c_nat = cid(db, "big", "nat_id");
    let c_name = cid(db, "big", "name");
    let c_amt = cid(db, "big", "amount");
    let mut i = 0;
    while i < rows {
        let mut acts = Vec::new();
        for _ in 0..100 {
            if i >= rows { break; }
            acts.push(Action::Create { table_id: tt.clone(), row_id: format!("r{i:05}"),
                values: vec![(c_nat.clone(), Value::Int(i as i64)),
                             (c_name.clone(), Value::Text(format!("name{i}"))),
                             (c_amt.clone(), Value::Int((i * 3) as i64))] });
            i += 1;
        }
        let b = db.make_bundle(&acts).unwrap();
        db.apply_bundle(b).unwrap();
    }
}

#[test]
fn snapshot_pull_crash_resumes() {
    let dir = TestDir::new("snapcrash");
    let mut src = make_db(&dir, "src.db", "src", None);
    bulk_big(&mut src, 3000);
    let mut dst = make_db(&dir, "dst.db", "dst", None);
    let r = dst.pull_snapshot_from(&src, 512, None, Some(2));
    assert!(r.is_err());
    let st = dst.pull_snapshot_from(&src, 512, None, None).unwrap();
    assert!(st.rows > 0);
    assert_eq!(dst.visible_rows_named("big").unwrap().len(), 3000);
    assert_eq!(dst.dump_hash(true).unwrap(), src.dump_hash(true).unwrap());
}

#[test]
fn delta_pruning_frontier_and_targeted_heal() {
    let dir = TestDir::new("prune");
    let mut nodes = seed_cluster(&dir, 2, Some(25), false);
    let tt = tid(&nodes[0], "tasks");
    let c_amt = cid(&nodes[0], "tasks", "amount");
    for i in 0..80 {
        let b = nodes[0].make_bundle(&[Action::Set { table_id: tt.clone(), row_id: "t0".into(), column_id: c_amt.clone(), value: Value::Int(i) }]).unwrap();
        nodes[0].apply_bundle(b).unwrap();
    }
    assert!(nodes[0].delta_count().unwrap() <= 50, "delta {} > cap slack", nodes[0].delta_count().unwrap());
    assert!(nodes[0].frontier().unwrap().get("n0").copied().unwrap_or(0) > 80);
    let mut rng = SimpleRng::new(21);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert_converged(&nodes);
}

#[test]
fn far_behind_peer_heals_divergent_edit_preserved() {
    let dir = TestDir::new("farbehind");
    let mut nodes = seed_cluster(&dir, 2, Some(40), false);
    nodes[1].update_cells("tasks", "t0", &[("priority".into(), Value::Int(77))]).unwrap();
    insert_task(&mut nodes[1], "dst-only", 606, "mine", 1, None);
    let mut rng = SimpleRng::new(5);
    let mut counters: HashMap<String, i64> = HashMap::new();
    for _ in 0..120 {
        let acts = random_actions(&nodes[0], &mut rng, &mut counters, 1);
        if !acts.is_empty() {
            let b = nodes[0].make_bundle(&acts).unwrap();
            nodes[0].apply_bundle(b).unwrap();
        }
    }
    let exp = nodes[0].export_delta(&nodes[1].frontier().unwrap()).unwrap();
    assert!(matches!(exp, DeltaExport::ChangedRows { .. } | DeltaExport::SnapshotRequired),
            "expected fallback transfer, got ops");
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert_converged(&nodes);
    for n in &nodes {
        assert_eq!(vis(n, "tasks", "t0").unwrap().get("priority"), Some(&Value::Int(77)));
        assert!(vis(n, "tasks", "dst-only").is_some());
    }
}

#[test]
fn state_chunk_keyset_pagination() {
    let dir = TestDir::new("keyset");
    let mut src = make_db(&dir, "src.db", "src", None);
    bulk_big(&mut src, 2500);
    let big_id = tid(&src, "big");
    let mut seen: Vec<String> = Vec::new();
    let mut after = String::new();
    loop {
        let rows = src.export_state_chunk(&big_id, &after, 700).unwrap();
        if rows.is_empty() { break; }
        for r in &rows { seen.push(r.row_id.clone()); }
        after = rows.last().unwrap().row_id.clone();
    }
    assert_eq!(seen.len(), 2500);
    let mut sorted = seen.clone();
    sorted.sort();
    assert_eq!(seen, sorted);
    let uniq: std::collections::HashSet<String> = seen.iter().cloned().collect();
    assert_eq!(uniq.len(), 2500);
}

fn refresh_acks(nodes: &[Database]) {
    let frontiers: Vec<BTreeMap<String, i64>> = nodes.iter().map(|n| n.frontier().unwrap()).collect();
    let ids: Vec<String> = nodes.iter().map(|n| n.node_id.clone()).collect();
    for n in nodes {
        for (id, f) in ids.iter().zip(frontiers.iter()) {
            n.set_member_ack(id, f, false).unwrap();
        }
    }
}

#[test]
fn tombstone_gc_blocked_until_all_members_ack() {
    let dir = TestDir::new("tombgc");
    let mut nodes = seed_cluster(&dir, 3, None, false);
    refresh_acks(&nodes);
    nodes[0].set_deleted("tasks", "t0", true).unwrap();
    let mut rng = SimpleRng::new(31);
    gossip_pair(&mut nodes, 0, 1, &mut rng); // node 2 has not acked
    refresh_acks(&nodes);
    // node2's ack is its own pre-delete frontier (stale re: the delete)
    let stale = nodes[2].frontier().unwrap();
    nodes[0].set_member_ack("n2", &stale, false).unwrap();
    nodes[1].set_member_ack("n2", &stale, false).unwrap();
    assert_eq!(nodes[0].gc_tombstones().unwrap(), 0);
    gossip(&mut nodes, &mesh_edges(3), &mut rng);
    refresh_acks(&nodes);
    assert_eq!(nodes[0].gc_tombstones().unwrap(), 1);
    let full = nodes[0].canonical_dump(false).unwrap();
    let tt = tid(&nodes[0], "tasks");
    assert!(full[&tt].get("t0").is_none());
}

#[test]
fn tombstone_gc_unblocked_after_member_retired() {
    let dir = TestDir::new("tombretire");
    let mut nodes = seed_cluster(&dir, 3, None, false);
    nodes[0].set_deleted("tasks", "t0", true).unwrap();
    let mut rng = SimpleRng::new(32);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    let f = nodes[0].frontier().unwrap();
    nodes[0].set_member_ack("n2", &f, true).unwrap();
    nodes[0].set_member_ack("n1", &f, false).unwrap();
    assert_eq!(nodes[0].gc_tombstones().unwrap(), 1);
}

#[test]
fn bulk_storage_per_row_bounded() {
    let dir = TestDir::new("storage");
    let mut db = make_db(&dir, "big.db", "n0", None);
    let (b, _, _) = db.add_table("big", &[
        ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "name".into(), kind: "text".into(), target_table: None, target_column: None },
        ColumnSpec { name: "cat".into(), kind: "text".into(), target_table: None, target_column: None },
        ColumnSpec { name: "amount".into(), kind: "int".into(), target_table: None, target_column: None },
        ColumnSpec { name: "note".into(), kind: "text".into(), target_table: None, target_column: None },
    ], "none").unwrap();
    db.apply_bundle(b).unwrap();
    let tt = tid(&db, "big");
    // Load as genesis state via state import (no delta history), the
    // same baseline a snapshot bootstrap produces.
    let genesis_tok = pack_token(1, 0, "genesis");
    let col_ids: Vec<String> = ["nat_id", "name", "cat", "amount", "note"].map(|c| cid(&db, "big", c)).to_vec();
    let token_map: BTreeMap<String, Token> = col_ids.iter().map(|c| (c.clone(), genesis_tok)).collect();
    let mut i = 0usize;
    while i < 4000 {
        let mut rows = Vec::new();
        for _ in 0..512 {
            if i >= 4000 { break; }
            let mut values = BTreeMap::new();
            values.insert(col_ids[0].clone(), Value::Int(i as i64));
            values.insert(col_ids[1].clone(), Value::Text(format!("name{i}")));
            values.insert(col_ids[2].clone(), Value::Text(format!("cat-{}", i % 50)));
            values.insert(col_ids[3].clone(), Value::Int((i * 7) as i64));
            values.insert(col_ids[4].clone(), Value::Text(format!("note {i} body text")));
            rows.push(RowState {
                table_id: tt.clone(), row_id: format!("r{i:06}"), deleted: false,
                del_origin: None, del_seq: None, values,
                tokens: token_map.clone(), deleted_token: ZERO_TOKEN });
            i += 1;
        }
        db.import_state_rows(&rows).unwrap();
    }
    let per_row = db.file_bytes() as f64 / 4000.0;
    eprintln!("STORAGE bytes_per_row={per_row:.1}");
    assert!(per_row < 300.0, "storage/row too high: {per_row:.1} B");
}

#[test]
fn many_tables_smoke() {
    let dir = TestDir::new("manytables");
    let mut src = make_db(&dir, "src.db", "n0", None);
    for t in 0..150 {
        let (b, _, _) = src.add_table(&format!("t{t:03}"), &[
            ColumnSpec { name: "nat_id".into(), kind: "int".into(), target_table: None, target_column: None },
            ColumnSpec { name: "v".into(), kind: "text".into(), target_table: None, target_column: None },
        ], "none").unwrap();
        src.apply_bundle(b).unwrap();
    }
    let mut first_id = String::new();
    for i in 0..200 {
        let rid = src.insert_row("t042", &[("nat_id".into(), Value::Int(i)), ("v".into(), Value::Text(format!("v{i}")))]).unwrap();
        if i == 1 { first_id = rid; }
    }
    let dst = clone_db(&src, &dir, "dst.db", "n1");
    src.update_cells("t042", &first_id, &[("v".into(), Value::Text("changed".into()))]).unwrap();
    let mut nodes = vec![src, dst];
    let mut rng = SimpleRng::new(41);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert_eq!(vis(&nodes[1], "t042", &first_id).unwrap().get("v"), Some(&Value::Text("changed".into())));
}
// ---- virtual SQL (P2) ------------------------------------------------------

fn titles(res: &QueryResult) -> Vec<String> {
    res.rows.iter().filter_map(|r| r.first().and_then(|v| v.as_str()).map(|s| s.to_string())).collect()
}

#[test]
fn sql_select_where_order_limit() {
    let dir = TestDir::new("sqlsel");
    let nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].query(
        "SELECT title FROM tasks WHERE priority >= 4 ORDER BY priority DESC", &[]).unwrap();
    assert_eq!(titles(&res), vec!["T5".to_string(), "T4".to_string()]);
    assert!(!res.truncated);
}

#[test]
fn sql_join_fk_display() {
    let dir = TestDir::new("sqljoin");
    let nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].query(
        "SELECT t.title, p.name FROM tasks t JOIN projects p ON t.project_ref = p.nat_id WHERE t.nat_id = 100",
        &[]).unwrap();
    assert_eq!(res.rows.len(), 1);
    assert_eq!(res.rows[0][0], json!("T0"));
    assert_eq!(res.rows[0][1], json!("P0"));
}

#[test]
fn sql_aggregate_and_cte_with_params() {
    let dir = TestDir::new("sqlagg");
    let nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].query(
        "WITH x AS (SELECT nat_id, amount FROM tasks WHERE amount >= ?) \
         SELECT COUNT(*) AS n, SUM(amount) AS s FROM x",
        &[json!(20)]).unwrap();
    assert_eq!(res.rows[0][0], json!(4));
    assert_eq!(res.rows[0][1], json!(140));
}

#[test]
fn sql_rejects_writes_and_multi_statement() {
    let dir = TestDir::new("sqlrej");
    let nodes = seed_cluster(&dir, 1, None, false);
    assert!(nodes[0].query("DELETE FROM tasks", &[]).is_err());
    assert!(nodes[0].query("SELECT 1; SELECT 2", &[]).is_err());
    assert!(nodes[0].query("SELECT * FROM nope_missing", &[]).is_err());
    assert!(nodes[0].query("DROP TABLE tasks", &[]).is_err());
}

#[test]
fn sql_limit_truncation_flag() {
    let dir = TestDir::new("sqltrunc");
    let nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].query_with_limit("SELECT title FROM tasks", &[], 3).unwrap();
    assert_eq!(res.rows.len(), 3);
    assert!(res.truncated);
}

#[test]
fn exec_insert_values_multi_and_fk() {
    let dir = TestDir::new("execins");
    let mut nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].exec(
        "INSERT INTO tasks (nat_id, title, status, priority, amount, project_ref) \
         VALUES (901, 'one', 'open', 1, 10, 2), (902, 'two', 'open', 2, 20, ?)",
        &[json!(3)]).unwrap();
    assert_eq!(res.affected, 2);
    let r1 = vis(&nodes[0], "tasks", &res.row_ids[0]).unwrap();
    assert_eq!(r1.get("title"), Some(&Value::Text("one".into())));
    assert_eq!(dump_ref_uuid(&nodes[0], "tasks", &res.row_ids[0], "project_ref").as_deref(), Some("p1"));
    assert_eq!(dump_ref_uuid(&nodes[0], "tasks", &res.row_ids[1], "project_ref").as_deref(), Some("p2"));
}

#[test]
fn exec_update_where_and_set_expr() {
    let dir = TestDir::new("execupd");
    let mut nodes = seed_cluster(&dir, 2, None, false);
    let res = nodes[0].exec(
        "UPDATE tasks SET status = 'done', amount = amount + ? WHERE priority >= 4",
        &[json!(5)]).unwrap();
    assert_eq!(res.affected, 2);
    assert_eq!(vis(&nodes[0], "tasks", "t4").unwrap().get("status"), Some(&Value::Text("done".into())));
    assert_eq!(vis(&nodes[0], "tasks", "t4").unwrap().get("amount"), Some(&Value::Int(45)));
    assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("status"), Some(&Value::Text("open".into())));
    // resolved ops sync: node1 must not re-run the predicate
    let mut rng = SimpleRng::new(51);
    gossip_pair(&mut nodes, 0, 1, &mut rng);
    assert_converged(&nodes);
}

#[test]
fn exec_update_case_concat_and_fk_assign() {
    let dir = TestDir::new("execupd2");
    let mut nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].exec(
        "UPDATE tasks SET title = CASE WHEN priority >= 3 THEN title || '!' ELSE title END, project_ref = 2 WHERE nat_id = 100",
        &[]).unwrap();
    assert_eq!(res.affected, 1);
    let r = vis(&nodes[0], "tasks", "t0").unwrap();
    assert_eq!(r.get("title"), Some(&Value::Text("T0".into())));
    assert_eq!(dump_ref_uuid(&nodes[0], "tasks", "t0", "project_ref").as_deref(), Some("p1"));
    nodes[0].exec("UPDATE tasks SET title = CASE WHEN priority >= 0 THEN title || '!' ELSE title END WHERE nat_id = 100", &[]).unwrap();
    assert_eq!(vis(&nodes[0], "tasks", "t0").unwrap().get("title"), Some(&Value::Text("T0!".into())));
}

#[test]
fn exec_delete_where_tombstones_and_restores() {
    let dir = TestDir::new("execdel");
    let mut nodes = seed_cluster(&dir, 1, None, false);
    let res = nodes[0].exec("DELETE FROM tasks WHERE nat_id = 103", &[]).unwrap();
    assert_eq!(res.affected, 1);
    assert!(vis(&nodes[0], "tasks", "t3").is_none());
    let full = nodes[0].canonical_dump(false).unwrap();
    let tt = tid(&nodes[0], "tasks");
    assert!(full[&tt].get("t3").is_some(), "tombstone retained in full state");
    nodes[0].set_deleted("tasks", "t3", false).unwrap();
    assert!(vis(&nodes[0], "tasks", "t3").is_some());
}

#[test]
fn exec_banned_shapes_leave_state_unchanged() {
    let dir = TestDir::new("execban");
    let mut nodes = seed_cluster(&dir, 1, None, false);
    let before = nodes[0].dump_hash(true).unwrap();
    for sql in [
        "INSERT INTO tasks (nat_id) SELECT nat_id FROM tasks",
        "INSERT OR REPLACE INTO tasks (nat_id) VALUES (1)",
        "UPDATE tasks SET status = 'x' FROM tasks t2 WHERE tasks.nat_id = t2.nat_id",
        "DELETE FROM tasks WHERE nat_id = 100 RETURNING nat_id",
        "CREATE TABLE evil (x INT)",
        "UPDATE tasks SET status = random() WHERE nat_id = 100",
        "UPDATE tasks SET nope_col = 1 WHERE nat_id = 100",
    ] {
        assert!(nodes[0].exec(sql, &[]).is_err(), "expected rejection: {sql}");
    }
    assert_eq!(nodes[0].dump_hash(true).unwrap(), before);
}

#[test]
fn list_rows_pagination() {
    let dir = TestDir::new("listrows");
    let nodes = seed_cluster(&dir, 1, None, false);
    let p1 = nodes[0].list_rows("tasks", 4, None).unwrap();
    assert_eq!(p1.rows.len(), 4);
    assert!(p1.next_cursor.is_some());
    let p2 = nodes[0].list_rows("tasks", 4, p1.next_cursor.as_deref()).unwrap();
    assert_eq!(p2.rows.len(), 2);
    assert!(p2.next_cursor.is_none());
    let ids: Vec<String> = p1.rows.iter().chain(p2.rows.iter())
        .map(|r| r["rowId"].as_str().unwrap().to_string()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
    assert_eq!(ids.len(), 6);
}

#[test]
fn vault_query_payload_tables() {
    let tables = vec![
        TempTableInput { name: "notes".into(), columns: vec!["path".into(), "title".into()],
            rows: vec![
                BTreeMap::from([("path".to_string(), json!("a.md")), ("title".to_string(), json!("A"))]),
                BTreeMap::from([("path".to_string(), json!("b.md")), ("title".to_string(), json!("B"))]),
            ]},
        TempTableInput { name: "properties".into(), columns: vec!["path".into(), "key".into(), "value".into()],
            rows: vec![
                BTreeMap::from([("path".to_string(), json!("a.md")), ("key".to_string(), json!("status")), ("value".to_string(), json!("done"))]),
            ]},
    ];
    let res = vault_query_tables(&tables,
        "SELECT n.title FROM notes n JOIN properties p ON p.path = n.path WHERE p.value = ?", &[json!("done")]).unwrap();
    assert_eq!(res.rows.len(), 1);
    assert_eq!(res.rows[0][0], json!("A"));
}

