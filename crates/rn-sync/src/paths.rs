use unicode_normalization::UnicodeNormalization;

use crate::{SyncError, SyncResult};

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Normalize a path string into Unicode NFC form.
pub fn normalize_nfc(s: &str) -> String {
    s.nfc().collect()
}

/// Case-insensitive + NFC-normalized collision key for detecting cross-platform
/// filename clashes (macOS/Windows case-folding and NFC/NFD differences).
pub fn casefold_key(rel_path: &str) -> String {
    normalize_nfc(rel_path).to_lowercase()
}

/// Validate a vault-relative POSIX path for cross-platform safety.
/// Rejects absolute paths, `..` traversal, backslashes, NUL bytes,
/// reserved Windows device names, trailing dots/spaces, and `.riddlenote` internals.
pub fn validate_rel_path(rel_path: &str) -> SyncResult<String> {
    if rel_path.is_empty() {
        return Err(SyncError::InvalidPath("empty path".to_string()));
    }
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(SyncError::InvalidPath(format!("absolute path: {rel_path}")));
    }
    if rel_path.contains('\0') || rel_path.contains('\\') {
        return Err(SyncError::InvalidPath(format!(
            "illegal character in path: {rel_path}"
        )));
    }
    // Reject Windows drive prefixes like `C:...`
    if rel_path.len() >= 2 && rel_path.as_bytes()[1] == b':' {
        return Err(SyncError::InvalidPath(format!(
            "drive-qualified path: {rel_path}"
        )));
    }

    let normalized = normalize_nfc(rel_path);
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(SyncError::InvalidPath(format!(
                "unsafe path segment in: {rel_path}"
            )));
        }
        if seg == ".riddlenote" && !is_allowed_riddlenote_sync_path(&normalized) {
            return Err(SyncError::InvalidPath(format!(
                "internal metadata path forbidden: {rel_path}"
            )));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(SyncError::InvalidPath(format!(
                "trailing dot or space invalid on Windows: {rel_path}"
            )));
        }
        if seg
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 0x20)
        {
            return Err(SyncError::InvalidPath(format!(
                "cross-platform forbidden char in: {rel_path}"
            )));
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if WINDOWS_RESERVED.contains(&stem.as_str()) {
            return Err(SyncError::InvalidPath(format!(
                "Windows reserved device name in: {rel_path}"
            )));
        }
        parts.push(seg);
    }

    Ok(parts.join("/"))
}

/// Only these vault-level `.riddlenote/` config/appearance paths are synced across devices.
/// All other `.riddlenote/` internals (`engine.lock`, `vault.id`, `versions/`, `baselines/`,
/// `collab.json`, `plugins/`, etc.) and all other hidden dot-files/folders are ignored.
pub fn is_allowed_riddlenote_sync_path(rel_path: &str) -> bool {
    rel_path == ".riddlenote/settings.json"
        || rel_path.starts_with(".riddlenote/themes/")
        || rel_path.starts_with(".riddlenote/snippets/")
}

/// Returns true if a filename or relative path is a hidden file/folder (other than the
/// allowlisted `.riddlenote/{settings.json, themes/, snippets/}` paths) or an OS/editor
/// temp/backup/WAL artifact that must never be synced or matched as a move target.
pub fn is_ignored_temp_or_backup(rel_path: &str) -> bool {
    let allow_rn = is_allowed_riddlenote_sync_path(rel_path);
    for (idx, seg) in rel_path.split('/').enumerate() {
        if seg == "Thumbs.db" {
            return true;
        }
        if seg.starts_with('.') {
            if idx == 0 && seg == ".riddlenote" && allow_rn {
                // Allow the top-level `.riddlenote` segment for allowlisted paths only;
                // nested dot-files inside themes/snippets are still ignored.
            } else {
                return true;
            }
        }
        if seg.starts_with("~$")
            || seg.starts_with(".#")
            || seg.ends_with('~')
            || seg.ends_with(".tmp")
            || seg.ends_with(".swp")
            || seg.ends_with(".swo")
            || seg.ends_with(".part")
            || seg.ends_with(".crdownload")
            || seg.ends_with(".bak")
        {
            return true;
        }
        // SQLite WAL/SHM sidecars must never be block-synced.
        let lower_seg = seg.to_ascii_lowercase();
        if lower_seg.contains(".sync-conflict-") && lower_seg.ends_with(".rdb") {
            return true;
        }
        if seg.ends_with("-wal") || seg.ends_with("-shm") || seg.ends_with("-journal") {
            return true;
        }
    }
    false
}

