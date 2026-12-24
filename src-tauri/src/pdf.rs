use base64::{Engine as _, engine::general_purpose::STANDARD};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, RenderContent, SoftMask, interpret_page,
};
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_syntax::Pdf;
use hayro::kurbo::{Affine, BezPath, Point, Rect as KurboRect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};
use serde::Serialize;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use rn_core::vault::resolve_scoped_path;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfInfo {
    pub page_count: usize,
    pub title: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfPageImage {
    pub width_pts: f64,
    pub height_pts: f64,
    pub png_base64: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfTextMatch {
    pub page: usize,
    pub text: String,
    /// Normalized [x0, y0, x1, y1] rects in rendered-page space (top-left origin).
    pub rects: Vec<[f64; 4]>,
}

#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PdfAnnotation {
    pub id: String,
    pub page: usize,
    pub rects: Vec<[f64; 4]>,
    pub color: [f32; 3],
    pub contents: Option<String>,
}

fn read_pdf_bytes(vault_path: &str, rel_path: &str) -> Result<(PathBuf, Vec<u8>), String> {
    let path = resolve_scoped_path(vault_path, rel_path)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("Could not read {rel_path}: {e}"))?;
    Ok((path, bytes))
}

fn decode_pdf_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[tauri::command]
pub async fn pdf_info(vault_path: String, rel_path: String) -> Result<PdfInfo, String> {
    let (_path, bytes) = read_pdf_bytes(&vault_path, &rel_path)?;
    if let Ok(doc) = Document::load_from(Cursor::new(&bytes)) {
        let title = doc
            .trailer
            .get(b"Info")
            .ok()
            .and_then(|info| doc.get_object(info.as_reference().ok()?).ok())
            .and_then(|obj| obj.as_dict().ok())
            .and_then(|dict| dict.get(b"Title").ok())
            .and_then(|t| t.as_str().ok())
            .map(|b| decode_pdf_text(b))
            .filter(|t| !t.trim().is_empty());
        return Ok(PdfInfo { page_count: doc.get_pages().len(), title });
    }
    let pdf = Pdf::new(bytes).map_err(|e| format!("Could not open PDF: {e:?}"))?;
    Ok(PdfInfo { page_count: pdf.pages().len(), title: None })
}

#[tauri::command]
pub async fn pdf_render_page(
    vault_path: String,
    rel_path: String,
    page: usize,
    scale: f32,
) -> Result<PdfPageImage, String> {
    let (_path, bytes) = read_pdf_bytes(&vault_path, &rel_path)?;
    let pdf = Pdf::new(bytes).map_err(|e| format!("Could not open PDF: {e:?}"))?;
    let page_obj = pdf
        .pages()
        .get(page)
        .ok_or_else(|| format!("Page {page} out of range"))?;
    let (width_pts, height_pts) = page_obj.render_dimensions();
    let cache = RenderCache::new();
    let rendered = render(
        page_obj,
        &cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale.clamp(0.05, 4.0),
            y_scale: scale.clamp(0.05, 4.0),
            bg_color: WHITE,
        },
    );
    let png = rendered.into_png().map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(PdfPageImage {
        width_pts: width_pts as f64,
        height_pts: height_pts as f64,
        png_base64: STANDARD.encode(png),
    })
}

/* ---------------- text extraction (search) ---------------- */

#[derive(Clone)]
struct GlyphInfo {
    text: String,
    x: f64,
    y: f64,
    em: f64,
    run: usize,
}

#[derive(Default)]
struct TextExtractor {
    width: f64,
    height: f64,
    run_counter: usize,
    glyphs: Vec<GlyphInfo>,
}

impl TextExtractor {
    fn glyph_widths(&self) -> Vec<f64> {
        let mut widths: Vec<f64> = Vec::with_capacity(self.glyphs.len());
        for (i, g) in self.glyphs.iter().enumerate() {
            let mut w: Option<f64> = None;
            for next in self.glyphs.iter().skip(i + 1) {
                if next.run != g.run {
                    break;
                }
                if (next.y - g.y).abs() < 1.0 && next.x > g.x {
                    w = Some(next.x - g.x);
                    break;
                }
            }
            widths.push(w.unwrap_or_else(|| (g.em * 0.55).max(1.0)));
        }
        widths
    }
}

