//! Offline PlantUML rendering and Kroki-compatible URL encoding.
use std::{borrow::Cow, io::Write, sync::LazyLock};

use base64::{
    Engine as _,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use resvg::{tiny_skia, usvg};

pub mod disk;
mod sequence_png;
pub mod server;
mod stdlib;
pub mod style;
pub mod worker;
#[derive(
    Default,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    #[value(alias = "c4plantuml")]
    #[serde(alias = "c4plantuml")]
    Plantuml,
    Mermaid,
    Graphviz,
    D2,
}

pub const MAX_SOURCE: usize = 256 * 1024;
const MAX_SVG: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 16_000_000;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, clap::ValueEnum, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Svg,
    Png,
    Pdf,
}

impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Svg => "image/svg+xml",
            Self::Png => "image/png",
            Self::Pdf => "application/pdf",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Error {
    Invalid(String),
    Limit(&'static str),
    Internal(&'static str),
    Busy,
    Timeout,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Limit(message) | Self::Internal(message) => f.write_str(message),
            Self::Timeout => f.write_str("render timed out"),
            Self::Busy => f.write_str("render queue full; retry later"),
        }
    }
}
impl std::error::Error for Error {}

fn check_size(len: usize) -> Result<(), Error> {
    if len > MAX_SOURCE {
        return Err(Error::Limit("source exceeds 256 KiB"));
    }
    Ok(())
}

pub fn encode(source: &str) -> Result<String, Error> {
    check_size(source.len())?;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(source.as_bytes())
        .map_err(|_| Error::Internal("zlib encoding failed"))?;
    Ok(URL_SAFE.encode(
        encoder
            .finish()
            .map_err(|_| Error::Internal("zlib encoding failed"))?,
    ))
}

pub fn decode(encoded: &str) -> Result<String, Error> {
    if encoded.len() > MAX_SOURCE * 2 {
        return Err(Error::Limit("encoded diagram too large"));
    }
    let engine = if encoded.ends_with('=') {
        &URL_SAFE
    } else {
        &URL_SAFE_NO_PAD
    };
    let compressed = engine
        .decode(encoded)
        .map_err(|_| Error::Invalid("invalid URL-safe base64".into()))?;
    // Stop after one complete zlib stream. A truncated checksum must not yield a diagram.
    let mut decoder = Decompress::new(true);
    let mut output = Vec::with_capacity(MAX_SOURCE + 1);
    let status = decoder
        .decompress_vec(&compressed, &mut output, FlushDecompress::Finish)
        .map_err(|_| Error::Invalid("invalid zlib stream".into()))?;
    check_size(output.len())?;
    if status != Status::StreamEnd || decoder.total_in() != compressed.len() as u64 {
        return Err(Error::Invalid("incomplete or trailing zlib data".into()));
    }
    String::from_utf8(output).map_err(|_| Error::Invalid("expected UTF-8".into()))
}

fn diagram(source: &str) -> Result<Cow<'_, str>, Error> {
    check_size(source.len())?;
    let text = source.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(Error::Invalid("empty diagram".into()));
    }
    let mut starts = text
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("@start"));
    let Some(first) = starts.next() else {
        return Ok(Cow::Owned(format!("@startuml\n{text}\n@enduml")));
    };
    if starts.next().is_some() {
        return Err(Error::Invalid("expected one diagram per request".into()));
    }
    let kind = first
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    let end = format!("@end{kind}");
    if !text
        .lines()
        .any(|line| line.split_whitespace().next() == Some(&end))
    {
        return Err(Error::Invalid(format!("missing {end}")));
    }
    Ok(Cow::Borrowed(text))
}

pub fn render(source: &str, format: Format) -> Result<Vec<u8>, Error> {
    render_as(Engine::Plantuml, source, format)
}