/// Deterministic conflict filename for a losing binary/clash version so every
/// replica derives the exact same conflict path.
pub fn deterministic_conflict_name(orig_name: &str, replica_id: &str, mtime_secs: i64) -> String {
    let short_replica: String = replica_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let tag = if short_replica.is_empty() {
        "peer".to_string()
    } else {
        short_replica
    };
    if let Some((stem, ext)) = orig_name.rsplit_once('.') {
        if !stem.is_empty() && !ext.is_empty() {
            return format!("{stem}.sync-conflict-{mtime_secs}-{tag}.{ext}");
        }
    }
    format!("{orig_name}.sync-conflict-{mtime_secs}-{tag}")
}

/// Deterministic `FileId` for a conflict copy so all replicas agree on one ID
/// instead of spawning duplicate conflict files.
pub fn deterministic_conflict_file_id(
    orig_file_id: &str,
    losing_replica_id: &str,
    losing_hash: &str,
) -> String {
    let h = blake3::hash(
        format!("rn-conflict|{orig_file_id}|{losing_replica_id}|{losing_hash}").as_bytes(),
    );
    format!("cf-{}", &hex::encode(h.as_bytes())[..24])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_safety_rejects_traversal_symlinks_and_reserved_names() {
        assert!(validate_rel_path("../secret.md").is_err());
        assert!(validate_rel_path("notes/../../etc/passwd").is_err());
        assert!(validate_rel_path("/abs/path.md").is_err());
        assert!(validate_rel_path("C:foo.md").is_err());
        assert!(validate_rel_path("a\\b.md").is_err());
        assert!(validate_rel_path(".riddlenote/engine.lock").is_err());
        assert!(validate_rel_path("notes/CON.md").is_err());
        assert!(validate_rel_path("notes/nul").is_err());
        assert!(validate_rel_path("notes/trailing.").is_err());
        assert!(validate_rel_path("notes/trailing ").is_err());
        assert!(validate_rel_path("notes/bad:name.md").is_err());

        assert_eq!(
            validate_rel_path("notes/caf\u{0065}\u{0301}.md").unwrap(),
            "notes/caf\u{00e9}.md"
        );
    }

    #[test]
    fn temp_and_wal_files_are_ignored() {
        assert!(is_ignored_temp_or_backup("notes/.note.md.swp"));
        assert!(is_ignored_temp_or_backup("notes/doc.md~"));
        assert!(is_ignored_temp_or_backup("notes/file.tmp"));
        assert!(is_ignored_temp_or_backup("db/tasks.rdb-wal"));
        assert!(is_ignored_temp_or_backup("db/tasks.rdb-shm"));
        assert!(is_ignored_temp_or_backup(".riddlenote/tmp/abc"));
        assert!(!is_ignored_temp_or_backup("notes/project.md"));
        assert!(!is_ignored_temp_or_backup("db/tasks.rdb"));
        assert!(!is_ignored_temp_or_backup(".riddlenote/settings.json"));
        assert!(!is_ignored_temp_or_backup(".riddlenote/themes/nord.css"));
        assert!(!is_ignored_temp_or_backup(".riddlenote/snippets/custom.css"));
        assert!(is_ignored_temp_or_backup(".riddlenote/engine.lock"));
        assert!(is_ignored_temp_or_backup(".riddlenote/plugins/excalidraw/data.json"));
        assert!(is_ignored_temp_or_backup(".hidden.md"));
        assert!(is_ignored_temp_or_backup("notes/.secret/a.md"));
    }

    #[test]
    fn casefold_and_nfc_clash_detection() {
        let nfc = "Notes/Caf\u{00e9}.md";
        let nfd = "notes/cafe\u{0301}.md";
        assert_eq!(casefold_key(nfc), casefold_key(nfd));
    }
}
