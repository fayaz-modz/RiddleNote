use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rn_core::database::{
    db_add_column, db_add_table, db_create, db_dump_hash, db_exec, db_insert_row, db_query,
    DatabasePool,
};
use rn_daemon::LiveVaultHost;
use rn_sync::index::IndexDb;
use serde_json::{Map, Value as JsonValue};

fn unique_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rn_rdb_bidir_{label}_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn text_col(name: &str) -> Map<String, JsonValue> {
    let mut m = Map::new();
    m.insert("name".to_string(), JsonValue::String(name.to_string()));
    m.insert("kind".to_string(), JsonValue::String("text".to_string()));
    m
}

fn assert_no_wal_sidecars(path: &Path) {
    let wal = format!("{}-wal", path.display());
    let shm = format!("{}-shm", path.display());
    assert!(
        !Path::new(&wal).exists(),
        "unexpected -wal sidecar present: {wal}"
    );
    assert!(
        !Path::new(&shm).exists(),
        "unexpected -shm sidecar present: {shm}"
    );
}

#[tokio::test]
async fn rdb_bidirectional_sync_schema_and_sql_exec_both_directions() {
    let root = unique_dir("bidir");
    let data_pc = root.join("data_pc");
    let data_android = root.join("data_android");
    let vault_pc = root.join("vault_pc");
    let vault_android = root.join("vault_android");
    std::fs::create_dir_all(vault_pc.join(".riddlenote")).unwrap();
    std::fs::create_dir_all(vault_android.join(".riddlenote")).unwrap();
    std::fs::write(vault_pc.join(".riddlenote/vault.id"), b"vault-rdb-bidir").unwrap();
    std::fs::write(vault_android.join(".riddlenote/vault.id"), b"vault-rdb-bidir").unwrap();

    let pool_pc = DatabasePool::default();
    let pool_android = DatabasePool::default();

    let host_pc = LiveVaultHost::open(&data_pc, &vault_pc, pool_pc.clone())
        .await
        .expect("open PC host");
    let host_android = LiveVaultHost::open(&data_android, &vault_android, pool_android.clone())
        .await
        .expect("open Android host");

    let android_applied: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let android_applied_cb = android_applied.clone();
    host_android.node.set_on_db_applied(Arc::new(move |rel| {
        android_applied_cb.lock().unwrap().push(rel.to_string());
    }));

    // Distinct frontend dbNodeId() values (matching localStorage["rn:db-node-id"] vs iroh EndpointId).
    let fe_pc = "fe-pc-node-uuid".to_string();
    let fe_android = "fe-android-node-uuid".to_string();

    let rdb_pc = vault_pc.join("tasks.rdb");
    let rdb_android = vault_android.join("tasks.rdb");
    let rdb_pc_s = rdb_pc.to_string_lossy().to_string();
    let rdb_android_s = rdb_android.to_string_lossy().to_string();

    // 1. PC creates tasks.rdb + table + column + row + SQL exec INSERT.
    db_create(&pool_pc, rdb_pc_s.clone(), fe_pc.clone()).expect("db_create");
    db_add_table(
        None,
        &pool_pc,
        rdb_pc_s.clone(),
        fe_pc.clone(),
        "Tasks".to_string(),
        vec![text_col("Title"), text_col("Status")],
        None,
    )
    .expect("db_add_table");
    let mut row1 = BTreeMap::new();
    row1.insert("Title".to_string(), JsonValue::String("Initial PC row".to_string()));
    row1.insert("Status".to_string(), JsonValue::String("todo".to_string()));
    db_insert_row(None, &pool_pc, rdb_pc_s.clone(), fe_pc.clone(), "Tasks".to_string(), row1)
        .expect("db_insert_row");
    db_exec(
        None,
        &pool_pc,
        rdb_pc_s.clone(),
        fe_pc.clone(),
        "INSERT INTO Tasks (Title, Status) VALUES ('PC SQL row', 'open')".to_string(),
        None,
    )
    .expect("pc db_exec insert");

    // Rescan on PC (as db_create / Sync Now does) and sync PC -> Android.
    host_pc.rescan().expect("pc rescan");
    host_pc
        .node
        .sync_with_peer(host_android.node.endpoint().addr(), "share-rdb")
        .await
        .expect("sync PC -> Android initial");

    assert!(rdb_android.exists(), "tasks.rdb should sync to Android");
    assert_eq!(
        db_dump_hash(&pool_pc, rdb_pc_s.clone(), fe_pc.clone()).unwrap(),
        db_dump_hash(&pool_android, rdb_android_s.clone(), fe_android.clone()).unwrap(),
        "initial DB hash must match PC <-> Android"
    );

    // 2. Android mutates via custom SQL db_exec (INSERT + UPDATE) and syncs Android -> PC.
    db_exec(
        None,
        &pool_android,
        rdb_android_s.clone(),
        fe_android.clone(),
        "INSERT INTO Tasks (Title, Status) VALUES ('Android SQL row', 'done')".to_string(),
        None,
    )
    .expect("android db_exec insert");
    db_exec(
        None,
        &pool_android,
        rdb_android_s.clone(),
        fe_android.clone(),
        "UPDATE Tasks SET Status = 'in-progress' WHERE Title = 'Initial PC row'".to_string(),
        None,
    )
    .expect("android db_exec update");

    host_android
        .node
        .sync_with_peer(host_pc.node.endpoint().addr(), "share-rdb")
        .await
        .expect("sync Android -> PC");

    assert_eq!(
        db_dump_hash(&pool_pc, rdb_pc_s.clone(), fe_pc.clone()).unwrap(),
        db_dump_hash(&pool_android, rdb_android_s.clone(), fe_android.clone()).unwrap(),
        "Android -> PC SQL mutations must converge"
    );

    // 3. PC adds a column AND runs custom SQL db_exec (INSERT + UPDATE), then syncs PC -> Android.
    db_add_column(
        None,
        &pool_pc,
        rdb_pc_s.clone(),
        fe_pc.clone(),
        "Tasks".to_string(),
        "Priority".to_string(),
        Some("text".to_string()),
        None,
        None,
    )
    .expect("pc db_add_column");
    db_exec(
        None,
        &pool_pc,
        rdb_pc_s.clone(),
        fe_pc.clone(),
        "INSERT INTO Tasks (Title, Status, Priority) VALUES ('PC follow-up SQL', 'queued', 'high')"
            .to_string(),
        None,
    )
    .expect("pc follow-up db_exec insert");
    db_exec(
        None,
        &pool_pc,
        rdb_pc_s.clone(),
        fe_pc.clone(),
        "UPDATE Tasks SET Priority = 'urgent' WHERE Title = 'Android SQL row'".to_string(),
        None,
    )
    .expect("pc follow-up db_exec update");

    android_applied.lock().unwrap().clear();
    host_pc
        .node
        .sync_with_peer(host_android.node.endpoint().addr(), "share-rdb")
        .await
        .expect("sync PC -> Android follow-up");

    assert_eq!(
        db_dump_hash(&pool_pc, rdb_pc_s.clone(), fe_pc.clone()).unwrap(),
        db_dump_hash(&pool_android, rdb_android_s.clone(), fe_android.clone()).unwrap(),
        "PC -> Android schema + SQL mutations must converge"
    );
    assert!(
        !android_applied.lock().unwrap().is_empty(),
        "on_db_applied callback must fire on Android when PC pushes DB ops"
    );

    let qr = db_query(
        &pool_android,
        rdb_android_s.clone(),
        fe_android.clone(),
        "SELECT Title, Status, Priority FROM Tasks ORDER BY Title".to_string(),
        None,
    )
    .expect("android db_query");
    assert_eq!(qr.rows.len(), 4, "Android must see all 4 rows across both peers");

    assert_no_wal_sidecars(&rdb_pc);
    assert_no_wal_sidecars(&rdb_android);
    assert_no_wal_sidecars(&host_pc.index_path);
    assert_no_wal_sidecars(&host_android.index_path);

    drop(host_pc);
    drop(host_android);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sync_now_rescan_reconciles_new_and_restored_rdb_backup() {
    let root = unique_dir("reconcile");
    let data_dir = root.join("data");
    let vault_dir = root.join("vault");
    std::fs::create_dir_all(vault_dir.join(".riddlenote")).unwrap();
    std::fs::write(vault_dir.join(".riddlenote/vault.id"), b"vault-reconcile").unwrap();

    let pool = DatabasePool::default();
    let host = LiveVaultHost::open(&data_dir, &vault_dir, pool.clone())
        .await
        .expect("open host");

    let rdb_path = vault_dir.join("notes.rdb");
    let rdb_s = rdb_path.to_string_lossy().to_string();
    let writer = "fe-writer-1".to_string();

    db_create(&pool, rdb_s.clone(), writer.clone()).expect("db_create");
    db_add_table(
        None,
        &pool,
        rdb_s.clone(),
        writer.clone(),
        "Items".to_string(),
        vec![text_col("Name")],
        None,
    )
    .expect("db_add_table");
    let mut r1 = BTreeMap::new();
    r1.insert("Name".to_string(), JsonValue::String("v1".to_string()));
    db_insert_row(None, &pool, rdb_s.clone(), writer.clone(), "Items".to_string(), r1)
        .expect("insert v1");

    // Sync Now rescan discovers notes.rdb and records its frontier in db_sync_state.
    host.rescan().expect("rescan 1");

    // Take an external backup at seq N before advancing to seq N+1.
    let backup_bytes = std::fs::read(&rdb_path).expect("read backup");

    let mut r2 = BTreeMap::new();
    r2.insert("Name".to_string(), JsonValue::String("v2".to_string()));
    db_insert_row(None, &pool, rdb_s.clone(), writer.clone(), "Items".to_string(), r2)
        .expect("insert v2");
    host.rescan().expect("rescan 2");

    let idx = IndexDb::open(&host.index_path).expect("open index");
    let entry = idx
        .get_live_entry_by_path("notes.rdb")
        .expect("get entry")
        .expect("notes.rdb indexed");
    let state_before = idx
        .get_db_sync_state(&entry.file_id)
        .expect("get db_sync_state")
        .expect("db_sync_state populated by rescan");
    assert!(
        state_before.last_frontier_json.contains("fe-writer-1"),
        "expected frontier to track writer before backup restore: {}",
        state_before.last_frontier_json
    );

    // Externally restore the older backup while host is still running.
    pool.evict(&rdb_s);
    std::fs::write(&rdb_path, &backup_bytes).expect("restore older backup");

    // Sync Now rescan must detect frontier regression and rotate the writer ID to `w-...`.
    host.rescan().expect("rescan after backup restore");
    let rotated_node = pool
        .with_db(&rdb_s, &writer, |db| Ok(db.node_id.clone()))
        .expect("read rotated node_id");
    assert!(
        rotated_node.starts_with("w-"),
        "expected rotated writer id starting with 'w-', got '{rotated_node}'"
    );

    assert_no_wal_sidecars(&rdb_path);
    drop(host);
    let _ = std::fs::remove_dir_all(&root);
}