pub fn render_as(engine: Engine, source: &str, format: Format) -> Result<Vec<u8>, Error> {
    render_with_options(engine, source, format, None, false)
}
pub fn render_with_options(
    engine: Engine,
    source: &str,
    format: Format,
    root: Option<std::path::PathBuf>,
    reference_layout: bool,
) -> Result<Vec<u8>, Error> {
    check_size(source.len())?;
    if source.trim().is_empty() {
        return Err(Error::Invalid("empty diagram".into()));
    }
    let preview = engine == Engine::Plantuml && root.is_none();
    let svg = match engine {
        Engine::Plantuml => {
            let text = diagram(source)?;
            plantuml_core::render_with_metrics(
                &text,
                std::rc::Rc::new(stdlib::Offline { root }),
                reference_layout,
            )
            .map_err(|err| style::locate(&text, err))?
        }
        Engine::Graphviz => graphviz_pure::render_dot(source, "dot", "svg")
            .map_err(|err| Error::Invalid(err.to_string()))?
            .into_output(),
        Engine::Mermaid => mermaid_rs_renderer::render_strict(source, Default::default())
            .map_err(|err| Error::Invalid(err.to_string()))?,
        Engine::D2 => {
            d2_render::native::render_svg(source, &Default::default())
                .map_err(|err| Error::Invalid(err.to_string()))?
                .svg
        }
    };
    let svg = if engine == Engine::Plantuml {
        style::typography(svg, source)
    } else {
        svg
    };
    let offset = svg
        .find("<svg")
        .ok_or(Error::Invalid("renderer returned no SVG".into()))?;
    if svg.len() - offset > MAX_SVG {
        return Err(Error::Limit("SVG exceeds 8 MiB"));
    }
    match format {
        Format::Svg => {
            let mut bytes = svg.into_bytes();
            bytes.drain(..offset);
            Ok(bytes)
        }
        Format::Png => {
            let svg = &svg[offset..];
            if preview && let Some(result) = sequence_png::render(svg) {
                return result;
            }
            rasterize(svg)
        }
        Format::Pdf => {
            let tree = parse_svg(&svg[offset..])?;
            svg2pdf::to_pdf(
                &tree,
                svg2pdf::ConversionOptions {
                    embed_text: false,
                    ..Default::default()
                },
                svg2pdf::PageOptions { dpi: 96.0 },
            )
            .map_err(|_| Error::Internal("PDF conversion failed"))
        }
    }
}

// Avoid scanning the system font directories for every PNG. SVG needs no font I/O.
static OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| {
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let fonts = options.fontdb_mut();
    fonts.load_system_fonts();
    for family in [
        "Arial",
        "Liberation Sans",
        "DejaVu Sans",
        "Noto Sans",
        "Helvetica",
    ] {
        if fonts
            .faces()
            .any(|face| face.families.iter().any(|(name, _)| name == family))
        {
            fonts.set_sans_serif_family(family);
            fonts.set_serif_family(family);
            break;
        }
    }
    cache_preview_fonts(&mut options);
    cache_font_selection(&mut options);
    options
});

// Resolve against the final, immutable font database. IDs belong to this
// resolver only. Call the original selectors outside the cache locks.
fn cache_font_selection(options: &mut usvg::Options<'_>) {
    use std::{collections::HashMap, sync::Mutex};
    let resolver = std::mem::take(&mut options.font_resolver);
    let fonts = Mutex::new(HashMap::new());
    options.font_resolver.select_font = Box::new(move |font, db| {
        if font.families().len() > 12
            || font
                .families()
                .iter()
                .any(|family| matches!(family, usvg::FontFamily::Named(name) if name.len() > 128))
        {
            return (resolver.select_font)(font, db);
        }
        if let Some(&id) = fonts.lock().unwrap().get(font) {
            return id;
        }
        let id = (resolver.select_font)(font, db);
        let mut cache = fonts.lock().unwrap();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(font.clone(), id);
        id
    });
    // Keep the entire ordered list: a fallback cannot return an already tried
    // face, even when two runs have the same first font and character.
    let fallbacks = Mutex::new(HashMap::new());
    options.font_resolver.select_fallback = Box::new(move |ch, used, db| {
        if used.is_empty() || used.len() > 4 {
            return (resolver.select_fallback)(ch, used, db);
        }
        let mut ids = [used[0]; 4];
        ids[..used.len()].copy_from_slice(used);
        let key = (ch, used.len(), ids);
        if let Some(&id) = fallbacks.lock().unwrap().get(&key) {
            return id;
        }
        let id = (resolver.select_fallback)(ch, used, db);
        let mut cache = fallbacks.lock().unwrap();
        if cache.len() >= 1024 {
            cache.clear();
        }
        cache.insert(key, id);
        id
    });
}

