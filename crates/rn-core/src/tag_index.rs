use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagIndexStatus {
    pub state: String,
    pub indexed: usize,
    pub total: usize,
    pub tag_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedTagRow {
    pub tag: String,
    pub count: usize,
}

fn index_db_path(vault_path: &str) -> Result<PathBuf, String> {
    let dir = Path::new(vault_path).join(".riddlenote");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("index.db"))
}

fn open_index_db(vault_path: &str) -> Result<Connection, String> {
    let path = index_db_path(vault_path)?;
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS note_tags (
            rel_path TEXT NOT NULL,
            tag TEXT NOT NULL,
            source TEXT NOT NULL DEFAULT 'inline'
        );
        CREATE INDEX IF NOT EXISTS idx_note_tags_tag ON note_tags(tag, rel_path);
        CREATE INDEX IF NOT EXISTS idx_note_tags_path ON note_tags(rel_path);",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn normalize_tag(raw: &str) -> String {
    let s = raw
        .trim()
        .trim_start_matches('#')
        .trim()
        .trim_matches('/')
        .trim_end_matches(|c: char| matches!(c, '.' | ',' | ':' | ';' | '!' | '?'))
        .to_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut prev_slash = false;
    for ch in s.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

fn extract_tags_from_markdown(content: &str) -> Vec<(String, &'static str)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let mut lines = content.lines().peekable();
    let mut in_fence = false;

    if let Some(first) = lines.peek() {
        if first.trim() == "---" {
            lines.next();
            let mut in_tags_list = false;
            for line in lines.by_ref() {
                let trimmed = line.trim();
                if trimmed == "---" || trimmed == "..." {
                    break;
                }
                if in_tags_list {
                    if let Some(item) = trimmed.strip_prefix("- ") {
                        let t = normalize_tag(item);
                        if !t.is_empty() && seen.insert(t.clone()) {
                            out.push((t, "frontmatter"));
                        }
                        continue;
                    }
                    in_tags_list = false;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    let key = k.trim().to_lowercase();
                    if key == "tag" || key == "tags" {
                        let val = v.trim();
                        if val.is_empty() {
                            in_tags_list = true;
                        } else {
                            let inner = val.trim_start_matches('[').trim_end_matches(']');
                            for part in inner.split(|c: char| c == ',' || c.is_whitespace()) {
                                let t = normalize_tag(part.trim_matches('"').trim_matches('\''));
                                if !t.is_empty() && seen.insert(t.clone()) {
                                    out.push((t, "frontmatter"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut in_html_raw: Option<&'static str> = None;

    for line in lines {
        let trimmed = line.trim();
        if in_html_raw.is_none() && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut inline_code_ticks: usize = 0;
        let mut in_html_tag = false;
        let bytes = line.as_bytes();
        let lower = line.to_ascii_lowercase();
        let lower_bytes = lower.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(close) = in_html_raw {
                if lower_bytes[i..].starts_with(close.as_bytes()) {
                    i += close.len();
                    in_html_raw = None;
                } else {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'`' {
                let mut count = 0usize;
                while i + count < bytes.len() && bytes[i + count] == b'`' {
                    count += 1;
                }
                if inline_code_ticks == 0 {
                    inline_code_ticks = count;
                } else if count == inline_code_ticks {
                    inline_code_ticks = 0;
                }
                i += count;
                continue;
            }
            if inline_code_ticks > 0 {
                i += 1;
                continue;
            }
            if lower_bytes[i..].starts_with(b"<!--") {
                in_html_raw = Some("-->");
                i += 4;
                continue;
            }
            if lower_bytes[i..].starts_with(b"<script") {
                in_html_raw = Some("</script>");
                i += 7;
                continue;
            }
            if lower_bytes[i..].starts_with(b"<style") {
                in_html_raw = Some("</style>");
                i += 6;
                continue;
            }
            if bytes[i] == b'<' {
                in_html_tag = true;
                i += 1;
                continue;
            }
            if in_html_tag {
                if bytes[i] == b'>' {
                    in_html_tag = false;
                }
                i += 1;
                continue;
            }
            if bytes[i] == b'#'
                && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'(')
            {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'_' | b'-' | b'/'))
                {
                    end += 1;
                }
                if end > start {
                    let candidate = &line[start..end];
                    if candidate.chars().any(|c| c.is_ascii_alphabetic()) {
                        let t = normalize_tag(candidate);
                        if !t.is_empty() && seen.insert(t.clone()) {
                            out.push((t, "inline"));
                        }
                    }
                }
                i = end;
                continue;
            }
            i += 1;
        }
    }
    out
}

fn collect_note_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_note_files(root, &path, out);
        } else if name.to_lowercase().ends_with(".md") {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

/// Receives ("vault-index-status", status) notifications, if the host wants them.
pub type IndexEventSink = Arc<dyn Fn(&str, TagIndexStatus) + Send + Sync>;

fn count_distinct_tags(conn: &Connection) -> usize {
    conn.query_row("SELECT COUNT(DISTINCT tag) FROM note_tags", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0) as usize
}

pub async fn vault_index_rebuild(sink: Option<IndexEventSink>, vault_path: String) -> Result<TagIndexStatus, String> {
    let app_for_task = sink;
    tokio::task::spawn_blocking(move || {
        let emit_status = |status: TagIndexStatus| {
            if let Some(sink) = &app_for_task {
                sink("vault-index-status", status);
            }
        };
        let root = Path::new(&vault_path);
        let mut files = Vec::new();
        collect_note_files(root, root, &mut files);
        let total = files.len();
        emit_status(TagIndexStatus {
                state: "indexing".to_string(),
                indexed: 0,
                total,
                tag_count: 0,
            });
        let mut conn = open_index_db(&vault_path)?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM note_tags", []).map_err(|e| e.to_string())?;
        let mut stmt = tx
            .prepare("INSERT INTO note_tags(rel_path, tag, source) VALUES(?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        for (idx, rel) in files.iter().enumerate() {
            if let Ok(content) = fs::read_to_string(root.join(rel)) {
                for (tag, source) in extract_tags_from_markdown(&content) {
                    let _ = stmt.execute(params![rel, tag, source]);
                }
            }
            if (idx + 1) % 50 == 0 || idx + 1 == total {
                emit_status(TagIndexStatus {
                        state: "indexing".to_string(),
                        indexed: idx + 1,
                        total,
                        tag_count: 0,
                    });
            }
        }
        drop(stmt);
        tx.commit().map_err(|e| e.to_string())?;
        let tag_count = count_distinct_tags(&conn);
        let status = TagIndexStatus {
            state: "idle".to_string(),
            indexed: total,
            total,
            tag_count,
        };
        emit_status(status.clone());
        Ok(status)
    })
    .await
    .map_err(|e| format!("Tag index worker failed: {e}"))?
}

pub fn vault_index_update_file(
    sink: Option<IndexEventSink>,
    vault_path: String,
    rel_path: String,
    content: String,
) -> Result<usize, String> {
    let mut conn = open_index_db(&vault_path)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM note_tags WHERE rel_path = ?1", params![rel_path])
        .map_err(|e| e.to_string())?;
    if rel_path.to_lowercase().ends_with(".md") {
        let mut stmt = tx
            .prepare("INSERT INTO note_tags(rel_path, tag, source) VALUES(?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        for (tag, source) in extract_tags_from_markdown(&content) {
            let _ = stmt.execute(params![rel_path, tag, source]);
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    let tag_count = count_distinct_tags(&conn);
    if let Some(sink_fn) = &sink { sink_fn("vault-index-status", TagIndexStatus {
            state: "idle".to_string(),
            indexed: 1,
            total: 1,
            tag_count,
        }); }
    Ok(tag_count)
}

pub fn vault_index_remove_file(
    sink: Option<IndexEventSink>,
    vault_path: String,
    rel_path: String,
) -> Result<usize, String> {
    let conn = open_index_db(&vault_path)?;
    conn.execute("DELETE FROM note_tags WHERE rel_path = ?1", params![rel_path])
        .map_err(|e| e.to_string())?;
    let tag_count = count_distinct_tags(&conn);
    if let Some(sink_fn) = &sink { sink_fn("vault-index-status", TagIndexStatus {
            state: "idle".to_string(),
            indexed: 0,
            total: 0,
            tag_count,
        }); }
    Ok(tag_count)
}

pub fn vault_index_query_tags(
    vault_path: String,
    prefix: Option<String>,
) -> Result<Vec<IndexedTagRow>, String> {
    let conn = open_index_db(&vault_path)?;
    let mut rows_out = Vec::new();
    if let Some(pref) = prefix.map(|p| normalize_tag(&p)).filter(|p| !p.is_empty()) {
        let like = format!("{pref}%");
        let mut stmt = conn
            .prepare(
                "SELECT tag, COUNT(*) as cnt FROM note_tags
                 WHERE tag LIKE ?1
                 GROUP BY tag
                 ORDER BY cnt DESC, tag ASC",
            )
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map(params![like], |r| {
                Ok(IndexedTagRow {
                    tag: r.get(0)?,
                    count: r.get::<_, i64>(1)? as usize,
                })
            })
            .map_err(|e| e.to_string())?;
        for row in iter.flatten() {
            rows_out.push(row);
        }
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT tag, COUNT(*) as cnt FROM note_tags
                 GROUP BY tag
                 ORDER BY cnt DESC, tag ASC",
            )
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([], |r| {
                Ok(IndexedTagRow {
                    tag: r.get(0)?,
                    count: r.get::<_, i64>(1)? as usize,
                })
            })
            .map_err(|e| e.to_string())?;
        for row in iter.flatten() {
            rows_out.push(row);
        }
    }
    Ok(rows_out)
}
