use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{SyncError, SyncResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_ns: i64,
    pub inode: Option<u64>,
    pub is_dir: bool,
    pub is_symlink: bool,
}

pub trait Clock: Send + Sync {
    fn now_ns(&self) -> i64;
    fn now_ms(&self) -> i64 {
        self.now_ns() / 1_000_000
    }
}

pub struct RealClock;

impl Clock for RealClock {
    fn now_ns(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0)
    }
}

pub struct SimClock {
    now: AtomicI64,
}

impl SimClock {
    pub fn new(start_ns: i64) -> Self {
        Self {
            now: AtomicI64::new(start_ns),
        }
    }

    pub fn advance_ms(&self, delta_ms: i64) {
        self.now.fetch_add(delta_ms * 1_000_000, Ordering::SeqCst);
    }

    pub fn set_ns(&self, ns: i64) {
        self.now.store(ns, Ordering::SeqCst);
    }
}

impl Clock for SimClock {
    fn now_ns(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

/// Filesystem abstraction over vault-relative POSIX paths (including `.riddlenote/*` internals).
pub trait Fs: Send + Sync {
    fn stat(&self, rel: &str) -> SyncResult<Option<FileStat>>;
    fn read(&self, rel: &str) -> SyncResult<Vec<u8>>;
    fn write_bytes(&self, rel: &str, bytes: &[u8]) -> SyncResult<()>;
    fn mkdir_all(&self, rel: &str) -> SyncResult<()>;
    /// Atomically move `from_rel` to `to_rel`, failing if `to_rel` already exists.
    fn rename_no_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()>;
    /// Atomically move `from_rel` to `to_rel`, replacing `to_rel` if present.
    fn rename_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()>;
    fn remove_file(&self, rel: &str) -> SyncResult<()>;
    /// Walk all non-internal vault entries (skips `.riddlenote`).
    fn walk(&self) -> SyncResult<Vec<(String, FileStat)>>;
    /// Optional crash injection hook for deterministic crash-recovery tests.
    fn crash_point(&self, _label: &'static str) -> SyncResult<()> {
        Ok(())
    }

    fn exists(&self, rel: &str) -> bool {
        self.stat(rel).ok().flatten().is_some()
    }
}

pub struct RealFs {
    root: PathBuf,
}

impl RealFs {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn resolve(&self, rel: &str) -> SyncResult<PathBuf> {
        if rel.is_empty() {
            return Ok(self.root.clone());
        }
        if rel.starts_with('/') || rel.contains("..") || rel.contains('\0') {
            return Err(SyncError::InvalidPath(rel.to_string()));
        }
        Ok(self.root.join(rel))
    }

    fn metadata_to_stat(meta: &fs::Metadata) -> FileStat {
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64)
            .unwrap_or(0);
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            Some(meta.ino())
        };
        #[cfg(not(unix))]
        let inode = None;

        FileStat {
            size: meta.len(),
            mtime_ns,
            inode,
            is_dir: meta.is_dir(),
            is_symlink: meta.file_type().is_symlink(),
        }
    }

    fn walk_dir_rec(
        root: &Path,
        dir: &Path,
        out: &mut Vec<(String, FileStat)>,
    ) -> SyncResult<()> {
        for entry_res in fs::read_dir(dir)? {
            let entry = entry_res?;
            let path = entry.path();
            let rel_path = path
                .strip_prefix(root)
                .map_err(|e| SyncError::Io(e.to_string()))?;
            let rel_str = rel_path.to_string_lossy().replace('\\', "/");
            let meta = fs::symlink_metadata(&path)?;
            let st = Self::metadata_to_stat(&meta);
            let is_dir = st.is_dir && !st.is_symlink;
            if rel_str == ".riddlenote" || rel_str.starts_with(".riddlenote/") {
                if is_dir {
                    let recurse_allowed = rel_str == ".riddlenote"
                        || rel_str == ".riddlenote/themes"
                        || rel_str.starts_with(".riddlenote/themes/")
                        || rel_str == ".riddlenote/snippets"
                        || rel_str.starts_with(".riddlenote/snippets/");
                    if recurse_allowed {
                        Self::walk_dir_rec(root, &path, out)?;
                    }
                } else if crate::paths::is_allowed_riddlenote_sync_path(&rel_str) {
                    out.push((rel_str, st));
                }
                continue;
            }
            out.push((rel_str, st));
            if is_dir {
                Self::walk_dir_rec(root, &path, out)?;
            }
        }
        Ok(())
    }
}

