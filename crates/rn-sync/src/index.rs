use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::types::{
    CausalOrder, CrdtDocRecord, DbSyncRecord, Entry, FileKind, JournalOp, JournalPhase, PeerCursor,
    PendingItem, PendingKind, RemoteEntry, SyncState, VersionRecord, VersionVector,
};
use crate::SyncResult;

pub const SCHEMA_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexMeta {
    pub replica_id: String,
    pub index_epoch: u64,
    pub schema_version: u64,
    pub join_mode: bool,
    pub next_local_seq: u64,
}

pub struct IndexDb {
    conn: Connection,
}

impl IndexDb {
    pub fn open(path: &Path) -> SyncResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let db = Self { conn };
        db.configure_and_migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> SyncResult<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self { conn };
        db.configure_and_migrate()?;
        Ok(db)
    }

    fn configure_and_migrate(&self) -> SyncResult<()> {
        self.conn.execute_batch(
            "PRAGMA journal_mode = DELETE;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 10000;",
        )?;

        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                replica_id TEXT NOT NULL,
                index_epoch INTEGER NOT NULL,
                schema_version INTEGER NOT NULL,
                join_mode INTEGER NOT NULL DEFAULT 0,
                next_local_seq INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS entries (
                file_id TEXT PRIMARY KEY,
                parent_id TEXT NOT NULL,
                name TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                kind TEXT NOT NULL,
                hash TEXT NOT NULL,
                size INTEGER NOT NULL,
                mtime_ns INTEGER NOT NULL,
                inode INTEGER,
                loc_vv TEXT NOT NULL,
                content_vv TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0,
                local_seq INTEGER NOT NULL,
                generation INTEGER NOT NULL DEFAULT 1,
                last_writer TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS idx_entries_rel_path ON entries(rel_path);
            CREATE INDEX IF NOT EXISTS idx_entries_inode ON entries(inode);
            CREATE INDEX IF NOT EXISTS idx_entries_local_seq ON entries(local_seq);

            CREATE TABLE IF NOT EXISTS remote_entries (
                peer_id TEXT NOT NULL,
                file_id TEXT NOT NULL,
                parent_id TEXT NOT NULL,
                name TEXT NOT NULL,
                rel_path TEXT NOT NULL,
                kind TEXT NOT NULL,
                hash TEXT NOT NULL,
                size INTEGER NOT NULL,
                mtime_ns INTEGER NOT NULL,
                loc_vv TEXT NOT NULL,
                content_vv TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0,
                peer_seq INTEGER NOT NULL,
                last_writer TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (peer_id, file_id)
            );

            CREATE TABLE IF NOT EXISTS peers (
                peer_id TEXT PRIMARY KEY,
                peer_epoch INTEGER NOT NULL DEFAULT 0,
                last_sent_seq INTEGER NOT NULL DEFAULT 0,
                last_recv_seq INTEGER NOT NULL DEFAULT 0,
                last_acked_seq INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS crdt_docs (
                file_id TEXT PRIMARY KEY,
                adapter_kind TEXT NOT NULL,
                live_state BLOB NOT NULL,
                last_written_state BLOB NOT NULL,
                last_written_hash TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS db_sync_state (
                file_id TEXT PRIMARY KEY,
                db_id TEXT NOT NULL,
                last_frontier_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS journal (
                op_id TEXT PRIMARY KEY,
                phase TEXT NOT NULL,
                file_id TEXT NOT NULL,
                target_rel_path TEXT NOT NULL,
                tmp_rel_path TEXT NOT NULL,
                version_id TEXT,
                expected_old_hash TEXT,
                new_hash TEXT NOT NULL,
                new_size INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS pending (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                file_id TEXT NOT NULL,
                peer_id TEXT,
                payload_json TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_pending_file ON pending(file_id);

            CREATE TABLE IF NOT EXISTS versions (
                version_id TEXT PRIMARY KEY,
                file_id TEXT NOT NULL,
                orig_path TEXT NOT NULL,
                hash TEXT NOT NULL,
                size INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_versions_file ON versions(file_id);",
        )?;
        Ok(())
    }

    pub fn init_meta(&self, replica_id: &str, join_mode: bool) -> SyncResult<IndexMeta> {
        self.conn.execute(
            "INSERT OR IGNORE INTO meta (singleton, replica_id, index_epoch, schema_version, join_mode, next_local_seq)
             VALUES (1, ?1, 1, ?2, ?3, 1)",
            params![replica_id, SCHEMA_VERSION as i64, if join_mode { 1 } else { 0 }],
        )?;
        self.get_meta()
    }

    pub fn get_meta(&self) -> SyncResult<IndexMeta> {
        let meta = self.conn.query_row(
            "SELECT replica_id, index_epoch, schema_version, join_mode, next_local_seq FROM meta WHERE singleton = 1",
            [],
            |r| {
                Ok(IndexMeta {
                    replica_id: r.get(0)?,
                    index_epoch: r.get::<_, i64>(1)? as u64,
                    schema_version: r.get::<_, i64>(2)? as u64,
                    join_mode: r.get::<_, i64>(3)? != 0,
                    next_local_seq: r.get::<_, i64>(4)? as u64,
                })
            },
        )?;
        Ok(meta)
    }

    pub fn set_join_mode(&self, join_mode: bool) -> SyncResult<()> {
        self.conn.execute(
            "UPDATE meta SET join_mode = ?1 WHERE singleton = 1",
            params![if join_mode { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn bump_epoch_enter_join_mode(&self) -> SyncResult<u64> {
        self.conn.execute(
            "UPDATE meta SET index_epoch = index_epoch + 1, join_mode = 1 WHERE singleton = 1",
            [],
        )?;
        Ok(self.get_meta()?.index_epoch)
    }

    /// Reset all peer sync cursors to 0 so the next handshake exchanges a full index delta
    /// (used when entering join/merge mode on an existing local vault).
    pub fn reset_all_peer_cursors(&self) -> SyncResult<()> {
        self.conn.execute("DELETE FROM peers", [])?;
        Ok(())
    }

    pub fn alloc_local_seq(&self) -> SyncResult<u64> {
        let seq: i64 = self.conn.query_row(
            "SELECT next_local_seq FROM meta WHERE singleton = 1",
            [],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE meta SET next_local_seq = next_local_seq + 1 WHERE singleton = 1",
            [],
        )?;
        Ok(seq as u64)
    }

    pub fn delete_entry(&self, file_id: &str) -> SyncResult<()> {
        self.conn
            .execute("DELETE FROM crdt_docs WHERE file_id = ?1", params![file_id])?;
        self.conn
            .execute("DELETE FROM entries WHERE file_id = ?1", params![file_id])?;
        Ok(())
    }

    pub fn upsert_entry(&self, e: &Entry) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO entries (
                file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns, inode,
                loc_vv, content_vv, deleted, local_seq, generation, last_writer
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(file_id) DO UPDATE SET
                parent_id=excluded.parent_id,
                name=excluded.name,
                rel_path=excluded.rel_path,
                kind=excluded.kind,
                hash=excluded.hash,
                size=excluded.size,
                mtime_ns=excluded.mtime_ns,
                inode=excluded.inode,
                loc_vv=excluded.loc_vv,
                content_vv=excluded.content_vv,
                deleted=excluded.deleted,
                local_seq=excluded.local_seq,
                generation=excluded.generation,
                last_writer=excluded.last_writer",
            params![
                e.file_id,
                e.parent_id,
                e.name,
                e.rel_path,
                e.kind.as_str(),
                e.hash,
                e.size as i64,
                e.mtime_ns,
                e.inode.map(|v| v as i64),
                e.loc_vv.to_json(),
                e.content_vv.to_json(),
                if e.deleted { 1 } else { 0 },
                e.local_seq as i64,
                e.generation as i64,
                e.last_writer,
            ],
        )?;
        Ok(())
    }

    fn row_to_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
        Ok(Entry {
            file_id: r.get(0)?,
            parent_id: r.get(1)?,
            name: r.get(2)?,
            rel_path: r.get(3)?,
            kind: FileKind::parse(&r.get::<_, String>(4)?),
            hash: r.get(5)?,
            size: r.get::<_, i64>(6)? as u64,
            mtime_ns: r.get(7)?,
            inode: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
            loc_vv: VersionVector::from_json(&r.get::<_, String>(9)?),
            content_vv: VersionVector::from_json(&r.get::<_, String>(10)?),
            deleted: r.get::<_, i64>(11)? != 0,
            local_seq: r.get::<_, i64>(12)? as u64,
            generation: r.get::<_, i64>(13)? as u64,
            last_writer: r.get(14)?,
        })
    }

    pub fn get_entry(&self, file_id: &str) -> SyncResult<Option<Entry>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns, inode,
                        loc_vv, content_vv, deleted, local_seq, generation, last_writer
                 FROM entries WHERE file_id = ?1",
                params![file_id],
                Self::row_to_entry,
            )
            .optional()?)
    }

    pub fn get_live_entry_by_path(&self, rel_path: &str) -> SyncResult<Option<Entry>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns, inode,
                        loc_vv, content_vv, deleted, local_seq, generation, last_writer
                 FROM entries WHERE rel_path = ?1 AND deleted = 0 LIMIT 1",
                params![rel_path],
                Self::row_to_entry,
            )
            .optional()?)
    }

    pub fn list_entries(&self) -> SyncResult<Vec<Entry>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns, inode,
                    loc_vv, content_vv, deleted, local_seq, generation, last_writer
             FROM entries ORDER BY local_seq ASC, file_id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_entry)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_live_entries(&self) -> SyncResult<Vec<Entry>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns, inode,
                    loc_vv, content_vv, deleted, local_seq, generation, last_writer
             FROM entries WHERE deleted = 0 ORDER BY rel_path ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_entry)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_remote_entry(&self, e: &RemoteEntry) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO remote_entries (
                peer_id, file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns,
                loc_vv, content_vv, deleted, peer_seq, last_writer
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(peer_id, file_id) DO UPDATE SET
                parent_id=excluded.parent_id,
                name=excluded.name,
                rel_path=excluded.rel_path,
                kind=excluded.kind,
                hash=excluded.hash,
                size=excluded.size,
                mtime_ns=excluded.mtime_ns,
                loc_vv=excluded.loc_vv,
                content_vv=excluded.content_vv,
                deleted=excluded.deleted,
                peer_seq=excluded.peer_seq,
                last_writer=excluded.last_writer",
            params![
                e.peer_id,
                e.file_id,
                e.parent_id,
                e.name,
                e.rel_path,
                e.kind.as_str(),
                e.hash,
                e.size as i64,
                e.mtime_ns,
                e.loc_vv.to_json(),
                e.content_vv.to_json(),
                if e.deleted { 1 } else { 0 },
                e.peer_seq as i64,
                e.last_writer,
            ],
        )?;
        Ok(())
    }

    pub fn get_remote_entry(&self, peer_id: &str, file_id: &str) -> SyncResult<Option<RemoteEntry>> {
        Ok(self
            .conn
            .query_row(
                "SELECT peer_id, file_id, parent_id, name, rel_path, kind, hash, size, mtime_ns,
                        loc_vv, content_vv, deleted, peer_seq, last_writer
                 FROM remote_entries WHERE peer_id = ?1 AND file_id = ?2",
                params![peer_id, file_id],
                |r| {
                    Ok(RemoteEntry {
                        peer_id: r.get(0)?,
                        file_id: r.get(1)?,
                        parent_id: r.get(2)?,
                        name: r.get(3)?,
                        rel_path: r.get(4)?,
                        kind: FileKind::parse(&r.get::<_, String>(5)?),
                        hash: r.get(6)?,
                        size: r.get::<_, i64>(7)? as u64,
                        mtime_ns: r.get(8)?,
                        loc_vv: VersionVector::from_json(&r.get::<_, String>(9)?),
                        content_vv: VersionVector::from_json(&r.get::<_, String>(10)?),
                        deleted: r.get::<_, i64>(11)? != 0,
                        peer_seq: r.get::<_, i64>(12)? as u64,
                        last_writer: r.get(13)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn upsert_peer(&self, p: &PeerCursor) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO peers (peer_id, peer_epoch, last_sent_seq, last_recv_seq, last_acked_seq)
             VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(peer_id) DO UPDATE SET
                peer_epoch=excluded.peer_epoch,
                last_sent_seq=excluded.last_sent_seq,
                last_recv_seq=excluded.last_recv_seq,
                last_acked_seq=excluded.last_acked_seq",
            params![
                p.peer_id,
                p.peer_epoch as i64,
                p.last_sent_seq as i64,
                p.last_recv_seq as i64,
                p.last_acked_seq as i64,
            ],
        )?;
        Ok(())
    }

    pub fn get_peer(&self, peer_id: &str) -> SyncResult<Option<PeerCursor>> {
        Ok(self
            .conn
            .query_row(
                "SELECT peer_id, peer_epoch, last_sent_seq, last_recv_seq, last_acked_seq
                 FROM peers WHERE peer_id = ?1",
                params![peer_id],
                |r| {
                    Ok(PeerCursor {
                        peer_id: r.get(0)?,
                        peer_epoch: r.get::<_, i64>(1)? as u64,
                        last_sent_seq: r.get::<_, i64>(2)? as u64,
                        last_recv_seq: r.get::<_, i64>(3)? as u64,
                        last_acked_seq: r.get::<_, i64>(4)? as u64,
                    })
                },
            )
            .optional()?)
    }

    pub fn upsert_crdt_doc(&self, rec: &CrdtDocRecord) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO crdt_docs (file_id, adapter_kind, live_state, last_written_state, last_written_hash)
             VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(file_id) DO UPDATE SET
                adapter_kind=excluded.adapter_kind,
                live_state=excluded.live_state,
                last_written_state=excluded.last_written_state,
                last_written_hash=excluded.last_written_hash",
            params![
                rec.file_id,
                rec.adapter_kind,
                rec.live_state,
                rec.last_written_state,
                rec.last_written_hash,
            ],
        )?;
        Ok(())
    }

    pub fn get_crdt_doc(&self, file_id: &str) -> SyncResult<Option<CrdtDocRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_id, adapter_kind, live_state, last_written_state, last_written_hash
                 FROM crdt_docs WHERE file_id = ?1",
                params![file_id],
                |r| {
                    Ok(CrdtDocRecord {
                        file_id: r.get(0)?,
                        adapter_kind: r.get(1)?,
                        live_state: r.get(2)?,
                        last_written_state: r.get(3)?,
                        last_written_hash: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn upsert_db_sync_state(&self, rec: &DbSyncRecord) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO db_sync_state (file_id, db_id, last_frontier_json)
             VALUES (?1,?2,?3)
             ON CONFLICT(file_id) DO UPDATE SET
                db_id=excluded.db_id,
                last_frontier_json=excluded.last_frontier_json",
            params![rec.file_id, rec.db_id, rec.last_frontier_json],
        )?;
        Ok(())
    }

    pub fn get_db_sync_state(&self, file_id: &str) -> SyncResult<Option<DbSyncRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_id, db_id, last_frontier_json FROM db_sync_state WHERE file_id = ?1",
                params![file_id],
                |r| {
                    Ok(DbSyncRecord {
                        file_id: r.get(0)?,
                        db_id: r.get(1)?,
                        last_frontier_json: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn upsert_journal(&self, op: &JournalOp) -> SyncResult<()> {
        self.conn.execute(
            "INSERT INTO journal (op_id, phase, file_id, target_rel_path, tmp_rel_path, version_id, expected_old_hash, new_hash, new_size)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(op_id) DO UPDATE SET
                phase=excluded.phase,
                version_id=excluded.version_id,
                expected_old_hash=excluded.expected_old_hash",
            params![
                op.op_id,
                op.phase.as_str(),
                op.file_id,
                op.target_rel_path,
                op.tmp_rel_path,
                op.version_id,
                op.expected_old_hash,
                op.new_hash,
                op.new_size as i64,
            ],
        )?;
        Ok(())
    }

    pub fn list_journal(&self) -> SyncResult<Vec<JournalOp>> {
        let mut stmt = self.conn.prepare(
            "SELECT op_id, phase, file_id, target_rel_path, tmp_rel_path, version_id, expected_old_hash, new_hash, new_size
             FROM journal ORDER BY op_id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(JournalOp {
                    op_id: r.get(0)?,
                    phase: JournalPhase::parse(&r.get::<_, String>(1)?),
                    file_id: r.get(2)?,
                    target_rel_path: r.get(3)?,
                    tmp_rel_path: r.get(4)?,
                    version_id: r.get(5)?,
                    expected_old_hash: r.get(6)?,
                    new_hash: r.get(7)?,
                    new_size: r.get::<_, i64>(8)? as u64,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_journal(&self, op_id: &str) -> SyncResult<()> {
        self.conn
            .execute("DELETE FROM journal WHERE op_id = ?1", params![op_id])?;
        Ok(())
    }

    pub fn insert_pending(&self, item: &PendingItem) -> SyncResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO pending (id, kind, file_id, peer_id, payload_json, created_at_ms)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                item.id,
                item.kind.as_str(),
                item.file_id,
                item.peer_id,
                item.payload_json,
                item.created_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn list_pending(&self) -> SyncResult<Vec<PendingItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, file_id, peer_id, payload_json, created_at_ms
             FROM pending ORDER BY created_at_ms ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(PendingItem {
                    id: r.get(0)?,
                    kind: PendingKind::parse(&r.get::<_, String>(1)?),
                    file_id: r.get(2)?,
                    peer_id: r.get(3)?,
                    payload_json: r.get(4)?,
                    created_at_ms: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_pending_for_file(&self, file_id: &str) -> SyncResult<Vec<PendingItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, file_id, peer_id, payload_json, created_at_ms
             FROM pending WHERE file_id = ?1 ORDER BY created_at_ms ASC",
        )?;
        let rows = stmt
            .query_map(params![file_id], |r| {
                Ok(PendingItem {
                    id: r.get(0)?,
                    kind: PendingKind::parse(&r.get::<_, String>(1)?),
                    file_id: r.get(2)?,
                    peer_id: r.get(3)?,
                    payload_json: r.get(4)?,
                    created_at_ms: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_pending(&self, id: &str) -> SyncResult<()> {
        self.conn
            .execute("DELETE FROM pending WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn insert_version(&self, v: &VersionRecord) -> SyncResult<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO versions (version_id, file_id, orig_path, hash, size, created_at_ms, expires_at_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                v.version_id,
                v.file_id,
                v.orig_path,
                v.hash,
                v.size as i64,
                v.created_at_ms,
                v.expires_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn list_versions_for_file(&self, file_id: &str) -> SyncResult<Vec<VersionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT version_id, file_id, orig_path, hash, size, created_at_ms, expires_at_ms
             FROM versions WHERE file_id = ?1 ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt
            .query_map(params![file_id], |r| {
                Ok(VersionRecord {
                    version_id: r.get(0)?,
                    file_id: r.get(1)?,
                    orig_path: r.get(2)?,
                    hash: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    created_at_ms: r.get(5)?,
                    expires_at_ms: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_recent_versions(&self, limit: usize) -> SyncResult<Vec<VersionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT version_id, file_id, orig_path, hash, size, created_at_ms, expires_at_ms
             FROM versions ORDER BY created_at_ms DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.max(1) as i64], |r| {
                Ok(VersionRecord {
                    version_id: r.get(0)?,
                    file_id: r.get(1)?,
                    orig_path: r.get(2)?,
                    hash: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    created_at_ms: r.get(5)?,
                    expires_at_ms: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_version(&self, version_id: &str) -> SyncResult<Option<VersionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT version_id, file_id, orig_path, hash, size, created_at_ms, expires_at_ms
             FROM versions WHERE version_id = ?1",
        )?;
        let rec = stmt
            .query_row(params![version_id], |r| {
                Ok(VersionRecord {
                    version_id: r.get(0)?,
                    file_id: r.get(1)?,
                    orig_path: r.get(2)?,
                    hash: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    created_at_ms: r.get(5)?,
                    expires_at_ms: r.get(6)?,
                })
            })
            .optional()?;
        Ok(rec)
    }

    pub fn delete_expired_versions(&self, now_ms: i64) -> SyncResult<Vec<VersionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT version_id, file_id, orig_path, hash, size, created_at_ms, expires_at_ms
             FROM versions WHERE expires_at_ms <= ?1",
        )?;
        let expired = stmt
            .query_map(params![now_ms], |r| {
                Ok(VersionRecord {
                    version_id: r.get(0)?,
                    file_id: r.get(1)?,
                    orig_path: r.get(2)?,
                    hash: r.get(3)?,
                    size: r.get::<_, i64>(4)? as u64,
                    created_at_ms: r.get(5)?,
                    expires_at_ms: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        self.conn
            .execute("DELETE FROM versions WHERE expires_at_ms <= ?1", params![now_ms])?;
        Ok(expired)
    }

    /// Derive per-(file, peer) sync state purely from `entries`, `remote_entries`,
    /// `peers`, and `pending` — no mutable imperative status flags.
    pub fn derive_sync_state(&self, file_id: &str, peer_id: &str) -> SyncResult<SyncState> {
        let pending = self.list_pending_for_file(file_id)?;
        for item in &pending {
            let matches_peer = item.peer_id.as_deref().is_none_or(|p| p == peer_id);
            if !matches_peer {
                continue;
            }
            match item.kind {
                PendingKind::Error => return Ok(SyncState::Error),
                PendingKind::DeleteApproval => return Ok(SyncState::NeedsApproval),
                PendingKind::Conflict => return Ok(SyncState::Conflict),
                PendingKind::Transfer => return Ok(SyncState::Transferring),
                PendingKind::MassDelete => return Ok(SyncState::NeedsApproval),
            }
        }

        let local = self.get_entry(file_id)?;
        let remote = self.get_remote_entry(peer_id, file_id)?;
        let peer = self.get_peer(peer_id)?;

        match (local, remote) {
            (Some(l), Some(r)) => {
                let loc_eq = l.loc_vv.compare(&r.loc_vv) == CausalOrder::Equal;
                let content_eq = l.content_vv.compare(&r.content_vv) == CausalOrder::Equal;
                let acked = peer.is_some_and(|p| p.last_acked_seq >= l.local_seq);
                if loc_eq && content_eq && l.deleted == r.deleted && acked {
                    Ok(SyncState::Synced)
                } else {
                    Ok(SyncState::Waiting)
                }
            }
            (Some(l), None) => {
                if peer.is_some_and(|p| p.last_acked_seq >= l.local_seq) {
                    Ok(SyncState::Synced)
                } else {
                    Ok(SyncState::Waiting)
                }
            }
            (None, Some(_)) => Ok(SyncState::Waiting),
            (None, None) => Ok(SyncState::Ignored),
        }
    }
}