// usvg requests font data repeatedly, including for individual glyph outlines.
// Keep the hot faces in owned memory. Preserve face order and generic aliases so
// fallback is identical to the system database, including collection indices.
fn cache_preview_fonts(options: &mut usvg::Options<'_>) {
    use std::{collections::HashMap, sync::Arc};
    use usvg::fontdb::{Database, Family, Query, Source, Weight};
    let mut remaining = 48 * 1024 * 1024;
    let mut files = HashMap::new();
    // Preserve the previous priority for normal and bold Latin/CJK faces.
    // Only spend leftover budget on italic and fixed-pitch preview fonts.
    use usvg::fontdb::Style;
    for (family, weight, style) in [
        (Family::SansSerif, Weight::NORMAL, Style::Normal),
        (Family::SansSerif, Weight::BOLD, Style::Normal),
        (Family::SansSerif, Weight::NORMAL, Style::Italic),
        (Family::Monospace, Weight::NORMAL, Style::Normal),
    ] {
        let Some(id) = options.fontdb.query(&Query {
            families: &[family],
            weight,
            style,
            ..Default::default()
        }) else {
            continue;
        };
        let fallback = if family == Family::SansSerif && style == Style::Normal {
            (options.font_resolver.select_fallback)('中', &[id], &mut options.fontdb)
        } else {
            None
        };
        for face in [Some(id), fallback].into_iter().flatten() {
            let Some((Source::File(path), _)) = options.fontdb.face_source(face) else {
                continue;
            };
            if files.contains_key(&path) {
                continue;
            }
            if let Some(data) = options
                .fontdb
                .with_face_data(face, |bytes, _| {
                    (bytes.len() <= remaining).then(|| bytes.to_vec())
                })
                .flatten()
            {
                remaining -= data.len();
                files.insert(path, Source::Binary(Arc::new(data)));
            }
        }
    }
    if files.is_empty() {
        return;
    }
    let old = &options.fontdb;
    let mut db = Database::new();
    db.set_serif_family(old.family_name(&Family::Serif));
    db.set_sans_serif_family(old.family_name(&Family::SansSerif));
    db.set_monospace_family(old.family_name(&Family::Monospace));
    db.set_fantasy_family(old.family_name(&Family::Fantasy));
    db.set_cursive_family(old.family_name(&Family::Cursive));
    for mut face in old.faces().cloned() {
        if let Source::File(path) = &face.source
            && let Some(source) = files.get(path)
        {
            face.source = source.clone();
        }
        db.push_face_info(face);
    }
    options.fontdb = Arc::new(db);
}

fn parse_svg(svg: &str) -> Result<usvg::Tree, Error> {
    if OPTIONS.fontdb.is_empty() {
        return Err(Error::Internal("PNG and PDF require system fonts"));
    }
    let tree =
        usvg::Tree::from_str(svg, &OPTIONS).map_err(|_| Error::Internal("invalid renderer SVG"))?;
    Ok(tree)
}
fn rasterize(svg: &str) -> Result<Vec<u8>, Error> {
    let tree = parse_svg(svg)?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    let scale = (MAX_PIXELS as f64 / (w as f64 * h as f64))
        .sqrt()
        .min(1.0)
        .min(65535.0 / f64::from(w.max(h)));
    let scaled = |n: u32| ((n as f64 * scale).floor() as u32).max(1);
    paint(
        svg,
        &tree,
        scaled(w),
        scaled(h),
        tiny_skia::Transform::from_scale(scale as f32, scale as f32),
    )
}

