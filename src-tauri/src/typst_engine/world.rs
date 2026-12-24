use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tauri::{AppHandle, Emitter};
use typst::diag::FileResult;
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook, FontInfo};
use typst::{Library, LibraryExt, World};
use typst_kit::datetime::Time;
use typst_kit::downloader::Downloader;
use typst_kit::files::{FileLoader, FileStore, FsRoot};
use typst_kit::fonts::{scan, system, FontStore};
use typst_kit::packages::{FsPackages, SystemPackages, UniversePackages};
use typst_layout::PagedDocument;

#[derive(Debug)]
struct NoopDownloader;

impl Downloader for NoopDownloader {
    fn download(
        &self,
        _spec: &(dyn std::any::Any + 'static),
        _url: &str,
    ) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Package download disabled or offline",
        ))
    }

    fn stream(
        &self,
        _spec: &(dyn std::any::Any + 'static),
        _url: &str,
    ) -> std::io::Result<(Option<usize>, Box<dyn Read + 'static>)> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Package download disabled or offline",
        ))
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct ProgressDownloader {
    inner: typst_kit::downloader::SystemDownloader,
    app: Option<AppHandle>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl ProgressDownloader {
    fn emit(&self, stage: &str, url: &str, downloaded: usize, total: Option<usize>, message: String) {
        if let Some(ref app) = self.app {
            let _ = app.emit(
                "typst-package-progress",
                serde_json::json!({
                    "stage": stage,
                    "url": url,
                    "downloaded": downloaded,
                    "total": total,
                    "message": message,
                }),
            );
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Downloader for ProgressDownloader {
    fn download(
        &self,
        spec: &(dyn std::any::Any + 'static),
        url: &str,
    ) -> std::io::Result<Vec<u8>> {
        self.emit("downloading", url, 0, None, format!("Downloading {url}…"));
        let res = self.inner.download(spec, url);
        match &res {
            Ok(bytes) => {
                self.emit(
                    "done",
                    url,
                    bytes.len(),
                    Some(bytes.len()),
                    format!("Downloaded {} ({} KB)", url, (bytes.len() + 1023) / 1024),
                );
            }
            Err(e) => {
                self.emit("error", url, 0, None, format!("Download failed: {e}"));
            }
        }
        res
    }

    fn stream(
        &self,
        spec: &(dyn std::any::Any + 'static),
        url: &str,
    ) -> std::io::Result<(Option<usize>, Box<dyn Read + 'static>)> {
        self.emit("resolving", url, 0, None, format!("Resolving {url}…"));
        let res = self.inner.stream(spec, url);
        if let Err(ref e) = res {
            self.emit("error", url, 0, None, format!("Download failed: {e}"));
        }
        res
    }
}

pub(crate) fn build_packages_with_progress(
    auto_fetch: bool,
    app: Option<AppHandle>,
) -> SystemPackages {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if auto_fetch {
            let inner = typst_kit::downloader::SystemDownloader::new("Riddlenote/0.1 (Typst)");
            let downloader = ProgressDownloader { inner, app };
            return SystemPackages::new(downloader);
        }
    }
    let _ = (auto_fetch, app);
    SystemPackages::from_parts(
        FsPackages::system_data(),
        FsPackages::system_cache(),
        UniversePackages::new(NoopDownloader),
    )
}

pub(crate) fn build_packages(auto_fetch: bool) -> SystemPackages {
    build_packages_with_progress(auto_fetch, None)
}

pub(crate) struct VaultFileLoader {
    vault_root: PathBuf,
    main_id: FileId,
    source_override: Option<String>,
    packages: SystemPackages,
    auto_fetch: bool,
    app: Option<AppHandle>,
}

impl FileLoader for VaultFileLoader {
    fn load(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main_id {
            if let Some(ref text) = self.source_override {
                return Ok(Bytes::from_string(text.clone()));
            }
        }
        match id.root() {
            VirtualRoot::Project => FsRoot::new(self.vault_root.clone()).load(id.vpath()),
            VirtualRoot::Package(spec) => {
                let vault_pkg_root = self
                    .vault_root
                    .join(".riddlenote")
                    .join("typst")
                    .join("packages")
                    .join(spec.namespace.as_str())
                    .join(spec.name.as_str())
                    .join(spec.version.to_string());
                if vault_pkg_root.is_dir() {
                    return FsRoot::new(vault_pkg_root).load(id.vpath());
                }
                if let Ok(root) = self.packages.obtain(spec) {
                    return root.load(id.vpath());
                }
                if self.auto_fetch && spec.namespace == "preview" {
                    match fetch_preview_package(spec, &vault_pkg_root, self.app.as_ref()) {
                        Ok(()) => return FsRoot::new(vault_pkg_root).load(id.vpath()),
                        Err(msg) => {
                            emit_pkg_progress(self.app.as_ref(), "error", "", 0, None, msg);
                        }
                    }
                }
                Err(typst::diag::FileError::Package(
                    typst::diag::PackageError::NotFound(spec.clone()),
                ))
            }
        }
    }
}

fn emit_pkg_progress(
    app: Option<&AppHandle>,
    stage: &str,
    url: &str,
    downloaded: usize,
    total: Option<usize>,
    message: String,
) {
    if let Some(app) = app {
        let _ = app.emit(
            "typst-package-progress",
            serde_json::json!({
                "stage": stage,
                "url": url,
                "downloaded": downloaded,
                "total": total,
                "message": message,
            }),
        );
    }
}

fn fetch_preview_package(
    spec: &typst::syntax::package::PackageSpec,
    dest_dir: &Path,
    app: Option<&AppHandle>,
) -> Result<(), String> {
    let url = format!(
        "https://packages.typst.org/preview/{}-{}.tar.gz",
        spec.name, spec.version
    );
    emit_pkg_progress(
        app,
        "resolving",
        &url,
        0,
        None,
        format!("Resolving {spec}…"),
    );

    let data = tauri::async_runtime::block_on(async {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls_cfg = rustls::ClientConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS config error: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let client = reqwest::Client::builder()
            .use_preconfigured_tls(tls_cfg)
            .build()
            .map_err(|e| format!("HTTP client error: {e}"))?;
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Network error fetching {spec}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Failed to fetch {spec}: HTTP {}", resp.status()));
        }
        let total = resp.content_length().map(|n| n as usize);
        emit_pkg_progress(
            app,
            "downloading",
            &url,
            0,
            total,
            format!("Downloading {spec}…"),
        );
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Read error fetching {spec}: {e}"))?;
        Ok::<Vec<u8>, String>(bytes.to_vec())
    })?;

    let parent = dest_dir
        .parent()
        .ok_or_else(|| "Invalid package destination".to_string())?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp_dir = parent.join(format!(
        ".tmp-{}-{}-{}",
        spec.version,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;

    let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(&data));
    let mut archive = tar::Archive::new(decoder);
    if let Err(e) = archive.unpack(&tmp_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("Failed to unpack {spec}: {e}"));
    }

    if dest_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
    } else if let Err(e) = fs::rename(&tmp_dir, dest_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("Failed to install {spec}: {e}"));
    }

    emit_pkg_progress(
        app,
        "done",
        &url,
        data.len(),
        Some(data.len()),
        format!("Installed {spec} ({} KB)", (data.len() + 1023) / 1024),
    );
    Ok(())
}

static SHARED_FONT_STORE: OnceLock<Arc<FontStore>> = OnceLock::new();

// Brotli-compressed bundled fonts, generated by build.rs (same set
// typst-assets ships raw); decompressed in RAM on first font-store build.
include!(concat!(env!("OUT_DIR"), "/typst_fonts.rs"));

fn embedded_fonts() -> impl Iterator<Item = (Font, FontInfo)> {
    TYPST_FONT_BLOBS.iter().flat_map(|blob| {
        let mut data = Vec::new();
        let _ = brotli::Decompressor::new(*blob, 4096).read_to_end(&mut data);
        Font::iter(Bytes::new(data)).map(|font| {
            let info = font.info().clone();
            (font, info)
        })
    })
}

fn base_font_store() -> Arc<FontStore> {
    SHARED_FONT_STORE
        .get_or_init(|| {
            let mut store = FontStore::new();
            store.extend(embedded_fonts());
            store.extend(system());
            Arc::new(store)
        })
        .clone()
}

pub(crate) struct RiddlenoteWorld {
    library: typst::utils::LazyHash<Library>,
    base_fonts: Arc<FontStore>,
    vault_fonts: Option<FontStore>,
    vault_font_count: usize,
    files: FileStore<VaultFileLoader>,
    main: FileId,
    now: Time,
}

impl RiddlenoteWorld {
    pub(crate) fn new(
        vault_path: &str,
        rel_path: &str,
        source_override: Option<String>,
        auto_fetch_packages: bool,
    ) -> Result<Self, String> {
        Self::new_with_app(vault_path, rel_path, source_override, auto_fetch_packages, None)
    }

    pub(crate) fn new_with_app(
        vault_path: &str,
        rel_path: &str,
        source_override: Option<String>,
        auto_fetch_packages: bool,
        app: Option<AppHandle>,
    ) -> Result<Self, String> {
        let vault_root = fs::canonicalize(vault_path).map_err(|e| e.to_string())?;
        let norm_rel = rel_path.trim_start_matches('/').replace('\\', "/");
        if norm_rel.is_empty() || norm_rel.contains("..") {
            return Err("Invalid Typst path".to_string());
        }
        let vpath = VirtualPath::new(&norm_rel).map_err(|e| format!("{e:?}"))?;
        let main = FileId::new(RootedPath::new(VirtualRoot::Project, vpath));

        let base_fonts = base_font_store();
        let fonts_dir = vault_root.join(".riddlenote").join("fonts");
        let (vault_fonts, vault_font_count) = if fonts_dir.is_dir() {
            let mut vf = FontStore::new();
            let mut count = 0usize;
            for entry in scan(&fonts_dir) {
                vf.push(entry);
                count += 1;
            }
            if count > 0 {
                (Some(vf), count)
            } else {
                (None, 0)
            }
        } else {
            (None, 0)
        };

        let loader = VaultFileLoader {
            vault_root,
            main_id: main,
            source_override,
            packages: build_packages_with_progress(auto_fetch_packages, app.clone()),
            auto_fetch: auto_fetch_packages,
            app,
        };

        Ok(Self {
            library: typst::utils::LazyHash::new(Library::default()),
            base_fonts,
            vault_fonts,
            vault_font_count,
            files: FileStore::new(loader),
            main,
            now: Time::system(),
        })
    }

    pub(crate) fn compile(&self) -> typst::diag::Warned<typst::diag::SourceResult<PagedDocument>> {
        typst::compile::<PagedDocument>(self)
    }

    pub(crate) fn vault_root(&self) -> &Path {
        &self.files.loader().vault_root
    }
}

impl World for RiddlenoteWorld {
    fn library(&self) -> &typst::utils::LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &typst::utils::LazyHash<FontBook> {
        if let Some(ref vf) = self.vault_fonts {
            // Merge into base_fonts isn't needed for typst when vault_fonts is empty;
            // when vault fonts exist, base_fonts still serves embedded/system fonts.
            let _ = vf;
        }
        self.base_fonts.book()
    }

    fn main(&self) -> FileId {
        self.main
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        self.files.source(id)
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files.file(id)
    }

    fn font(&self, index: usize) -> Option<typst::text::Font> {
        if let Some(ref vf) = self.vault_fonts {
            if index < self.vault_font_count {
                if let Some(f) = vf.font(index) {
                    return Some(f);
                }
            }
        }
        self.base_fonts.font(index)
    }

    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        self.now.today(offset)
    }
}

pub(crate) fn resolve_export_path(out_path: &str) -> Result<PathBuf, String> {
    let p = Path::new(out_path);
    if out_path.trim().is_empty() {
        return Err("Empty export path".to_string());
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    Ok(p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use typst_pdf::PdfOptions;
    use typst_svg::SvgOptions;

    #[test]
    fn compiles_typst_with_vault_import_to_svg_and_pdf() {
        let dir = std::env::temp_dir().join(format!("rn_typst_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lib.typ"), "#let greet(name) = [Hello *#name*!]").unwrap();
        fs::write(
            dir.join("main.typ"),
            "#import \"lib.typ\": greet\n= Title\n#greet(\"Typst\")",
        )
        .unwrap();

        let world =
            RiddlenoteWorld::new(dir.to_str().unwrap(), "main.typ", None, false).unwrap();
        let warned = world.compile();
        let doc = warned.output.expect("Typst should compile");
        assert_eq!(doc.pages().len(), 1);
        let svg = typst_svg::svg(&doc.pages()[0], &SvgOptions::default());
        assert!(svg.contains("<svg"));
        let pdf = typst_pdf::pdf(&doc, &PdfOptions::default()).expect("PDF export should succeed");
        assert!(pdf.starts_with(b"%PDF-"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_parent_traversal() {
        let dir = std::env::temp_dir();
        assert!(RiddlenoteWorld::new(dir.to_str().unwrap(), "../secret.typ", None, false).is_err());
    }
}
