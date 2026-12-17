use std::fs;
use std::time::Instant;

use serde::Serialize;
use typst::diag::{Severity, SourceDiagnostic};
use typst::{World, WorldExt};
use typst_pdf::PdfOptions;
use typst_svg::SvgOptions;

use super::world::{resolve_export_path, RiddlenoteWorld};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstPageSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstDiagnostic {
    pub severity: String,
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstRenderResult {
    pub pages: Vec<String>,
    pub page_sizes: Vec<TypstPageSize>,
    pub diagnostics: Vec<TypstDiagnostic>,
    pub compile_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstExportResult {
    pub files: Vec<String>,
    pub page_count: usize,
}

fn map_diagnostics(world: &RiddlenoteWorld, list: &[SourceDiagnostic]) -> Vec<TypstDiagnostic> {
    list.iter()
        .map(|d| {
            let severity = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            }
            .to_string();
            let mut line = 1usize;
            let mut column = 1usize;
            let mut end_line = 1usize;
            let mut end_column = 1usize;
            let mut file = None;

            if let Some(id) = d.span.id() {
                file = Some(id.vpath().get_without_slash().to_string());
                if let (Ok(src), Some(range)) = (world.source(id), world.range(d.span)) {
                    let lines = src.lines();
                    if let Some((l, c)) = lines.byte_to_line_column(range.start) {
                        line = l + 1;
                        column = c + 1;
                    }
                    if let Some((l, c)) = lines.byte_to_line_column(range.end) {
                        end_line = l + 1;
                        end_column = c + 1;
                    }
                }
            }
            TypstDiagnostic {
                severity,
                message: d.message.to_string(),
                line,
                column,
                end_line,
                end_column,
                file,
            }
        })
        .collect()
}

#[tauri::command]
pub async fn typst_render_svg(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstRenderResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let warned = world.compile();
        let mut diagnostics = map_diagnostics(&world, &warned.warnings);
        match warned.output {
            Ok(doc) => {
                let opts = SvgOptions::default();
                let doc_pages = doc.pages();
                let mut pages = Vec::with_capacity(doc_pages.len());
                let mut page_sizes = Vec::with_capacity(doc_pages.len());
                for page in doc_pages {
                    let size = page.frame.size();
                    page_sizes.push(TypstPageSize {
                        width: size.x.to_pt(),
                        height: size.y.to_pt(),
                    });
                    pages.push(typst_svg::svg(page, &opts));
                }
                Ok(TypstRenderResult {
                    pages,
                    page_sizes,
                    diagnostics,
                    compile_ms: started.elapsed().as_millis() as u64,
                })
            }
            Err(errs) => {
                diagnostics.extend(map_diagnostics(&world, &errs));
                Ok(TypstRenderResult {
                    pages: Vec::new(),
                    page_sizes: Vec::new(),
                    diagnostics,
                    compile_ms: started.elapsed().as_millis() as u64,
                })
            }
        }
    })
    .await
    .map_err(|e| format!("Typst worker failed: {e}"))?
}

#[tauri::command]
pub async fn typst_export_pdf(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    out_path: String,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstExportResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        let dest = resolve_export_path(&out_path)?;
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let warned = world.compile();
        let doc = warned.output.map_err(|errs| {
            errs.iter()
                .map(|e| e.message.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let pdf_bytes = typst_pdf::pdf(&doc, &PdfOptions::default()).map_err(|errs| {
            errs.iter()
                .map(|e| e.message.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        fs::write(&dest, pdf_bytes).map_err(|e| e.to_string())?;
        Ok(TypstExportResult {
            files: vec![dest.to_string_lossy().to_string()],
            page_count: doc.pages().len(),
        })
    })
    .await
    .map_err(|e| format!("Typst PDF export failed: {e}"))?
}

#[tauri::command]
pub async fn typst_export_svg(
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    out_path: String,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstExportResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        let dest = resolve_export_path(&out_path)?;
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let warned = world.compile();
        let doc = warned.output.map_err(|errs| {
            errs.iter()
                .map(|e| e.message.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let opts = SvgOptions::default();
        let mut written = Vec::new();
        let doc_pages = doc.pages();
        if doc_pages.len() <= 1 {
            let svg = doc_pages
                .first()
                .map(|p| typst_svg::svg(p, &opts))
                .unwrap_or_default();
            fs::write(&dest, svg).map_err(|e| e.to_string())?;
            written.push(dest.to_string_lossy().to_string());
        } else {
            let stem = dest
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document");
            let parent = dest.parent().unwrap_or_else(|| std::path::Path::new("."));
            for (idx, page) in doc_pages.iter().enumerate() {
                let page_path = parent.join(format!("{stem}-{}.svg", idx + 1));
                fs::write(&page_path, typst_svg::svg(page, &opts)).map_err(|e| e.to_string())?;
                written.push(page_path.to_string_lossy().to_string());
            }
        }
        Ok(TypstExportResult {
            files: written,
            page_count: doc_pages.len(),
        })
    })
    .await
    .map_err(|e| format!("Typst SVG export failed: {e}"))?
}
