use std::fs;
use std::path::Path;

use serde::Serialize;
use typst_layout::PagedDocument;
use typst::syntax::{FileId, RootedPath, Side, VirtualPath, VirtualRoot};
use typst::{World, WorldExt};
use typst_ide::{autocomplete, definition, tooltip, CompletionKind, Definition, IdeWorld, Tooltip};

use super::world::RiddlenoteWorld;

fn collect_vault_files(root: &Path, dir: &Path, out: &mut Vec<FileId>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_vault_files(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if let Ok(vpath) = VirtualPath::new(&rel_str) {
                out.push(FileId::new(RootedPath::new(VirtualRoot::Project, vpath)));
            }
        }
    }
}

impl IdeWorld for RiddlenoteWorld {
    fn upcast(&self) -> &dyn World {
        self
    }

    fn files(&self) -> Vec<FileId> {
        let mut out = Vec::new();
        let root = self.vault_root();
        collect_vault_files(root, root, &mut out);
        out
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstCompletionItem {
    pub label: String,
    pub kind: String,
    pub apply: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstCompletionResult {
    pub from: usize,
    pub items: Vec<TypstCompletionItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstHoverResult {
    pub kind: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstDefinitionResult {
    pub rel_path: String,
    pub line: usize,
    pub column: usize,
}

fn kind_name(kind: &CompletionKind) -> &'static str {
    match kind {
        CompletionKind::Syntax => "keyword",
        CompletionKind::Func => "function",
        CompletionKind::Type => "type",
        CompletionKind::Param => "property",
        CompletionKind::Constant => "constant",
        CompletionKind::Path => "text",
        CompletionKind::Package => "namespace",
        CompletionKind::Label => "variable",
        CompletionKind::Font => "text",
        CompletionKind::Symbol(_) => "constant",
    }
}

fn char_to_byte_offset(text: &str, char_offset: usize) -> usize {
    text.char_indices()
        .nth(char_offset)
        .map(|(b, _)| b)
        .unwrap_or(text.len())
}

fn byte_to_char_offset(text: &str, byte_offset: usize) -> usize {
    text[..byte_offset.min(text.len())].chars().count()
}

#[tauri::command]
pub async fn typst_complete(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    cursor: usize,
    explicit: bool,
    auto_fetch_packages: Option<bool>,
) -> Result<Option<TypstCompletionResult>, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let src = world.source(world.main()).map_err(|e| e.to_string())?;
        let text = src.text();
        let byte_cursor = char_to_byte_offset(text, cursor);
        let warned = world.compile();
        let doc_opt = warned.output.ok();
        let res = autocomplete(&world, doc_opt.as_ref(), &src, byte_cursor, explicit);
        Ok(res.map(|(from_byte, items)| TypstCompletionResult {
            from: byte_to_char_offset(text, from_byte),
            items: items
                .into_iter()
                .map(|c| TypstCompletionItem {
                    kind: kind_name(&c.kind).to_string(),
                    label: c.label.to_string(),
                    apply: c.apply.map(|a| a.to_string()),
                    detail: c.detail.map(|d| d.to_string()),
                })
                .collect(),
        }))
    })
    .await
    .map_err(|e| format!("Typst autocomplete failed: {e}"))?
}

#[tauri::command]
pub async fn typst_hover(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    cursor: usize,
    auto_fetch_packages: Option<bool>,
) -> Result<Option<TypstHoverResult>, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let src = world.source(world.main()).map_err(|e| e.to_string())?;
        let byte_cursor = char_to_byte_offset(src.text(), cursor);
        let doc_opt: Option<PagedDocument> = world.compile().output.ok();
        let res = tooltip(&world, doc_opt.as_ref(), &src, byte_cursor, Side::After)
            .or_else(|| tooltip(&world, doc_opt.as_ref(), &src, byte_cursor, Side::Before));
        Ok(res.map(|t| match t {
            Tooltip::Text(s) => TypstHoverResult {
                kind: "text".to_string(),
                content: s.to_string(),
            },
            Tooltip::Code(s) => TypstHoverResult {
                kind: "code".to_string(),
                content: s.to_string(),
            },
        }))
    })
    .await
    .map_err(|e| format!("Typst hover failed: {e}"))?
}

#[tauri::command]
pub async fn typst_definition(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    cursor: usize,
    auto_fetch_packages: Option<bool>,
) -> Result<Option<TypstDefinitionResult>, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(false);
    tokio::task::spawn_blocking(move || {
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let src = world.source(world.main()).map_err(|e| e.to_string())?;
        let byte_cursor = char_to_byte_offset(src.text(), cursor);
        let doc_opt: Option<PagedDocument> = world.compile().output.ok();
        let def = definition(&world, doc_opt.as_ref(), &src, byte_cursor, Side::After)
            .or_else(|| definition(&world, doc_opt.as_ref(), &src, byte_cursor, Side::Before));
        let Some(def) = def else {
            return Ok(None);
        };
        match def {
            Definition::File(id) => Ok(Some(TypstDefinitionResult {
                rel_path: id.vpath().get_without_slash().to_string(),
                line: 1,
                column: 1,
            })),
            Definition::Span(span) => {
                let Some(id) = span.id() else {
                    return Ok(None);
                };
                let mut line = 1usize;
                let mut column = 1usize;
                if let (Ok(target_src), Some(range)) = (world.source(id), world.range(span)) {
                    if let Some((l, c)) = target_src.lines().byte_to_line_column(range.start) {
                        line = l + 1;
                        column = c + 1;
                    }
                }
                Ok(Some(TypstDefinitionResult {
                    rel_path: id.vpath().get_without_slash().to_string(),
                    line,
                    column,
                }))
            }
            Definition::Std(_) => Ok(None),
        }
    })
    .await
    .map_err(|e| format!("Typst definition failed: {e}"))?
}

#[tauri::command]
pub async fn typst_format(source: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        typstyle_core::Typstyle::new(typstyle_core::Config::default())
            .format_text(source)
            .render()
            .map_err(|e| format!("{e:?}"))
    })
    .await
    .map_err(|e| format!("Typst format failed: {e}"))?
}