impl Device<'_> for TextExtractor {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}

    fn push_clip_path(&mut self, _: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(&mut self, glyph_run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        self.run_counter += 1;
        let run = self.run_counter;
        // Same flip as hayro's extract_html example: PDF y-up → top-left origin.
        let flip = Affine::translate((0.0, self.height)) * Affine::scale_non_uniform(1.0, -1.0);
        let base = flip * props.transform;
        for glyph in glyph_run.glyphs() {
            let text = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            if text.is_empty() {
                continue;
            }
            let transform = base * glyph.transform();
            let origin = transform * Point::ZERO;
            let up = transform * Point::new(0.0, 1.0);
            let em = ((up - origin).x.powi(2) + (up - origin).y.powi(2)).sqrt();
            self.glyphs.push(GlyphInfo {
                text,
                x: origin.x,
                y: origin.y,
                em: if em > 0.0 { em } else { 10.0 },
                run,
            });
        }
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}

    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
}

fn extract_page_glyphs(pdf: &Pdf, page_index: usize) -> Result<(f64, f64, Vec<GlyphInfo>), String> {
    let page = pdf
        .pages()
        .get(page_index)
        .ok_or_else(|| format!("Page {page_index} out of range"))?;
    let (width, height) = page.render_dimensions();
    let mut settings = InterpreterSettings::default();
    settings.render_content = RenderContent::PAGE;
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        Affine::IDENTITY,
        KurboRect::new(0.0, 0.0, 1.0, 1.0),
        &cache,
        pdf.xref(),
        settings,
    );
    let mut extractor = TextExtractor {
        width: width as f64,
        height: height as f64,
        ..Default::default()
    };
    interpret_page(page, &mut context, &mut extractor);
    Ok((extractor.width, extractor.height, extractor.glyphs))
}

#[tauri::command]
pub async fn pdf_search(
    vault_path: String,
    rel_path: String,
    query: String,
) -> Result<Vec<PdfTextMatch>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let (_path, bytes) = read_pdf_bytes(&vault_path, &rel_path)?;
    let pdf = Pdf::new(bytes).map_err(|e| format!("Could not open PDF: {e:?}"))?;
    let query_chars: Vec<String> = query.chars().map(|c| c.to_lowercase().collect()).collect();

    let mut results = Vec::new();
    for page_index in 0..pdf.pages().len() {
        let (width, height, glyphs) = extract_page_glyphs(&pdf, page_index)?;
        if width <= 0.0 || height <= 0.0 {
            continue;
        }
        // Flatten to (lowercased char, glyph index) stream.
        let mut stream: Vec<(String, usize)> = Vec::new();
        for (gi, glyph) in glyphs.iter().enumerate() {
            for c in glyph.text.chars() {
                stream.push((c.to_lowercase().collect(), gi));
            }
        }
        if stream.len() < query_chars.len() {
            continue;
        }
        let widths = {
            let tmp = TextExtractor { width, height, run_counter: 0, glyphs: glyphs.clone() };
            tmp.glyph_widths()
        };

        let mut i = 0usize;
        while i + query_chars.len() <= stream.len() {
            let matched = query_chars
                .iter()
                .enumerate()
                .all(|(off, qc)| &stream[i + off].0 == qc);
            if matched {
                let start_glyph = stream[i].1;
                let end_glyph = stream[i + query_chars.len() - 1].1;
                // Group glyphs into rects, splitting on line changes.
                let mut rects: Vec<[f64; 4]> = Vec::new();
                let mut cur: Option<[f64; 4]> = None;
                for gi in start_glyph..=end_glyph {
                    let g = &glyphs[gi];
                    let r = [
                        g.x / width,
                        (g.y - g.em * 0.8).max(0.0) / height,
                        ((g.x + widths[gi]) / width).min(1.0),
                        ((g.y + g.em * 0.25) / height).min(1.0),
                    ];
                    match &mut cur {
                        None => cur = Some(r),
                        Some(c) if (g.y - glyphs[start_glyph].y).abs() > 0.0 && (r[1] - c[1]).abs() > 0.02 => {
                            rects.push(*c);
                            cur = Some(r);
                        }
                        Some(c) => {
                            c[0] = c[0].min(r[0]);
                            c[1] = c[1].min(r[1]);
                            c[2] = c[2].max(r[2]);
                            c[3] = c[3].max(r[3]);
                        }
                    }
                }
                if let Some(c) = cur {
                    rects.push(c);
                }
                results.push(PdfTextMatch {
                    page: page_index,
                    text: query.to_string(),
                    rects,
                });
                i += query_chars.len().max(1);
            } else {
                i += 1;
            }
        }
    }
    Ok(results)
}