impl Fs for RealFs {
    fn stat(&self, rel: &str) -> SyncResult<Option<FileStat>> {
        let p = self.resolve(rel)?;
        match fs::symlink_metadata(&p) {
            Ok(m) => Ok(Some(Self::metadata_to_stat(&m))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn read(&self, rel: &str) -> SyncResult<Vec<u8>> {
        let p = self.resolve(rel)?;
        Ok(fs::read(p)?)
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) -> SyncResult<()> {
        let p = self.resolve(rel)?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&p)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    }

    fn mkdir_all(&self, rel: &str) -> SyncResult<()> {
        let p = self.resolve(rel)?;
        fs::create_dir_all(p)?;
        Ok(())
    }

    fn rename_no_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()> {
        let from = self.resolve(from_rel)?;
        let to = self.resolve(to_rel)?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if fs::symlink_metadata(&to).is_ok() {
            return Err(SyncError::Io(format!(
                "refusing to clobber existing target: {to_rel}"
            )));
        }
        fs::rename(from, to)?;
        Ok(())
    }

    fn rename_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()> {
        let from = self.resolve(from_rel)?;
        let to = self.resolve(to_rel)?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(from, to)?;
        Ok(())
    }

    fn remove_file(&self, rel: &str) -> SyncResult<()> {
        let p = self.resolve(rel)?;
        match fs::remove_file(p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn walk(&self) -> SyncResult<Vec<(String, FileStat)>> {
        let mut out = Vec::new();
        if self.root.exists() {
            Self::walk_dir_rec(&self.root, &self.root, &mut out)?;
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

#[derive(Debug, Clone)]
struct SimNode {
    bytes: Vec<u8>,
    mtime_ns: i64,
    inode: u64,
    is_dir: bool,
    is_symlink: bool,
}

/// Deterministic in-memory filesystem for unit tests, offline edit simulation,
/// and crash-point injection.
pub struct SimFs {
    nodes: Mutex<BTreeMap<String, SimNode>>,
    next_inode: AtomicU64,
    clock_ns: AtomicI64,
    crash_target: Mutex<Option<&'static str>>,
}

impl SimFs {
    pub fn new(start_ns: i64) -> Self {
        Self {
            nodes: Mutex::new(BTreeMap::new()),
            next_inode: AtomicU64::new(100),
            clock_ns: AtomicI64::new(start_ns),
            crash_target: Mutex::new(None),
        }
    }

    pub fn with_vault_id(start_ns: i64, vault_id: &str) -> Self {
        let fs = Self::new(start_ns);
        fs.write_bytes(".riddlenote/vault.id", vault_id.as_bytes())
            .expect("write vault.id");
        fs
    }

    pub fn set_clock_ns(&self, ns: i64) {
        self.clock_ns.store(ns, Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta_ms: i64) {
        self.clock_ns
            .fetch_add(delta_ms * 1_000_000, Ordering::SeqCst);
    }

    pub fn set_crash_point(&self, label: Option<&'static str>) {
        *self.crash_target.lock().unwrap() = label;
    }

    fn alloc_inode(&self) -> u64 {
        self.next_inode.fetch_add(1, Ordering::SeqCst)
    }

    fn ensure_parents(map: &mut BTreeMap<String, SimNode>, rel: &str, now_ns: i64, next_inode: &AtomicU64) {
        let parts: Vec<&str> = rel.split('/').collect();
        if parts.len() <= 1 {
            return;
        }
        let mut cur = String::new();
        for seg in &parts[..parts.len() - 1] {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(seg);
            map.entry(cur.clone()).or_insert_with(|| SimNode {
                bytes: Vec::new(),
                mtime_ns: now_ns,
                inode: next_inode.fetch_add(1, Ordering::SeqCst),
                is_dir: true,
                is_symlink: false,
            });
        }
    }

    /// Simulate an in-place external edit (preserves inode, updates bytes + mtime).
    pub fn external_edit_in_place(&self, rel: &str, bytes: &[u8]) {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, rel, now, &self.next_inode);
        if let Some(node) = map.get_mut(rel) {
            node.bytes = bytes.to_vec();
            node.mtime_ns = now;
        } else {
            map.insert(
                rel.to_string(),
                SimNode {
                    bytes: bytes.to_vec(),
                    mtime_ns: now,
                    inode: self.alloc_inode(),
                    is_dir: false,
                    is_symlink: false,
                },
            );
        }
    }

    /// Simulate an editor atomic save (writes new inode at the same path).
    pub fn external_atomic_save(&self, rel: &str, bytes: &[u8]) {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, rel, now, &self.next_inode);
        map.insert(
            rel.to_string(),
            SimNode {
                bytes: bytes.to_vec(),
                mtime_ns: now,
                inode: self.alloc_inode(),
                is_dir: false,
                is_symlink: false,
            },
        );
    }

    /// Simulate an OS rename/move while app is closed (preserves inode & mtime).
    pub fn external_rename(&self, from: &str, to: &str) {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, to, now, &self.next_inode);
        if let Some(node) = map.remove(from) {
            map.insert(to.to_string(), node);
        }
    }

    /// Simulate copying a file then deleting the original (new inode, same content hash).
    pub fn external_copy_move(&self, from: &str, to: &str) {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, to, now, &self.next_inode);
        if let Some(orig) = map.remove(from) {
            map.insert(
                to.to_string(),
                SimNode {
                    bytes: orig.bytes,
                    mtime_ns: now,
                    inode: self.alloc_inode(),
                    is_dir: orig.is_dir,
                    is_symlink: orig.is_symlink,
                },
            );
        }
    }

    pub fn external_delete(&self, rel: &str) {
        let mut map = self.nodes.lock().unwrap();
        map.remove(rel);
    }

    pub fn external_symlink(&self, rel: &str, target: &str) {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, rel, now, &self.next_inode);
        map.insert(
            rel.to_string(),
            SimNode {
                bytes: target.as_bytes().to_vec(),
                mtime_ns: now,
                inode: self.alloc_inode(),
                is_dir: false,
                is_symlink: true,
            },
        );
    }
}

impl Fs for SimFs {
    fn stat(&self, rel: &str) -> SyncResult<Option<FileStat>> {
        let map = self.nodes.lock().unwrap();
        Ok(map.get(rel).map(|n| FileStat {
            size: n.bytes.len() as u64,
            mtime_ns: n.mtime_ns,
            inode: Some(n.inode),
            is_dir: n.is_dir,
            is_symlink: n.is_symlink,
        }))
    }

    fn read(&self, rel: &str) -> SyncResult<Vec<u8>> {
        let map = self.nodes.lock().unwrap();
        map.get(rel)
            .map(|n| n.bytes.clone())
            .ok_or_else(|| SyncError::Io(format!("not found: {rel}")))
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) -> SyncResult<()> {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, rel, now, &self.next_inode);
        let inode = map
            .get(rel)
            .map(|n| n.inode)
            .unwrap_or_else(|| self.alloc_inode());
        map.insert(
            rel.to_string(),
            SimNode {
                bytes: bytes.to_vec(),
                mtime_ns: now,
                inode,
                is_dir: false,
                is_symlink: false,
            },
        );
        Ok(())
    }

    fn mkdir_all(&self, rel: &str) -> SyncResult<()> {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, rel, now, &self.next_inode);
        map.entry(rel.to_string()).or_insert_with(|| SimNode {
            bytes: Vec::new(),
            mtime_ns: now,
            inode: self.alloc_inode(),
            is_dir: true,
            is_symlink: false,
        });
        Ok(())
    }

    fn rename_no_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()> {
        let mut map = self.nodes.lock().unwrap();
        if map.contains_key(to_rel) {
            return Err(SyncError::Io(format!(
                "refusing to clobber existing target: {to_rel}"
            )));
        }
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, to_rel, now, &self.next_inode);
        let node = map
            .remove(from_rel)
            .ok_or_else(|| SyncError::Io(format!("missing rename source: {from_rel}")))?;
        map.insert(to_rel.to_string(), node);
        Ok(())
    }