fn paint(
    svg: &str,
    tree: &usvg::Tree,
    w: u32,
    h: u32,
    transform: tiny_skia::Transform,
) -> Result<Vec<u8>, Error> {
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Error::Limit("PNG exceeds pixel budget"));
    }
    let size = tiny_skia::IntSize::from_wh(w, h).ok_or(Error::Limit("invalid PNG size"))?;
    let white = svg
        .split('>')
        .next()
        .is_some_and(|root| root.contains("background:#FFFFFF;"));
    // Retain at most one small preview canvas per thread, never a full-size
    // export or large tile. Clear the complete used area, even on size changes.
    thread_local! {
        static CANVAS: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
    }
    const MAX_REUSE: usize = 2 * 1024 * 1024;
    let len = w as usize * h as usize * 4;
    let mut pixels = if len <= MAX_REUSE {
        CANVAS.take()
    } else {
        Vec::new()
    };
    pixels.clear();
    if pixels.capacity() < len {
        pixels = Vec::with_capacity(len);
    }
    pixels.resize(len, if white { 255 } else { 0 });
    let mut pixmap =
        tiny_skia::Pixmap::from_vec(pixels, size).ok_or(Error::Limit("invalid PNG size"))?;
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let result = encode_pixmap(&pixmap, white);
    if pixmap.data().len() <= MAX_REUSE {
        CANVAS.set(pixmap.take());
    }
    result
}

fn encode_pixmap(pixmap: &tiny_skia::Pixmap, white: bool) -> Result<Vec<u8>, Error> {
    // An opaque canvas has no premultiplied channels to undo. Avoid duplicating the bitmap.
    let error = |_| Error::Internal("PNG encoding failed");
    if !white {
        return pixmap.encode_png().map_err(error);
    }
    let (w, h) = (pixmap.width(), pixmap.height());
    let mut data = Vec::with_capacity((pixmap.data().len() / 8).min(256 * 1024));
    {
        let mut encoder = png::Encoder::new(&mut data, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::FilterType::Sub);
        let mut writer = encoder.write_header().map_err(error)?;
        writer.write_image_data(pixmap.data()).map_err(error)?;
        writer.finish().map_err(error)?;
    }
    Ok(data)
}

/// Export full-resolution tiles without allocating the full bitmap. Requires a new directory.
pub fn png_tiles(
    svg: &str,
    dir: &std::path::Path,
    edge: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if !(128..=4000).contains(&edge) {
        return Err("tile size must be 128..4000".into());
    }
    let tree = parse_svg(svg)?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    if u64::from(w.div_ceil(edge)) * u64::from(h.div_ceil(edge)) > 512
        || u64::from(w) * u64::from(h) > 512_000_000
    {
        return Err("tile export exceeds 512 tiles or 512 MP".into());
    }
    std::fs::create_dir(dir)?;
    let mut tiles = Vec::new();
    for y in (0..h).step_by(edge as usize) {
        for x in (0..w).step_by(edge as usize) {
            let (width, height) = (edge.min(w - x), edge.min(h - y));
            let file = format!("tile-{:03}-{:03}.png", y / edge, x / edge);
            let bytes = paint(
                svg,
                &tree,
                width,
                height,
                tiny_skia::Transform::from_translate(-(x as f32), -(y as f32)),
            )?;
            std::fs::write(dir.join(&file), bytes)?;
            tiles.push(serde_json::json!({"file":file,"x":x,"y":y,"width":width,"height":height}));
        }
    }
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"width":w,"height":h,"tiles":tiles}))?,
    )?;
    Ok(())
}
