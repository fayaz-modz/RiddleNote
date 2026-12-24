use std::io::Write;
use std::path::PathBuf;

fn main() {
    tauri_build::build();
    compress_fonts();
}

fn brotli_compress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 9, 22);
    writer.write_all(data).expect("brotli compress failed");
    writer.finish().expect("brotli finish failed");
    out
}

// Brotli-compress bundled fonts so they ship small in the binary and are
// decompressed in RAM at runtime instead of stored raw in .rodata.
fn compress_fonts() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR set by cargo"));

    let fonts: Vec<&[u8]> = typst_assets::fonts().collect();
    assert!(
        !fonts.is_empty(),
        "typst-assets returned no fonts (fonts feature disabled?)"
    );
    let mut entries = String::new();
    for (i, data) in fonts.iter().enumerate() {
        let file = format!("typst-font-{i}.br");
        std::fs::write(out_dir.join(&file), brotli_compress(data)).expect("write font blob");
        entries.push_str(&format!(
            "include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\")),\n"
        ));
    }
    std::fs::write(
        out_dir.join("typst_fonts.rs"),
        format!("pub(crate) static TYPST_FONT_BLOBS: &[&[u8]] = &[\n{entries}];\n"),
    )
    .expect("write typst_fonts.rs");

    let fonts_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../static/fonts");
    println!("cargo:rerun-if-changed={}", fonts_dir.display());
    let mut names: Vec<String> = std::fs::read_dir(&fonts_dir)
        .expect("read static/fonts")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.ends_with(".ttf"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no JetBrains Mono fonts in static/fonts");

    let mut entries = String::new();
    for name in &names {
        let data = std::fs::read(fonts_dir.join(name)).expect("read JetBrains font");
        let file = format!("jetbrains-{name}.br");
        std::fs::write(out_dir.join(&file), brotli_compress(&data)).expect("write font blob");
        entries.push_str(&format!(
            "({name:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}\"))),\n"
        ));
    }
    std::fs::write(
        out_dir.join("jetbrains_fonts.rs"),
        format!("pub(crate) static BUNDLED_FONT_BLOBS: &[(&str, &[u8])] = &[\n{entries}];\n"),
    )
    .expect("write jetbrains_fonts.rs");
}