/* ---------------- geometry conversion ---------------- */

/// Render-space normalized point (top-left origin) → PDF user space points.
fn render_point_to_user(rx: f64, ry: f64, crop: [f64; 4], rotation: i64) -> (f64, f64) {
    let (u, v) = match ((rotation % 360) + 360) % 360 {
        90 => (ry, 1.0 - rx),
        180 => (1.0 - rx, ry),
        270 => (1.0 - ry, rx),
        _ => (rx, 1.0 - ry),
    };
    (crop[0] + u * (crop[2] - crop[0]), crop[1] + v * (crop[3] - crop[1]))
}

/// PDF user-space point → render-space normalized point.
fn user_point_to_render(x: f64, y: f64, crop: [f64; 4], rotation: i64) -> (f64, f64) {
    let w = (crop[2] - crop[0]).max(1.0);
    let h = (crop[3] - crop[1]).max(1.0);
    let u = (x - crop[0]) / w;
    let v = (y - crop[1]) / h;
    match ((rotation % 360) + 360) % 360 {
        90 => (1.0 - v, u),
        180 => (1.0 - u, v),
        270 => (v, 1.0 - u),
        _ => (u, 1.0 - v),
    }
}

fn normalized_rect_to_user(
    rect: [f64; 4],
    crop: [f64; 4],
    rotation: i64,
) -> ([f64; 4], [[f64; 2]; 4]) {
    let corners = [
        render_point_to_user(rect[0], rect[1], crop, rotation),
        render_point_to_user(rect[2], rect[1], crop, rotation),
        render_point_to_user(rect[0], rect[3], crop, rotation),
        render_point_to_user(rect[2], rect[3], crop, rotation),
    ];
    let min_x = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = corners.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    // QuadPoints order: top-left, top-right, bottom-left, bottom-right (user space, y up).
    let quad = [
        [min_x, max_y],
        [max_x, max_y],
        [min_x, min_y],
        [max_x, min_y],
    ];
    ([min_x, min_y, max_x, max_y], quad)
}

fn user_rect_to_normalized(
    rect: [f64; 4],
    crop: [f64; 4],
    rotation: i64,
) -> [f64; 4] {
    let pts = [
        user_point_to_render(rect[0], rect[1], crop, rotation),
        user_point_to_render(rect[2], rect[3], crop, rotation),
        user_point_to_render(rect[0], rect[3], crop, rotation),
        user_point_to_render(rect[2], rect[1], crop, rotation),
    ];
    [
        pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min).clamp(0.0, 1.0),
        pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min).clamp(0.0, 1.0),
        pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max).clamp(0.0, 1.0),
        pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max).clamp(0.0, 1.0),
    ]
}

/* ---------------- annotations via lopdf ---------------- */