    fn rename_replace(&self, from_rel: &str, to_rel: &str) -> SyncResult<()> {
        let mut map = self.nodes.lock().unwrap();
        let now = self.clock_ns.load(Ordering::SeqCst);
        Self::ensure_parents(&mut map, to_rel, now, &self.next_inode);
        let node = map
            .remove(from_rel)
            .ok_or_else(|| SyncError::Io(format!("missing rename source: {from_rel}")))?;
        map.insert(to_rel.to_string(), node);
        Ok(())
    }

    fn remove_file(&self, rel: &str) -> SyncResult<()> {
        let mut map = self.nodes.lock().unwrap();
        map.remove(rel);
        Ok(())
    }

    fn walk(&self) -> SyncResult<Vec<(String, FileStat)>> {
        let map = self.nodes.lock().unwrap();
        let mut out = Vec::new();
        for (path, node) in map.iter() {
            if (path == ".riddlenote" || path.starts_with(".riddlenote/"))
                && !crate::paths::is_allowed_riddlenote_sync_path(path)
            {
                continue;
            }
            out.push((
                path.clone(),
                FileStat {
                    size: node.bytes.len() as u64,
                    mtime_ns: node.mtime_ns,
                    inode: Some(node.inode),
                    is_dir: node.is_dir,
                    is_symlink: node.is_symlink,
                },
            ));
        }
        Ok(out)
    }

    fn crash_point(&self, label: &'static str) -> SyncResult<()> {
        let mut target = self.crash_target.lock().unwrap();
        if *target == Some(label) {
            *target = None;
            return Err(SyncError::CrashInjected(label));
        }
        Ok(())
    }
}
