//! Dev utility: build the demo vault's syncable SQLite database.
//!
//! Usage: cargo run --offline --example make_demo_db -- <path-to-.rdb>
use riddlenote_lib::database::{ColumnSpec, Database};

fn col(name: &str, kind: &str) -> ColumnSpec {
    ColumnSpec {
        name: name.into(),
        kind: kind.into(),
        target_table: None,
        target_column: None,
    }
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: make_demo_db <path-to-.rdb>");
    let mut db = Database::create(&path, "demo-node").expect("create db");

    let (b, _, _) = db
        .add_table(
            "projects",
            &[col("nat_id", "int"), col("name", "text"), col("status", "text")],
            "none",
        )
        .unwrap();
    db.apply_bundle(b).unwrap();

    let (b, _, _) = db
        .add_table(
            "tasks",
            &[
                col("nat_id", "int"),
                col("title", "text"),
                col("status", "text"),
                col("priority", "int"),
                col("done", "bool"),
                ColumnSpec {
                    name: "project_ref".into(),
                    kind: "ref".into(),
                    target_table: Some("projects".into()),
                    target_column: Some("nat_id".into()),
                },
            ],
            "none",
        )
        .unwrap();
    db.apply_bundle(b).unwrap();

    let (b, _, _) = db
        .add_table(
            "ledger",
            &[col("account", "text"), col("delta", "int"), col("note", "text")],
            "none",
        )
        .unwrap();
    db.apply_bundle(b).unwrap();

    for sql in [
        "INSERT INTO projects (nat_id, name, status) VALUES \
         (1, 'Project Falcon', 'active'), (2, 'Mobile App', 'planned'), (3, 'Website Redesign', 'done')",
        "INSERT INTO tasks (nat_id, title, status, priority, done, project_ref) VALUES \
         (101, 'Design sync op-log', 'done', 1, 1, 1), \
         (102, 'Pairing handshake', 'done', 1, 1, 1), \
         (103, 'Tombstone GC at ack horizon', 'in-progress', 2, 0, 1), \
         (104, 'Snapshot bootstrap for new device', 'open', 1, 0, 1), \
         (105, 'Presence avatars in editor', 'open', 2, 0, 1), \
         (106, 'QR pairing on mobile', 'open', 3, 0, 2), \
         (107, 'Marketing site relaunch', 'done', 3, 1, 3), \
         (108, 'Cancelled banner experiment', 'dropped', 1, 1, 2)",
        "INSERT INTO ledger (account, delta, note) VALUES \
         ('falcon-ops', 1500, 'seed budget'), \
         ('falcon-ops', -120, 'domain'), \
         ('falcon-ops', -340, 'hardware'), \
         ('mobile', 500, 'seed budget'), \
         ('mobile', -75, 'test devices')",
    ] {
        let res = db.exec(sql, &[]).expect("exec seed");
        println!("{sql} -> affected {}", res.affected);
    }

    let (b, _) = db.add_column("tasks", &col("due", "text")).unwrap();
    db.apply_bundle(b).unwrap();
    for sql in [
        "UPDATE tasks SET due = '2026-01-15' WHERE nat_id = 103",
        "UPDATE tasks SET due = '2026-02-01' WHERE nat_id = 104",
        "DELETE FROM tasks WHERE nat_id = 108",
    ] {
        let res = db.exec(sql, &[]).expect("exec update");
        println!("{sql} -> affected {}", res.affected);
    }

    // sanity: the join the demo note runs must work
    let res = db
        .query(
            "SELECT t.title, p.name AS project FROM tasks t \
             JOIN projects p ON t.project_ref = p.nat_id WHERE t.done = 0 ORDER BY t.priority DESC",
            &[],
        )
        .expect("demo join query");
    println!("open tasks join rows: {}", res.rows.len());
    for row in &res.rows {
        println!("  {row:?}");
    }
    assert_eq!(res.rows.len(), 4);

    db.checkpoint().unwrap();
    println!("wrote {path} ({} bytes)", db.file_bytes());
}