fn inherited_object(doc: &Document, mut page_id: ObjectId, key: &[u8]) -> Option<Object> {
    loop {
        let dict = doc.get_dictionary(page_id).ok()?;
        if let Ok(value) = dict.get(key) {
            return Some(value.clone());
        }
        page_id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
}

fn object_as_numbers(doc: &Document, obj: &Object) -> Option<Vec<f64>> {
    let resolved = match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    match resolved {
        Object::Array(items) => items.iter().map(|o| o.as_f64().ok()).collect(),
        _ => None,
    }
}

fn page_geometry(doc: &Document, page_id: ObjectId) -> ([f64; 4], i64) {
    let box_of = |key: &[u8]| -> Option<[f64; 4]> {
        let obj = inherited_object(doc, page_id, key)?;
        let n = object_as_numbers(doc, &obj)?;
        if n.len() == 4 { Some([n[0], n[1], n[2], n[3]]) } else { None }
    };
    let media = box_of(b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop = box_of(b"CropBox").unwrap_or(media);
    let rotation = inherited_object(doc, page_id, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    (crop, rotation)
}

fn save_doc_atomic(doc: &mut Document, path: &Path) -> Result<(), String> {
    let tmp = path.with_extension("pdf.rn-tmp");
    doc.save(&tmp).map_err(|e| format!("Could not save PDF: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not replace PDF: {e}")
    })
}

fn annot_id_string(id: ObjectId) -> String {
    format!("{} {}", id.0, id.1)
}

fn parse_annot_id(id: &str) -> Result<ObjectId, String> {
    let mut parts = id.split_whitespace();
    let num: u32 = parts.next().and_then(|p| p.parse().ok()).ok_or("Invalid annotation id")?;
    let generation: u16 = parts.next().and_then(|p| p.parse().ok()).ok_or("Invalid annotation id")?;
    Ok((num, generation))
}

#[tauri::command]
pub async fn pdf_list_annotations(
    vault_path: String,
    rel_path: String,
) -> Result<Vec<PdfAnnotation>, String> {
    let path = resolve_scoped_path(&vault_path, &rel_path)?;
    let doc = Document::load(&path).map_err(|e| format!("Could not open PDF: {e}"))?;
    let mut out = Vec::new();

    for (page_num, page_id) in doc.get_pages() {
        let page_index = (page_num - 1) as usize;
        let (crop, rotation) = page_geometry(&doc, page_id);
        let annots_obj = match doc.get_dictionary(page_id).and_then(|d| d.get(b"Annots")) {
            Ok(o) => o.clone(),
            Err(_) => continue,
        };
        let Some(entries) = object_as_numbers_entries(&doc, &annots_obj) else { continue };
        for (entry_ref, dict) in entries {
            let subtype = dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok());
            if subtype != Some(b"Highlight".as_slice()) {
                continue;
            }
            let mut rects: Vec<[f64; 4]> = Vec::new();
            if let Ok(quads) = dict.get(b"QuadPoints")
                && let Some(nums) = object_as_numbers(&doc, quads)
            {
                for quad in nums.chunks_exact(8) {
                    let min_x = quad[0].min(quad[2]).min(quad[4]).min(quad[6]);
                    let max_x = quad[0].max(quad[2]).max(quad[4]).max(quad[6]);
                    let min_y = quad[1].min(quad[3]).min(quad[5]).min(quad[7]);
                    let max_y = quad[1].max(quad[3]).max(quad[5]).max(quad[7]);
                    rects.push(user_rect_to_normalized([min_x, min_y, max_x, max_y], crop, rotation));
                }
            }
            if rects.is_empty() {
                if let Ok(rect_obj) = dict.get(b"Rect")
                    && let Some(nums) = object_as_numbers(&doc, rect_obj)
                    && nums.len() == 4
                {
                    rects.push(user_rect_to_normalized(
                        [nums[0], nums[1], nums[2], nums[3]],
                        crop,
                        rotation,
                    ));
                }
            }
            if rects.is_empty() {
                continue;
            }
            let color_nums = dict
                .get(b"C")
                .ok()
                .and_then(|o| object_as_numbers(&doc, o))
                .unwrap_or_default();
            let color = [
                color_nums.first().copied().unwrap_or(1.0) as f32,
                color_nums.get(1).copied().unwrap_or(1.0) as f32,
                color_nums.get(2).copied().unwrap_or(0.0) as f32,
            ];
            let contents = dict
                .get(b"Contents")
                .ok()
                .and_then(|o| o.as_str().ok())
                .map(|b| decode_pdf_text(b))
                .filter(|t| !t.trim().is_empty());
            let id = entry_ref.map(annot_id_string).unwrap_or_else(|| format!("inline-{page_index}"));
            out.push(PdfAnnotation { id, page: page_index, rects, color, contents });
        }
    }
    Ok(out)
}

/// Resolve an /Annots value (array or reference to array) to (optional ref id, dict) pairs.
fn object_as_numbers_entries(
    doc: &Document,
    obj: &Object,
) -> Option<Vec<(Option<ObjectId>, Dictionary)>> {
    let arr = match obj {
        Object::Array(items) => items.clone(),
        Object::Reference(id) => match doc.get_object(*id) {
            Ok(Object::Array(items)) => items.clone(),
            _ => return None,
        },
        _ => return None,
    };
    let mut out = Vec::new();
    for entry in arr {
        match &entry {
            Object::Reference(id) => {
                if let Ok(dict) = doc.get_dictionary(*id) {
                    out.push((Some(*id), dict.clone()));
                }
            }
            Object::Dictionary(dict) => out.push((None, dict.clone())),
            _ => {}
        }
    }
    Some(out)
}

#[tauri::command]
pub async fn pdf_add_highlight(
    vault_path: String,
    rel_path: String,
    page: usize,
    rects: Vec<[f64; 4]>,
    color: [f32; 3],
) -> Result<PdfAnnotation, String> {
    let path = resolve_scoped_path(&vault_path, &rel_path)?;
    let mut doc = Document::load(&path).map_err(|e| format!("Could not open PDF: {e}"))?;
    let pages = doc.get_pages();
    let page_id = *pages
        .get(&((page + 1) as u32))
        .ok_or_else(|| format!("Page {page} out of range"))?;
    let (crop, rotation) = page_geometry(&doc, page_id);

    let mut quad_points: Vec<Object> = Vec::new();
    let mut overall: Option<[f64; 4]> = None;
    for rect in &rects {
        let (bbox, quad) = normalized_rect_to_user(*rect, crop, rotation);
        match &mut overall {
            None => overall = Some(bbox),
            Some(o) => {
                o[0] = o[0].min(bbox[0]);
                o[1] = o[1].min(bbox[1]);
                o[2] = o[2].max(bbox[2]);
                o[3] = o[3].max(bbox[3]);
            }
        }
        for [x, y] in quad {
            quad_points.push(Object::Real(x));
            quad_points.push(Object::Real(y));
        }
    }
    let rect = overall.ok_or("No rects to annotate")?;

    let mut annot = Dictionary::new();
    annot.set("Type", Object::Name(b"Annot".to_vec()));
    annot.set("Subtype", Object::Name(b"Highlight".to_vec()));
    annot.set("P", Object::Reference(page_id));
    annot.set(
        "Rect",
        Object::Array(rect.iter().map(|v| Object::Real(*v)).collect()),
    );
    annot.set("QuadPoints", Object::Array(quad_points));
    annot.set(
        "C",
        Object::Array(color.iter().map(|v| Object::Real(*v as f64)).collect()),
    );
    annot.set("CA", Object::Real(0.35));
    annot.set("F", Object::Integer(4));
    annot.set("Contents", Object::String(Vec::new(), StringFormat::Literal));
    let annot_id = doc.add_object(annot);

    // Append to the page's /Annots (array inline or referenced), mirroring
    // lopdf's remove_annot handling.
    let annots_ref: Option<ObjectId> = match doc.get_dictionary(page_id).and_then(|p| p.get(b"Annots")) {
        Ok(Object::Reference(id)) => Some(*id),
        _ => None,
    };
    if let Some(annots_id) = annots_ref {
        let arr = doc
            .get_object_mut(annots_id)
            .and_then(Object::as_array_mut)
            .map_err(|e| e.to_string())?;
        arr.push(Object::Reference(annot_id));
    } else {
        let page_dict = doc.get_dictionary_mut(page_id).map_err(|e| e.to_string())?;
        match page_dict.get_mut(b"Annots") {
            Ok(Object::Array(arr)) => arr.push(Object::Reference(annot_id)),
            _ => {
                page_dict.set("Annots", Object::Array(vec![Object::Reference(annot_id)]));
            }
        }
    }

    save_doc_atomic(&mut doc, &path)?;
    Ok(PdfAnnotation {
        id: annot_id_string(annot_id),
        page,
        rects,
        color,
        contents: None,
    })
}

#[tauri::command]
pub async fn pdf_delete_annotation(
    vault_path: String,
    rel_path: String,
    annotation_id: String,
) -> Result<(), String> {
    let path = resolve_scoped_path(&vault_path, &rel_path)?;
    let object_id = parse_annot_id(&annotation_id)?;
    let mut doc = Document::load(&path).map_err(|e| format!("Could not open PDF: {e}"))?;
    doc.remove_annot(&object_id).map_err(|e| e.to_string())?;
    save_doc_atomic(&mut doc, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_pdf() -> Vec<u8> {
        let content = "BT /F1 24 Tf 72 720 Td (Hello Search World) Tj ET";
        let objects: Vec<String> = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> >> >>".into(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (i, obj) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.push_str(&format!("{} 0 obj\n{obj}\nendobj\n", i + 1));
        }
        let xref_pos = out.len();
        out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
        out.push_str("0000000000 65535 f \n");
        for off in &offsets {
            out.push_str(&format!("{off:010} 00000 n \n"));
        }
        out.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        ));
        out.into_bytes()
    }

    #[test]
    fn renders_searches_and_annotates() {
        let dir = std::env::temp_dir().join(format!("rn-pdf-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.pdf");
        std::fs::write(&path, fixture_pdf()).unwrap();
        let vault = dir.to_string_lossy().into_owned();

        // Minimal block_on: our command futures never actually pend.
        fn block_on<F: std::future::Future>(fut: F) -> F::Output {
            use std::sync::Arc;
            use std::task::{Context, Poll, Wake, Waker};
            struct NoopWaker;
            impl Wake for NoopWaker {
                fn wake(self: Arc<Self>) {}
            }
            let waker = Waker::from(Arc::new(NoopWaker));
            let mut cx = Context::from_waker(&waker);
            let mut fut = Box::pin(fut);
            loop {
                match fut.as_mut().poll(&mut cx) {
                    Poll::Ready(v) => return v,
                    Poll::Pending => std::thread::park_timeout(std::time::Duration::from_millis(1)),
                }
            }
        }
        block_on(async {
            let info = pdf_info(vault.clone(), "sample.pdf".into()).await.unwrap();
            assert_eq!(info.page_count, 1);

            let image = pdf_render_page(vault.clone(), "sample.pdf".into(), 0, 1.0).await.unwrap();
            assert!(image.width_pts > 0.0 && image.height_pts > 0.0);
            let png = STANDARD.decode(&image.png_base64).unwrap();
            assert_eq!(&png[0..4], b"\x89PNG");

            let matches = pdf_search(vault.clone(), "sample.pdf".into(), "Search".into())
                .await
                .unwrap();
            assert_eq!(matches.len(), 1, "expected one Search match: {matches:?}");
            assert_eq!(matches[0].page, 0);
            assert!(!matches[0].rects.is_empty());

            let annot = pdf_add_highlight(
                vault.clone(),
                "sample.pdf".into(),
                0,
                matches[0].rects.clone(),
                [1.0, 1.0, 0.0],
            )
            .await
            .unwrap();
            let listed = pdf_list_annotations(vault.clone(), "sample.pdf".into()).await.unwrap();
            assert_eq!(listed.len(), 1, "annotation should persist in the PDF");
            assert_eq!(listed[0].id, annot.id);
            assert_eq!(listed[0].page, 0);

            pdf_delete_annotation(vault.clone(), "sample.pdf".into(), annot.id.clone())
                .await
                .unwrap();
            let listed = pdf_list_annotations(vault.clone(), "sample.pdf".into()).await.unwrap();
            assert!(listed.is_empty(), "annotation should be removed");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
