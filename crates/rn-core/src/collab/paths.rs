//! Share path algebra — the single statement of how a Share maps between
//! vault-relative paths and the share-relative paths on the wire.
//!
//! The TypeScript sibling is `src/lib/collab/sharePaths.ts`. Case table:
//!
//!   scope  | owner              | receiver
//!   -------+--------------------+----------------------------
//!   vault  | ""                 | local_root
//!   folder | target_path        | local_root
//!   file   | ""                 | local_root
//!
//! Preserved intentional differences from the TypeScript implementation:
//! - Receiver folder/vault: TypeScript falls back to `targetPath` when
//!   `localRoot` is empty (pre-mount UI matching); Rust returns `local_root`
//!   only. For vault shares `target_path` is "" so the answers coincide.
//! - Cleaning order: Rust `clean_rel` strips leading/trailing `/` first,
//!   then converts `\` to `/`. TypeScript `cleanScopePath` converts first,
//!   then strips. Edge inputs with backslashes at the ends can therefore
//!   differ. Both orders are preserved verbatim.
//!
//! Edge cases preserved as-is: empty root means the whole vault; a vault
//! path equal to the root maps to `None` in `vault_rel_to_share_rel`.

use std::path::PathBuf;

use super::types::{ShareEntry, ShareScope};

pub fn clean_rel(path: &str) -> String {
    path.trim_matches('/').replace('\\', "/")
}

pub fn local_root_for_share(share: &ShareEntry, local_node_id: &str) -> String {
    if share.owner_node_id == local_node_id {
        match share.scope {
            ShareScope::Folder => clean_rel(&share.target_path),
            ShareScope::Vault | ShareScope::File => String::new(),
        }
    } else {
        clean_rel(&share.local_root)
    }
}

pub fn effective_vault_scope_path(share: &ShareEntry, local_node_id: &str) -> String {
    let root = local_root_for_share(share, local_node_id);
    if share.scope == ShareScope::File {
        let target = clean_rel(&share.target_path);
        if root.is_empty() {
            target
        } else if target.is_empty() {
            root
        } else {
            format!("{root}/{target}")
        }
    } else {
        root
    }
}

pub fn share_base_dir(vault_path: &str, share: &ShareEntry, local_node_id: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(vault_path)
        .canonicalize()
        .map_err(|e| format!("Invalid vault path \"{vault_path}\": {e}"))?;
    let local_root = local_root_for_share(share, local_node_id);
    Ok(if local_root.is_empty() {
        root
    } else {
        root.join(&local_root)
    })
}

pub fn vault_rel_to_share_rel(
    share: &ShareEntry,
    local_node_id: &str,
    vault_rel: &str,
) -> Option<String> {
    let clean = clean_rel(vault_rel);
    if clean.is_empty() {
        return None;
    }
    let root = local_root_for_share(share, local_node_id);
    let rel_in_root = if root.is_empty() {
        clean
    } else if clean == root {
        return None;
    } else if let Some(rest) = clean.strip_prefix(&format!("{root}/")) {
        rest.to_string()
    } else {
        return None;
    };
    if share.scope == ShareScope::File {
        let target = clean_rel(&share.target_path);
        if rel_in_root != target {
            return None;
        }
    }
    Some(rel_in_root)
}

pub fn share_rel_to_vault_rel(
    share: &ShareEntry,
    local_node_id: &str,
    share_rel: &str,
) -> String {
    let local_root = local_root_for_share(share, local_node_id);
    let clean = clean_rel(share_rel);
    if local_root.is_empty() {
        clean
    } else if clean.is_empty() {
        local_root
    } else {
        format!("{local_root}/{clean}")
    }
}


pub fn is_json_rel_path(rel_path: &str) -> bool {
    let ext = std::path::Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(ext.as_str(), "json" | "excalidraw")
}

pub(crate) fn path_matches_delete(rel_path: &str, del_path: &str, is_dir: bool) -> bool {
    rel_path == del_path || (is_dir && rel_path.starts_with(&format!("{del_path}/")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collab::types::ShareScope;

    fn sample_share(scope: ShareScope, target: &str, local_root: &str) -> ShareEntry {
        ShareEntry {
            id: "s1".to_string(),
            name: "Shared".to_string(),
            scope,
            target_path: target.to_string(),
            local_root: local_root.to_string(),
            owner_node_id: "owner".to_string(),
            owner_name: "Owner".to_string(),
            owner_author_id: String::new(),
            namespace_id: String::new(),
            doc_ticket: String::new(),
            peers: Vec::new(),
            topic_id: String::new(),
            share_media: false,
            created_at: 0,
            removed_peers: Vec::new(),
        }
    }

    #[test]
    fn share_rel_roundtrips_for_owner_and_receiver() {
        let share = sample_share(ShareScope::Folder, "Projects/Alpha", "Mounted/Alpha");
        assert_eq!(
            vault_rel_to_share_rel(&share, "owner", "Projects/Alpha/note.md"),
            Some("note.md".to_string())
        );
        assert_eq!(
            share_rel_to_vault_rel(&share, "peer", "note.md"),
            "Mounted/Alpha/note.md".to_string()
        );
        assert_eq!(vault_rel_to_share_rel(&share, "peer", "Other/note.md"), None);
    }
}
