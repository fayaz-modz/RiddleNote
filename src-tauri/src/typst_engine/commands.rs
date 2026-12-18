use std::fs;
use std::time::Instant;

use serde::Serialize;
use tauri::AppHandle;
use typst::diag::{Severity, SourceDiagnostic};
use typst::layout::{Frame, FrameItem, Point, Transform};
use typst::model::Destination;
use typst::{World, WorldExt};
use typst::introspection::Introspector;
use typst_pdf::PdfOptions;
use typst_svg::SvgOptions;

use super::world::{resolve_export_path, RiddlenoteWorld};

fn write_export_bytes(app: &AppHandle, out_path: &str, bytes: &[u8]) -> Result<String, String> {
    if out_path.starts_with("content://") {
        crate::android_storage::write_content_uri(app, out_path, bytes)?;
        return Ok(out_path.to_string());
    }
    let dest = resolve_export_path(out_path)?;
    fs::write(&dest, bytes).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().to_string())
}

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
pub struct TypstTextSpan {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub size: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstLink {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub url: Option<String>,
    pub target_page: Option<usize>,
    pub target_x: Option<f64>,
    pub target_y: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstRenderResult {
    pub pages: Vec<String>,
    pub page_sizes: Vec<TypstPageSize>,
    pub page_text: Vec<Vec<TypstTextSpan>>,
    pub page_links: Vec<Vec<TypstLink>>,
    pub diagnostics: Vec<TypstDiagnostic>,
    pub compile_ms: u64,
}

fn collect_frame_text(frame: &Frame, tf: Transform, out: &mut Vec<TypstTextSpan>) {
    for (pos, item) in frame.items() {
        let item_tf = tf.pre_concat(Transform::translate(pos.x, pos.y));
        match item {
            FrameItem::Group(group) => {
                collect_frame_text(&group.frame, item_tf.pre_concat(group.transform), out);
            }
            FrameItem::Text(text) => {
                let s = text.text.as_str();
                if s.is_empty() {
                    continue;
                }
                let origin = typst::layout::Point::zero().transform(item_tf);
                out.push(TypstTextSpan {
                    x: origin.x.to_pt(),
                    y: origin.y.to_pt(),
                    width: text.width().to_pt(),
                    size: text.size.to_pt(),
                    text: s.to_string(),
                });
            }
            _ => {}
        }
    }
}

fn collect_frame_links(
    frame: &Frame,
    tf: Transform,
    introspector: &typst_layout::PagedIntrospector,
    out: &mut Vec<TypstLink>,
) {
    for (pos, item) in frame.items() {
        let item_tf = tf.pre_concat(Transform::translate(pos.x, pos.y));
        match item {
            FrameItem::Group(group) => {
                collect_frame_links(
                    &group.frame,
                    item_tf.pre_concat(group.transform),
                    introspector,
                    out,
                );
            }
            FrameItem::Link(dest, size) => {
                let p0 = Point::zero().transform(item_tf);
                let p1 = Point::new(size.x, size.y).transform(item_tf);
                let x = p0.x.to_pt().min(p1.x.to_pt());
                let y = p0.y.to_pt().min(p1.y.to_pt());
                let width = (p1.x.to_pt() - p0.x.to_pt()).abs();
                let height = (p1.y.to_pt() - p0.y.to_pt()).abs();
                if width <= 0.0 || height <= 0.0 {
                    continue;
                }
                match dest {
                    Destination::Url(url) => {
                        out.push(TypstLink {
                            x,
                            y,
                            width,
                            height,
                            url: Some(url.as_str().to_string()),
                            target_page: None,
                            target_x: None,
                            target_y: None,
                        });
                    }
                    Destination::Position(p) => {
                        out.push(TypstLink {
                            x,
                            y,
                            width,
                            height,
                            url: None,
                            target_page: Some(p.page.get().saturating_sub(1)),
                            target_x: Some(p.point.x.to_pt()),
                            target_y: Some(p.point.y.to_pt()),
                        });
                    }
                    Destination::Location(loc) => {
                        if let Some(p) = introspector.position(*loc) {
                            out.push(TypstLink {
                                x,
                                y,
                                width,
                                height,
                                url: None,
                                target_page: Some(p.page.get().saturating_sub(1)),
                                target_x: Some(p.point.x.to_pt()),
                                target_y: Some(p.point.y.to_pt()),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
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
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstRenderResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let world = RiddlenoteWorld::new_with_app(
            &vault_path,
            &rel_path,
            source_override,
            auto_fetch,
            Some(app),
        )?;
        let warned = world.compile();
        let mut diagnostics = map_diagnostics(&world, &warned.warnings);
        match warned.output {
            Ok(doc) => {
                let opts = SvgOptions::default();
                let doc_pages = doc.pages();
                let introspector = doc.introspector();
                let mut pages = Vec::with_capacity(doc_pages.len());
                let mut page_sizes = Vec::with_capacity(doc_pages.len());
                let mut page_text = Vec::with_capacity(doc_pages.len());
                let mut page_links = Vec::with_capacity(doc_pages.len());
                for page in doc_pages {
                    let size = page.frame.size();
                    page_sizes.push(TypstPageSize {
                        width: size.x.to_pt(),
                        height: size.y.to_pt(),
                    });
                    let mut spans = Vec::new();
                    collect_frame_text(&page.frame, Transform::identity(), &mut spans);
                    page_text.push(spans);
                    let mut links = Vec::new();
                    collect_frame_links(
                        &page.frame,
                        Transform::identity(),
                        introspector,
                        &mut links,
                    );
                    page_links.push(links);
                    pages.push(typst_svg::svg(page, &opts));
                }
                Ok(TypstRenderResult {
                    pages,
                    page_sizes,
                    page_text,
                    page_links,
                    diagnostics,
                    compile_ms: started.elapsed().as_millis() as u64,
                })
            }
            Err(errs) => {
                diagnostics.extend(map_diagnostics(&world, &errs));
                Ok(TypstRenderResult {
                    pages: Vec::new(),
                    page_sizes: Vec::new(),
                    page_text: Vec::new(),
                    page_links: Vec::new(),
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
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    out_path: String,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstExportResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    let (pdf_bytes, page_count) = tokio::task::spawn_blocking(move || {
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
        Ok::<_, String>((pdf_bytes, doc.pages().len()))
    })
    .await
    .map_err(|e| format!("Typst PDF export failed: {e}"))??;
    let written = write_export_bytes(&app, &out_path, &pdf_bytes)?;
    Ok(TypstExportResult {
        files: vec![written],
        page_count,
    })
}

#[tauri::command]
pub async fn typst_export_svg(
    app: AppHandle,
    vault_path: String,
    rel_path: String,
    source_override: Option<String>,
    out_path: String,
    auto_fetch_packages: Option<bool>,
) -> Result<TypstExportResult, String> {
    let auto_fetch = auto_fetch_packages.unwrap_or(true);
    let svgs = tokio::task::spawn_blocking(move || {
        let world = RiddlenoteWorld::new(&vault_path, &rel_path, source_override, auto_fetch)?;
        let warned = world.compile();
        let doc = warned.output.map_err(|errs| {
            errs.iter()
                .map(|e| e.message.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        })?;
        let opts = SvgOptions::default();
        let out: Vec<String> = doc
            .pages()
            .iter()
            .map(|p| typst_svg::svg(p, &opts))
            .collect();
        Ok::<_, String>(out)
    })
    .await
    .map_err(|e| format!("Typst SVG export failed: {e}"))??;

    let page_count = svgs.len();
    let mut written = Vec::new();
    if out_path.starts_with("content://") || svgs.len() <= 1 {
        let svg = svgs.into_iter().next().unwrap_or_default();
        let saved = write_export_bytes(&app, &out_path, svg.as_bytes())?;
        written.push(saved);
    } else {
        let dest = resolve_export_path(&out_path)?;
        let stem = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let parent = dest.parent().unwrap_or_else(|| std::path::Path::new("."));
        for (idx, svg) in svgs.iter().enumerate() {
            let page_path = parent.join(format!("{stem}-{}.svg", idx + 1));
            fs::write(&page_path, svg).map_err(|e| e.to_string())?;
            written.push(page_path.to_string_lossy().to_string());
        }
    }
    Ok(TypstExportResult {
        files: written,
        page_count,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TypstInitResult {
    pub dir: String,
    pub entrypoint: String,
}

fn parse_template_manifest(toml_str: &str) -> (String, String) {
    let mut in_template = false;
    let mut path = "template".to_string();
    let mut entrypoint = "main.typ".to_string();
    for raw_line in toml_str.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_template = line == "[template]";
            continue;
        }
        if !in_template || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if key == "path" && !val.is_empty() {
                path = val.to_string();
            } else if key == "entrypoint" && !val.is_empty() {
                entrypoint = val.to_string();
            }
        }
    }
    (path, entrypoint)
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn typst_init_template(
    app: AppHandle,
    vault_path: String,
    spec: String,
    target_dir: Option<String>,
) -> Result<TypstInitResult, String> {
    tokio::task::spawn_blocking(move || {
        use std::str::FromStr;
        use typst::syntax::package::{PackageSpec, VersionlessPackageSpec};

        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("Package spec cannot be empty (e.g. @preview/charged-ieee)".to_string());
        }
        let packages = super::world::build_packages_with_progress(true, Some(app));
        let full_spec = if let Ok(s) = PackageSpec::from_str(trimmed) {
            s
        } else {
            let vless = VersionlessPackageSpec::from_str(trimmed)
                .map_err(|e| format!("Invalid package spec '{trimmed}': {e}"))?;
            let version = packages
                .latest_version(&vless)
                .map_err(|e| format!("Could not resolve latest version for '{trimmed}': {e}"))?;
            PackageSpec {
                namespace: vless.namespace,
                name: vless.name,
                version,
            }
        };

        let root = packages
            .obtain(&full_spec)
            .map_err(|e| format!("Failed to fetch package {full_spec}: {e}"))?;
        let pkg_dir = root.path();
        let manifest_str = fs::read_to_string(pkg_dir.join("typst.toml"))
            .map_err(|e| format!("Missing typst.toml in {full_spec}: {e}"))?;
        let (tpl_path, entrypoint) = parse_template_manifest(&manifest_str);
        let tpl_src = pkg_dir.join(&tpl_path);
        if !tpl_src.is_dir() {
            return Err(format!("Package {full_spec} does not provide a template directory"));
        }

        let dir_rel = target_dir
            .map(|d| d.trim().trim_matches('/').replace('\\', "/"))
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| full_spec.name.to_string());
        if dir_rel.contains("..") {
            return Err("Invalid target directory".to_string());
        }
        let dest_dir = std::path::Path::new(&vault_path).join(&dir_rel);
        if dest_dir.exists() {
            return Err(format!("Directory '{dir_rel}' already exists"));
        }
        copy_dir_recursive(&tpl_src, &dest_dir)?;
        let entry_rel = format!("{dir_rel}/{}", entrypoint.trim_start_matches('/'));
        Ok(TypstInitResult {
            dir: dir_rel,
            entrypoint: entry_rel,
        })
    })
    .await
    .map_err(|e| format!("Typst init failed: {e}"))?
}
