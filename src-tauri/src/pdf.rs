use crate::contour;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const MM_TO_PT: f64 = 72.0 / 25.4;
const PRINT_DPI: f64 = 300.0;
const MAX_RASTER_PX: u32 = 4000;

pub struct Item {
    pub path: PathBuf,
    /// The sticker's name, so a missing file is named, not just its path.
    pub name: String,
    /// Fill painted under this copy: `None` follows the sheet's colour, and
    /// `Some(None)` means it was cleared, so nothing is painted.
    pub bg: Option<Option<Rgb>>,
    /// Top-left of the footprint on the page, the cut line included.
    pub x_mm: f64,
    /// Distance from the top edge of the page.
    pub y_mm: f64,
    /// Clockwise rotation in degrees: a multiple of 45.
    pub rotation: f64,
    /// Artwork box inside the footprint, and where it starts, before rotating.
    pub art_x_mm: f64,
    pub art_y_mm: f64,
    pub art_w_mm: f64,
    pub art_h_mm: f64,
}

impl Item {
    /// Artwork with no size cannot be drawn, and its file is never opened.
    fn has_art(&self) -> bool {
        self.art_w_mm > 0.0 && self.art_h_mm > 0.0
    }
}

pub struct PageSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    pub items: Vec<Item>,
}

/// Colour components in 0..1, the way PDF stores them.
pub type Rgb = [f32; 3];

/// `#rgb` or `#rrggbb` as PDF components. Anything else is not a colour.
pub fn color_from_hex(raw: &str) -> Option<Rgb> {
    let value = raw.trim().trim_start_matches('#');
    let byte = |c: u8| c as f32 / 255.0;
    match value.len() {
        3 => {
            let mut out = [0.0; 3];
            for (i, c) in value.chars().enumerate() {
                out[i] = byte((c.to_digit(16)? as u8) * 17);
            }
            Some(out)
        }
        6 => {
            let channel = |at: usize| u8::from_str_radix(&value[at..at + 2], 16).ok().map(byte);
            Some([channel(0)?, channel(2)?, channel(4)?])
        }
        _ => None,
    }
}

/// Same colour, written as `#rrggbb`: what the sheet stores and shows.
pub fn normalize_hex(raw: &str) -> Option<String> {
    let rgb = color_from_hex(raw)?;
    Some(format!(
        "#{:02x}{:02x}{:02x}",
        (rgb[0] * 255.0).round() as u8,
        (rgb[1] * 255.0).round() as u8,
        (rgb[2] * 255.0).round() as u8
    ))
}

/// Cut outline drawn around each sticker's silhouette.
pub struct Outline {
    pub width_mm: f64,
    pub padding_mm: f64,
    /// Border colour; black unless the sheet says otherwise.
    pub color: Rgb,
    /// Fill inside that border, under the artwork. `None` leaves the
    /// transparent parts of the artwork see-through.
    pub fill: Option<Rgb>,
}

/// How the pixels travel into the PDF. Flate is lossless and right for flat
/// artwork; photos are stored as JPEG, which is several times smaller for the
/// same visible result at sticker size.
#[derive(Clone, Copy)]
enum Codec {
    Flate,
    Jpeg,
}

struct Raster {
    width: u32,
    height: u32,
    stream: Vec<u8>,
    compression: Codec,
}

/// Quality of the JPEG written for photo sources.
const JPEG_QUALITY: u8 = 92;

/// A unique source file: its real aspect ratio, the largest size it is printed
/// at, and its XObject index once loaded.
struct Source {
    aspect: f64,
    fitted_w: f64,
    fitted_h: f64,
    index: Option<usize>,
}

fn mm_to_pt(value: f64) -> f64 {
    value * MM_TO_PT
}

/// Pixels needed at 300 dpi for a given printed size.
fn px_for(mm: f64) -> u32 {
    ((mm.max(0.1) / 25.4 * PRINT_DPI).round() as i64).clamp(1, MAX_RASTER_PX as i64) as u32
}

/// Centre of the artwork in page points, plus the cosine and sine of its
/// clockwise rotation. The artwork is turned around its own centre inside the
/// footprint, so a 45° copy still lands where the sheet shows it.
fn item_transform(item: &Item, page_h_mm: f64) -> (f64, f64, f64, f64) {
    let cx = mm_to_pt(item.x_mm + item.art_x_mm + item.art_w_mm / 2.0);
    let cy = mm_to_pt(page_h_mm - item.y_mm - item.art_y_mm - item.art_h_mm / 2.0);
    let angle = item.rotation.to_radians();
    (cx, cy, angle.cos(), angle.sin())
}

fn key_of(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The sticker a file belongs to, for a message the user can act on: the name
/// when the sheet has one, and the file name otherwise.
fn label_of(labels: &HashMap<String, String>, key: &str) -> String {
    if let Some(name) = labels.get(key) {
        if !name.trim().is_empty() {
            return name.clone();
        }
    }
    key.rsplit(['/', '\\']).next().unwrap_or(key).to_string()
}

/// Colour painted under one copy: its own when it has one, else the sheet's.
fn item_bg(item: &Item, outline: Option<&Outline>) -> Option<Rgb> {
    match item.bg {
        // The copy follows the sheet's default.
        None => outline.and_then(|outline| outline.fill),
        // The copy was cleared: the sheet's colour must not come back.
        Some(fill) => fill,
    }
}

/// Traces the silhouette of one copy once, and returns the key it is kept
/// under. `None` when the copy has no artwork to trace.
fn trace_shape(
    sources: &HashMap<String, Source>,
    shapes: &mut HashMap<String, contour::Shape>,
    outline: &Outline,
    item: &Item,
) -> Option<String> {
    if !item.has_art() {
        return None;
    }
    let source = sources.get(&key_of(&item.path))?;
    let (w_mm, h_mm) = fit_inside(item.art_w_mm, item.art_h_mm, source.aspect);
    let key = format!(
        "{}|{w_mm:.3}x{h_mm:.3}|{:.2}",
        key_of(&item.path),
        outline.padding_mm
    );
    shapes.entry(key.clone()).or_insert_with(|| {
        contour::shape_from_file(&item.path, w_mm, h_mm, outline.padding_mm)
            .unwrap_or_else(|_| contour::Shape::rectangle())
    });
    Some(key)
}

/// Emits one copy's silhouette in page points, turned with the copy.
fn emit_shape(
    content: &mut String,
    shape: &contour::Shape,
    item: &Item,
    art_w_mm: f64,
    art_h_mm: f64,
    page_h_mm: f64,
) {
    let (cx, cy, cos, sin) = item_transform(item, page_h_mm);
    let art_w = mm_to_pt(art_w_mm);
    let art_h = mm_to_pt(art_h_mm);
    for polygon in &shape.contours {
        if polygon.len() < 2 {
            continue;
        }
        for (i, (nx, ny)) in polygon.iter().enumerate() {
            // Artwork-local point, y up, relative to the art centre.
            let lx = nx * art_w - art_w / 2.0;
            let ly = art_h / 2.0 - ny * art_h;
            let px = cx + cos * lx + sin * ly;
            let py = cy - sin * lx + cos * ly;
            content.push_str(&format!(
                "{px:.4} {py:.4} {}\n",
                if i == 0 { "m" } else { "l" }
            ));
        }
        content.push_str("h\n");
    }
}

/// Fits an image of the given aspect ratio inside a box, keeping it centred.
fn fit_inside(box_w: f64, box_h: f64, aspect: f64) -> (f64, f64) {
    if box_w <= 0.0 || box_h <= 0.0 || aspect <= 0.0 || !aspect.is_finite() {
        return (box_w.max(0.0), box_h.max(0.0));
    }
    let (w, h) = (box_h * aspect, box_h);
    if w <= box_w {
        (w, h)
    } else {
        (box_w, box_w / aspect)
    }
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())
}

/// Flattens RGBA over white so transparent artwork prints correctly.
fn flatten(img: &image::DynamicImage) -> Vec<u8> {
    if !img.color().has_alpha() {
        return img.to_rgb8().into_raw();
    }
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let mut out = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in rgba.pixels() {
        let a = px[3] as u32;
        let blend = |c: u8| -> u8 { ((c as u32 * a + 255 * (255 - a)) / 255) as u8 };
        out.push(blend(px[0]));
        out.push(blend(px[1]));
        out.push(blend(px[2]));
    }
    out
}

fn svg_tree(path: &Path) -> Result<resvg::usvg::Tree, String> {
    let data = fs::read(path).map_err(|e| format!("No se pudo leer el SVG: {e}"))?;
    resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
        .map_err(|e| format!("SVG no válido: {e}"))
}

fn render_svg(path: &Path, width_mm: f64, height_mm: f64) -> Result<(u32, u32, Vec<u8>), String> {
    let tree = svg_tree(path)?;
    let size = tree.size();
    let (tw, th) = (size.width() as f64, size.height() as f64);
    if tw <= 0.0 || th <= 0.0 {
        return Err("El SVG no declara un tamaño utilizable".into());
    }

    let scale_x = width_mm.max(0.1) / 25.4 * PRINT_DPI / tw;
    let scale_y = height_mm.max(0.1) / 25.4 * PRINT_DPI / th;
    // One shared scale keeps the aspect ratio exact and the size cap safe.
    let scale = scale_x.min(scale_y).min(MAX_RASTER_PX as f64 / tw.max(th));
    let w = ((tw * scale).round() as u32).max(1);
    let h = ((th * scale).round() as u32).max(1);

    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| "No se pudo crear el lienzo del SVG".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(w as f32 / tw as f32, h as f32 / th as f32),
        &mut pixmap.as_mut(),
    );

    // tiny-skia pixels are premultiplied, so compositing over white is `c + (255 - a)`.
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for px in pixmap.data().chunks_exact(4) {
        let a = px[3] as u32;
        rgb.push((px[0] as u32 + 255 - a).min(255) as u8);
        rgb.push((px[1] as u32 + 255 - a).min(255) as u8);
        rgb.push((px[2] as u32 + 255 - a).min(255) as u8);
    }
    Ok((w, h, rgb))
}

fn intrinsic_aspect(path: &Path) -> Result<f64, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "svg" {
        let tree = svg_tree(path)?;
        let size = tree.size();
        let (w, h) = (size.width() as f64, size.height() as f64);
        if w <= 0.0 || h <= 0.0 {
            return Err("El SVG no declara un tamaño utilizable".into());
        }
        return Ok(w / h);
    }

    let (w, h) = image::image_dimensions(path)
        .map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
    if w == 0 || h == 0 {
        return Err("La imagen está vacía".into());
    }
    Ok(w as f64 / h as f64)
}

/// Colour components of the first frame, when the file is a JPEG this PDF can
/// carry untouched: baseline (0xC0) or extended sequential (0xC1). Progressive,
/// lossless and arithmetic frames are turned down.
fn jpeg_components(bytes: &[u8]) -> Option<u8> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut at = 2usize;
    while at + 2 <= bytes.len() {
        if bytes[at] != 0xFF {
            return None;
        }
        let mut mark = at + 1;
        while mark < bytes.len() && bytes[mark] == 0xFF {
            mark += 1;
        }
        let marker = *bytes.get(mark)?;
        at = mark + 1;
        match marker {
            0xC0 | 0xC1 => return bytes.get(at + 7).copied(),
            0xC2..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            // Stand-alone markers carry no length.
            0x01 | 0xD0..=0xD8 => continue,
            // End of image or start of scan: no frame header left to read.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let len = u16::from_be_bytes([bytes[at], bytes[at + 1]]) as usize;
        if len < 2 {
            return None;
        }
        at += len;
    }
    None
}

/// Loads an image at no more than 300 dpi for the printed size it will occupy.
fn load_raster(path: &Path, width_mm: f64, height_mm: f64) -> Result<Raster, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "svg" {
        let (width, height, rgb) = render_svg(path, width_mm, height_mm)?;
        return Ok(Raster {
            width,
            height,
            stream: deflate(&rgb)?,
            compression: Codec::Flate,
        });
    }

    let (src_w, src_h) = image::image_dimensions(path)
        .map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
    if src_w == 0 || src_h == 0 {
        return Err("La imagen está vacía".into());
    }
    // Never upscale; one shared scale so the stored aspect matches the source.
    let scale = (px_for(width_mm) as f64 / src_w as f64)
        .min(px_for(height_mm) as f64 / src_h as f64)
        .min(1.0);

    // A photo that already fits goes into the PDF byte for byte: no second
    // lossy pass and no bigger file than the source.
    if matches!(ext.as_str(), "jpg" | "jpeg") && scale >= 1.0 {
        let bytes = fs::read(path).map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
        if jpeg_components(&bytes) == Some(3) {
            return Ok(Raster {
                width: src_w,
                height: src_h,
                stream: bytes,
                compression: Codec::Jpeg,
            });
        }
    }

    let img = image::open(path).map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
    let img = if scale < 1.0 {
        let target_w = ((img.width() as f64 * scale).round() as u32).max(1);
        let target_h = ((img.height() as f64 * scale).round() as u32).max(1);
        img.resize_exact(target_w, target_h, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    let (width, height) = (img.width(), img.height());
    // A JPEG that had to be rescaled is written back out as JPEG at high
    // quality: raw RGB would multiply the PDF size for no visible gain.
    if matches!(ext.as_str(), "jpg" | "jpeg") {
        let mut stream = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut stream, JPEG_QUALITY)
            .encode_image(&img)
            .map_err(|e| format!("No se pudo comprimir la foto: {e}"))?;
        return Ok(Raster {
            width,
            height,
            stream,
            compression: Codec::Jpeg,
        });
    }

    let rgb = flatten(&img);
    Ok(Raster {
        width,
        height,
        stream: deflate(&rgb)?,
        compression: Codec::Flate,
    })
}

fn stream_object(data: &[u8]) -> Vec<u8> {
    let mut body = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn hex_of(color: Rgb) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (color[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (color[2] * 255.0).round().clamp(0.0, 255.0) as u8
    )
}

/// Same artwork as `load_raster`, but as PNG bytes that keep the transparent
/// parts: the SVG must show the sticker's own background through them.
fn embed_png(path: &Path, width_mm: f64, height_mm: f64) -> Result<Vec<u8>, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let img = if ext == "svg" {
        let (w, h, rgb) = render_svg(path, width_mm, height_mm)?;
        let mut rgba = Vec::with_capacity(rgb.len() / 3 * 4);
        for px in rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        image::RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| "No se pudo preparar el SVG".to_string())?
            .into()
    } else {
        let img = image::open(path).map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
        let (src_w, src_h) = (img.width(), img.height());
        if src_w == 0 || src_h == 0 {
            return Err("La imagen está vacía".into());
        }
        // Never above 300 dpi, and never upscaled: the embedded file stays
        // about the size the PDF already writes for the same sticker.
        let scale = (px_for(width_mm) as f64 / src_w as f64)
            .min(px_for(height_mm) as f64 / src_h as f64)
            .min(1.0);
        if scale < 1.0 {
            img.resize_exact(
                ((src_w as f64 * scale).round() as u32).max(1),
                ((src_h as f64 * scale).round() as u32).max(1),
                image::imageops::FilterType::Lanczos3,
            )
        } else {
            img
        }
    };

    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("No se pudo preparar el PNG: {e}"))?;
    Ok(png)
}

/// Artwork for the SVG as a `data:` URI. A JPEG that already fits at 300 dpi
/// travels byte for byte, like it does inside the PDF: turning it into a PNG
/// would multiply the file for no visible gain. A photo that has to shrink is
/// re-encoded as JPEG, never as PNG; everything else keeps its transparency.
fn embed_uri(path: &Path, width_mm: f64, height_mm: f64) -> Result<String, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if matches!(ext.as_str(), "jpg" | "jpeg") {
        let bytes = fs::read(path).map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
        let (src_w, src_h) = image::image_dimensions(path)
            .map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
        if src_w > 0 && src_h > 0 {
            if px_for(width_mm) >= src_w && px_for(height_mm) >= src_h {
                if jpeg_components(&bytes) == Some(3) {
                    return Ok(format!("data:image/jpeg;base64,{}", BASE64.encode(&bytes)));
                }
            }
            let img = image::open(path).map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
            let scale = (px_for(width_mm) as f64 / src_w as f64)
                .min(px_for(height_mm) as f64 / src_h as f64)
                .min(1.0);
            let img = if scale < 1.0 {
                img.resize_exact(
                    ((src_w as f64 * scale).round() as u32).max(1),
                    ((src_h as f64 * scale).round() as u32).max(1),
                    image::imageops::FilterType::Lanczos3,
                )
            } else {
                img
            };
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
                .encode_image(&img)
                .map_err(|e| format!("No se pudo comprimir la foto: {e}"))?;
            return Ok(format!("data:image/jpeg;base64,{}", BASE64.encode(&out)));
        }
    }

    let png = embed_png(path, width_mm, height_mm)?;
    Ok(format!("data:image/png;base64,{}", BASE64.encode(&png)))
}


/// The artwork's pixels for the clipboard: an SVG is rasterized at its own size
/// and 300 dpi, anything else is decoded as it came. tiny-skia keeps pixels
/// premultiplied, so the alpha is undone before handing them over.
pub fn clipboard_rgba(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext == "svg" {
        let tree = svg_tree(path)?;
        let size = tree.size();
        let (tw, th) = (size.width() as f64, size.height() as f64);
        if tw <= 0.0 || th <= 0.0 {
            return Err("El SVG no declara un tamaño utilizable".into());
        }
        let scale = (PRINT_DPI / 25.4).min(MAX_RASTER_PX as f64 / tw.max(th));
        let w = ((tw * scale).round() as u32).max(1);
        let h = ((th * scale).round() as u32).max(1);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
            .ok_or_else(|| "No se pudo crear el lienzo del SVG".to_string())?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(w as f32 / tw as f32, h as f32 / th as f32),
            &mut pixmap.as_mut(),
        );
        let mut bytes = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for px in pixmap.data().chunks_exact(4) {
            let a = px[3] as u32;
            if a == 0 {
                bytes.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let un = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
            bytes.extend_from_slice(&[un(px[0]), un(px[1]), un(px[2]), px[3]]);
        }
        return Ok((w as usize, h as usize, bytes));
    }

    let img = image::open(path).map_err(|e| format!("No se pudo abrir la imagen: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    Ok((w, h, rgba.into_raw()))
}

/// Writes the same sheet as SVG, one file per page: every copy is its own group
/// over a millimetre viewBox, so it can still be moved, resized or recoloured in
/// a vector editor instead of being a flattened PDF. The artwork travels inside
/// the file and the cut line is a real path.
pub fn export_svg(
    dest: &Path,
    pages: &[PageSpec],
    outline: Option<&Outline>,
) -> Result<Vec<PathBuf>, String> {
    if pages.is_empty() {
        return Err("La hoja no tiene páginas que exportar".into());
    }
    for page in pages {
        if !(page.width_mm > 0.0 && page.height_mm > 0.0) {
            return Err("La página tiene un tamaño no válido".into());
        }
    }

    // Every file once, at the largest size it is printed at, like the PDF.
    let mut unique: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    for page in pages {
        for item in &page.items {
            if !item.has_art() {
                continue;
            }
            let key = key_of(&item.path);
            if seen.insert(key.clone()) {
                labels.insert(key.clone(), item.name.clone());
                unique.push((key, item.path.clone()));
            }
        }
    }

    let mut aspects: HashMap<String, f64> = HashMap::new();
    let mut fitted: HashMap<String, (f64, f64)> = HashMap::new();
    for (key, path) in &unique {
        let label = label_of(&labels, key);
        let aspect = intrinsic_aspect(path).map_err(|e| format!("«{label}»: {e}"))?;
        aspects.insert(key.clone(), aspect);
        fitted.insert(key.clone(), (0.0, 0.0));
    }
    for page in pages {
        for item in &page.items {
            if !item.has_art() {
                continue;
            }
            let key = key_of(&item.path);
            let aspect = aspects.get(&key).copied().unwrap_or(1.0);
            let (w_mm, h_mm) = fit_inside(item.art_w_mm, item.art_h_mm, aspect);
            if let Some(slot) = fitted.get_mut(&key) {
                slot.0 = slot.0.max(w_mm);
                slot.1 = slot.1.max(h_mm);
            }
        }
    }

    let mut embeds: HashMap<String, String> = HashMap::new();
    for (key, path) in &unique {
        let (w_mm, h_mm) = fitted.get(key).copied().unwrap_or((0.0, 0.0));
        let label = label_of(&labels, key);
        let uri = embed_uri(path, w_mm, h_mm).map_err(|e| format!("«{label}»: {e}"))?;
        embeds.insert(key.clone(), uri);
    }

    let mut shapes: HashMap<String, contour::Shape> = HashMap::new();
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("hoja")
        .to_string();
    let parent = dest.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let mut written: Vec<PathBuf> = Vec::with_capacity(pages.len());

    for (page_index, page) in pages.iter().enumerate() {
        let mut svg = String::new();
        svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        svg.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{:.4}mm\" height=\"{:.4}mm\" viewBox=\"0 0 {:.4} {:.4}\">\n",
            page.width_mm, page.height_mm, page.width_mm, page.height_mm
        ));

        for item in &page.items {
            if !item.has_art() {
                continue;
            }
            let key = key_of(&item.path);
            let Some(payload) = embeds.get(&key) else {
                continue;
            };
            let aspect = aspects.get(&key).copied().unwrap_or(1.0);
            let (w_mm, h_mm) = fit_inside(item.art_w_mm, item.art_h_mm, aspect);
            if !(w_mm > 0.0 && h_mm > 0.0) {
                continue;
            }
            // Millimetres all the way down, the same units as the viewBox, so
            // an editor moving or resizing the group keeps it in proportion.
            let cx = item.x_mm + item.art_x_mm + item.art_w_mm / 2.0;
            let cy = item.y_mm + item.art_y_mm + item.art_h_mm / 2.0;
            svg.push_str(&format!(
                "  <g transform=\"translate({cx:.4} {cy:.4}) rotate({:.4})\">\n",
                item.rotation
            ));
            let name = item
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if !name.is_empty() {
                svg.push_str(&format!("    <title>{}</title>\n", xml_escape(name)));
            }

            // The silhouette is traced once per page and size, exactly like the
            // PDF, so the fill and the border follow the same line.
            let mut outline_d: Option<String> = None;
            let mut outline_fill: Option<String> = None;
            if let Some(outline) = outline {
                let cache_key =
                    format!("{}|{w_mm:.3}x{h_mm:.3}|{:.2}", key, outline.padding_mm);
                shapes.entry(cache_key.clone()).or_insert_with(|| {
                    contour::shape_from_file(&item.path, w_mm, h_mm, outline.padding_mm)
                        .unwrap_or_else(|_| contour::Shape::rectangle())
                });
                if let Some(shape) = shapes.get(&cache_key) {
                    let mut d = String::new();
                    for polygon in &shape.contours {
                        if polygon.len() < 2 {
                            continue;
                        }
                        for (i, (nx, ny)) in polygon.iter().enumerate() {
                            // Artwork-local point, relative to the art centre.
                            let lx = nx * w_mm - w_mm / 2.0;
                            let ly = ny * h_mm - h_mm / 2.0;
                            d.push_str(&format!(
                                "{}{lx:.4} {ly:.4} ",
                                if i == 0 { "M" } else { "L" }
                            ));
                        }
                        d.push_str("Z ");
                    }
                    if !d.is_empty() {
                        outline_fill = item_bg(item, Some(outline)).map(hex_of);
                        outline_d = Some(d.trim_end().to_string());
                    }
                }
            }

            if let (Some(d), Some(fill)) = (outline_d.as_deref(), outline_fill) {
                // Painted under the artwork: its transparency shows this fill.
                svg.push_str(&format!(
                    "    <path d=\"{d}\" fill=\"{fill}\" stroke=\"none\"/>\n"
                ));
            }
            svg.push_str(&format!(
                "    <image x=\"{:.4}\" y=\"{:.4}\" width=\"{w_mm:.4}\" height=\"{h_mm:.4}\" preserveAspectRatio=\"none\" xlink:href=\"{payload}\"/>\n",
                -w_mm / 2.0,
                -h_mm / 2.0
            ));
            if let Some(outline) = outline {
                if let Some(d) = outline_d {
                    svg.push_str(&format!(
                        "    <path d=\"{d}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{:.3}\" stroke-linejoin=\"round\"/>\n",
                        hex_of(outline.color),
                        outline.width_mm.max(0.05)
                    ));
                }
            }
            svg.push_str("  </g>\n");
        }

        svg.push_str("</svg>\n");
        let path = if page_index == 0 {
            dest.to_path_buf()
        } else {
            parent.join(format!("{stem}-{}.svg", page_index + 1))
        };
        fs::write(&path, svg).map_err(|e| format!("No se pudo guardar el SVG: {e}"))?;
        written.push(path);
    }
    Ok(written)
}

pub fn export(dest: &Path, pages: &[PageSpec], outline: Option<&Outline>) -> Result<(), String> {
    if pages.is_empty() {
        return Err("La hoja no tiene páginas que exportar".into());
    }
    for page in pages {
        if !(page.width_mm > 0.0 && page.height_mm > 0.0) {
            return Err("La página tiene un tamaño no válido".into());
        }
    }

    // Unique files, in order of appearance.
    let mut unique: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    for page in pages {
        for item in &page.items {
            if !item.has_art() {
                continue;
            }
            let key = key_of(&item.path);
            if seen.insert(key.clone()) {
                labels.insert(key.clone(), item.name.clone());
                unique.push((key, item.path.clone()));
            }
        }
    }

    // Real aspect ratio per file, then the largest size it is printed at; that
    // footprint decides the raster resolution.
    let mut sources: HashMap<String, Source> = HashMap::new();
    for (key, path) in &unique {
        let label = label_of(&labels, key);
        let aspect = intrinsic_aspect(path).map_err(|e| format!("«{label}»: {e}"))?;
        sources.insert(
            key.clone(),
            Source {
                aspect,
                fitted_w: 0.0,
                fitted_h: 0.0,
                index: None,
            },
        );
    }
    for page in pages {
        for item in &page.items {
            if !item.has_art() {
                continue;
            }
            let source = sources
                .get_mut(&key_of(&item.path))
                .expect("file registered above");
            let (w_mm, h_mm) = fit_inside(item.art_w_mm, item.art_h_mm, source.aspect);
            source.fitted_w = source.fitted_w.max(w_mm);
            source.fitted_h = source.fitted_h.max(h_mm);
        }
    }

    let mut shapes: HashMap<String, contour::Shape> = HashMap::new();
    let mut images: Vec<Raster> = Vec::new();
    for (key, path) in &unique {
        let source = sources.get_mut(key).expect("file registered above");
        let label = label_of(&labels, key);
        let raster = load_raster(path, source.fitted_w, source.fitted_h)
            .map_err(|e| format!("«{label}»: {e}"))?;
        source.index = Some(images.len());
        images.push(raster);
    }

    let page_count = pages.len();
    let page_ids: Vec<usize> = (0..page_count).map(|i| 3 + i * 2).collect();
    let content_ids: Vec<usize> = (0..page_count).map(|i| 4 + i * 2).collect();
    let image_base = 3 + page_count * 2;

    let mut objects: Vec<Vec<u8>> = Vec::with_capacity(2 + page_count * 2 + images.len());
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());

    let kids = page_ids
        .iter()
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push(format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>").into_bytes());

    let xobjects = images
        .iter()
        .enumerate()
        .map(|(i, _)| format!("/Im{i} {} 0 R", image_base + i))
        .collect::<Vec<_>>()
        .join(" ");

    for (page_idx, page) in pages.iter().enumerate() {
        let width_pt = mm_to_pt(page.width_mm);
        let height_pt = mm_to_pt(page.height_mm);

        let mut content = String::new();

        // The silhouette is traced once per item: the fill under that copy and
        // its border must follow exactly the same line.
        let mut item_shapes: Vec<Option<String>> = Vec::new();
        if let Some(outline) = outline {
            for item in &page.items {
                item_shapes.push(trace_shape(&sources, &mut shapes, outline, item));
            }
        }

        for (index, item) in page.items.iter().enumerate() {
            let Some(source) = sources.get(&key_of(&item.path)) else {
                continue;
            };
            let (Some(idx), aspect) = (source.index, source.aspect) else {
                continue;
            };
            if !item.has_art() {
                continue;
            }
            // Same "contain" behaviour as the on-screen preview.
            let (w_mm, h_mm) = fit_inside(item.art_w_mm, item.art_h_mm, aspect);
            let shape = item_shapes
                .get(index)
                .and_then(|key| key.as_ref())
                .and_then(|key| shapes.get(key));

            // Painted before the artwork: what the PNG leaves transparent
            // shows this copy's own background, not the paper.
            if let (Some(fill), Some(shape)) = (item_bg(item, outline), shape) {
                content.push_str(&format!(
                    "{:.4} {:.4} {:.4} rg\n",
                    fill[0], fill[1], fill[2]
                ));
                emit_shape(&mut content, shape, item, w_mm, h_mm, page.height_mm);
                content.push_str("f\n");
            }

            let w = mm_to_pt(w_mm);
            let h = mm_to_pt(h_mm);
            let (cx, cy, cos, sin) = item_transform(item, page.height_mm);
            // Turn around the footprint centre, then centre the image on it.
            content.push_str(&format!(
                "q\n{cos:.6} {:.6} {sin:.6} {cos:.6} {cx:.4} {cy:.4} cm\n{w:.4} 0 0 {h:.4} {:.4} {:.4} cm\n/Im{} Do\nQ\n",
                -sin,
                -w / 2.0,
                -h / 2.0,
                idx
            ));

            if let (Some(outline), Some(shape)) = (outline, shape) {
                // One continuous line, so the border follows the sticker
                // without a dash pattern restarting on every contour.
                content.push_str(&format!(
                    "{:.4} w {:.4} {:.4} {:.4} RG\n",
                    mm_to_pt(outline.width_mm.max(0.05)),
                    outline.color[0],
                    outline.color[1],
                    outline.color[2]
                ));
                emit_shape(&mut content, shape, item, w_mm, h_mm, page.height_mm);
                content.push_str("S\n");
            }
        }

        let content_bytes = content.into_bytes();
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.4} {:.4}] /Resources << /XObject << {} >> >> /Contents {} 0 R >>",
                width_pt, height_pt, xobjects, content_ids[page_idx]
            )
            .into_bytes(),
        );
        objects.push(stream_object(&content_bytes));
    }

    for image in &images {
        let filter = match image.compression {
            Codec::Flate => "/FlateDecode",
            Codec::Jpeg => "/DCTDecode",
        };
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter {} /Length {} >>\nstream\n",
            image.width,
            image.height,
            filter,
            image.stream.len()
        )
        .into_bytes();
        body.extend_from_slice(&image.stream);
        body.extend_from_slice(b"\nendstream");
        objects.push(body);
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len());
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }

    let xref_pos = out.len();
    let total = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {total}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        out.extend_from_slice(format!("{:010} 00000 n \n", offset).as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {total} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
            .as_bytes(),
    );

    fs::write(dest, &out).map_err(|e| format!("No se pudo guardar el PDF: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sns-pdf-{tag}-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn writes_multi_page_pdf() {
        let dir = temp_dir("pages");
        let img_path = dir.join("sticker.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 128]))
            .save(&img_path)
            .unwrap();

        let page = || PageSpec {
            width_mm: 210.0,
            height_mm: 297.0,
            items: vec![Item {
                path: img_path.clone(),
                name: "sticker".into(),
                bg: None,
                x_mm: 10.0,
                y_mm: 20.0,
                rotation: 0.0,
                art_x_mm: 0.0,
                art_y_mm: 0.0,
                art_w_mm: 50.0,
                art_h_mm: 50.0,
            }],
        };
        let dest = dir.join("out.pdf");
        export(&dest, &[page(), page(), page()], None).unwrap();

        let bytes = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("/Count 3"));
        // Every page carries its own drawing, never just the first one.
        assert_eq!(text.matches(" Do\n").count(), 3);
        assert!(text.contains("%%EOF"));
        assert!(text.contains("/Subtype /Image"));
        let startxref = text.rsplit("startxref").next().unwrap();
        let offset: usize = startxref
            .trim()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(bytes[offset..].starts_with(b"xref"));

        let _ = fs::remove_dir_all(&dir);
    }

    /// Noisy pixels: a photo-like JPEG, which is what the export must keep
    /// compressed instead of storing as raw RGB.
    fn noisy_jpeg(path: &Path, size: u32) {
        let mut img = image::RgbImage::new(size, size);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let v = ((x * 7 + y * 13) % 256) as u8;
            *px = image::Rgb([v, v.wrapping_mul(3), v.wrapping_add(17)]);
        }
        img.save_with_format(path, image::ImageFormat::Jpeg).unwrap();
    }

    #[test]
    fn writes_one_editable_svg_per_page() {
        let dir = temp_dir("svg-pages");
        let img_path = dir.join("sticker.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 128]))
            .save(&img_path)
            .unwrap();

        let page = || PageSpec {
            width_mm: 210.0,
            height_mm: 297.0,
            items: vec![Item {
                path: img_path.clone(),
                name: "sticker".into(),
                bg: None,
                x_mm: 10.0,
                y_mm: 20.0,
                rotation: 45.0,
                art_x_mm: 0.0,
                art_y_mm: 0.0,
                art_w_mm: 50.0,
                art_h_mm: 50.0,
            }],
        };

        let dest = dir.join("hoja.svg");
        let written = export_svg(&dest, &[page(), page()], None).unwrap();
        // SVG has no pages: each one is its own file, named after the first.
        assert_eq!(written.len(), 2);
        assert_eq!(written[0], dest);
        assert!(written[1].ends_with("hoja-2.svg"));

        let text = fs::read_to_string(&written[0]).unwrap();
        assert!(text.starts_with("<?xml"));
        assert!(text.contains("width=\"210.0000mm\""));
        // Every copy is its own group, turned where the sheet shows it.
        assert!(text.contains("rotate(45.0000)"));
        // The artwork travels inside the file instead of a link to a local path.
        assert!(text.contains("data:image/png;base64,"));
        assert!(!text.contains(&img_path.to_string_lossy().to_string()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn svg_embeds_a_jpeg_that_needs_no_downscale_byte_for_byte() {
        let dir = temp_dir("svg-jpeg");
        let img_path = dir.join("foto.jpg");
        noisy_jpeg(&img_path, 600);
        let source = fs::read(&img_path).unwrap();

        // 600 px at 50.8 mm is exactly 300 dpi: nothing has to be rescaled.
        let dest = dir.join("hoja.svg");
        export_svg(&dest, &[photo_page(&img_path, 50.8)], None).unwrap();

        let text = fs::read_to_string(&dest).unwrap();
        assert!(text.contains("data:image/jpeg;base64,"));
        let payload = text.split("data:image/jpeg;base64,").nth(1).unwrap();
        let payload = payload.split('"').next().unwrap();
        let decoded = BASE64.decode(payload).unwrap();
        assert_eq!(decoded, source, "the photo must travel untouched");

        let _ = fs::remove_dir_all(&dir);
    }

    fn photo_page(path: &Path, mm: f64) -> PageSpec {
        PageSpec {
            width_mm: 100.0,
            height_mm: 100.0,
            items: vec![Item {
                path: path.to_path_buf(),
                name: "sticker".into(),
                bg: None,
                x_mm: 0.0,
                y_mm: 0.0,
                rotation: 0.0,
                art_x_mm: 0.0,
                art_y_mm: 0.0,
                art_w_mm: mm,
                art_h_mm: mm,
            }],
        }
    }

    #[test]
    fn embeds_the_original_bytes_of_a_jpeg_that_needs_no_downscale() {
        let dir = temp_dir("jpeg-raw");
        let img_path = dir.join("foto.jpg");
        noisy_jpeg(&img_path, 600);
        let source = fs::read(&img_path).unwrap();

        let dest = dir.join("foto.pdf");
        // 600 px at 50.8 mm is exactly 300 dpi, so nothing has to be rescaled.
        export(&dest, &[photo_page(&img_path, 50.8)], None).unwrap();

        let pdf = fs::read(&dest).unwrap();
        assert!(String::from_utf8_lossy(&pdf).contains("/Filter /DCTDecode"));
        assert!(
            pdf.windows(source.len()).any(|window| window == source),
            "the photo must travel untouched"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reencodes_a_jpeg_that_has_to_be_rescaled() {
        let dir = temp_dir("jpeg-small");
        let img_path = dir.join("foto.jpg");
        noisy_jpeg(&img_path, 1200);
        let source = fs::read(&img_path).unwrap();

        let dest = dir.join("foto.pdf");
        export(&dest, &[photo_page(&img_path, 25.4)], None).unwrap();

        let pdf = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Filter /DCTDecode"));
        // 25.4 mm at 300 dpi needs 300 px, so the pixels were redrawn.
        assert!(text.contains("/Width 300 /Height 300"));
        assert!(!pdf.windows(source.len()).any(|window| window == source));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downscales_raster_to_print_resolution() {
        let dir = temp_dir("downscale");
        let img_path = dir.join("big.png");
        image::RgbaImage::from_pixel(1200, 1200, image::Rgba([0, 0, 255, 255]))
            .save(&img_path)
            .unwrap();

        let dest = dir.join("down.pdf");
        export(
            &dest,
            &[PageSpec {
                width_mm: 100.0,
                height_mm: 100.0,
                items: vec![Item {
                    path: img_path,
                    name: "sticker".into(),
                    bg: None,
                    x_mm: 0.0,
                    y_mm: 0.0,
                    rotation: 0.0,
                    art_x_mm: 0.0,
                    art_y_mm: 0.0,
                    art_w_mm: 25.4,
                    art_h_mm: 25.4,
                }],
            }],
            None,
        )
        .unwrap();

        let bytes = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        // 25.4 mm at 300 dpi is exactly 300 px, down from the 1200 px source.
        assert!(text.contains("/Width 300 /Height 300"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeps_aspect_ratio_inside_the_cut_box() {
        assert_eq!(fit_inside(100.0, 100.0, 2.0), (100.0, 50.0));
        assert_eq!(fit_inside(100.0, 100.0, 0.5), (50.0, 100.0));
        assert_eq!(fit_inside(100.0, 50.0, 1.0), (50.0, 50.0));
        assert_eq!(fit_inside(80.0, 40.0, 80.0 / 40.0), (80.0, 40.0));
        // Degenerate values must not produce NaN or negative sizes.
        assert_eq!(fit_inside(100.0, 100.0, 0.0), (100.0, 100.0));
        assert_eq!(fit_inside(0.0, 50.0, 1.0), (0.0, 50.0));
        assert_eq!(fit_inside(100.0, 100.0, f64::NAN), (100.0, 100.0));
    }

    #[test]
    fn pixel_math_edges() {
        assert_eq!(px_for(25.4), 300);
        assert_eq!(px_for(0.0), 1);
        // A4 height at 300 dpi, below the safety cap.
        assert_eq!(px_for(297.0), 3508);
        assert_eq!(px_for(10_000.0), MAX_RASTER_PX);
    }

    #[test]
    fn downscales_wide_raster_without_distorting_it() {
        let dir = temp_dir("wide");
        let img_path = dir.join("wide.png");
        image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 200, 30, 255]))
            .save(&img_path)
            .unwrap();

        let dest = dir.join("wide.pdf");
        export(
            &dest,
            &[PageSpec {
                width_mm: 100.0,
                height_mm: 100.0,
                items: vec![Item {
                    path: img_path,
                    name: "sticker".into(),
                    bg: None,
                    x_mm: 0.0,
                    y_mm: 0.0,
                    // Square box for a 2:1 image: the art is letterboxed.
                    rotation: 0.0,
                    art_x_mm: 0.0,
                    art_y_mm: 0.0,
                    art_w_mm: 25.4,
                    art_h_mm: 25.4,
                }],
            }],
            None,
        )
        .unwrap();

        let bytes = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Width 300 /Height 150"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn embeds_each_file_once_at_its_largest_size() {
        let dir = temp_dir("reuse");
        let img_path = dir.join("reuse.png");
        image::RgbaImage::from_pixel(1200, 1200, image::Rgba([40, 40, 40, 255]))
            .save(&img_path)
            .unwrap();

        let dest = dir.join("reuse.pdf");
        let item = |mm: f64| Item {
            path: img_path.clone(),
            name: "sticker".into(),
            bg: None,
            x_mm: 0.0,
            y_mm: 0.0,
            rotation: 0.0,
            art_x_mm: 0.0,
            art_y_mm: 0.0,
            art_w_mm: mm,
            art_h_mm: mm,
        };
        export(
            &dest,
            &[PageSpec {
                width_mm: 210.0,
                height_mm: 297.0,
                items: vec![item(25.4), item(50.8)],
            }],
            None,
        )
        .unwrap();

        let bytes = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        // 50.8 mm needs 600 px, so the shared XObject is stored at that size.
        assert!(text.contains("/Width 600 /Height 600"));
        assert_eq!(text.matches("/Subtype /Image").count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn outline_follows_the_silhouette() {
        let dir = temp_dir("outline");
        let path = dir.join("circle.png");
        let mut img = image::RgbaImage::from_pixel(120, 120, image::Rgba([0, 0, 0, 0]));
        for y in 0..120i32 {
            for x in 0..120i32 {
                let (dx, dy) = (x as f64 - 60.0, y as f64 - 60.0);
                if dx * dx + dy * dy <= 50.0 * 50.0 {
                    img.put_pixel(x as u32, y as u32, image::Rgba([200, 40, 40, 255]));
                }
            }
        }
        img.save(&path).unwrap();

        let dest = dir.join("outline.pdf");
        export(
            &dest,
            &[PageSpec {
                width_mm: 100.0,
                height_mm: 100.0,
                items: vec![Item {
                    path,
                    name: "sticker".into(),
                    bg: None,
                    x_mm: 10.0,
                    y_mm: 10.0,
                    rotation: 0.0,
                    art_x_mm: 0.0,
                    art_y_mm: 0.0,
                    art_w_mm: 50.0,
                    art_h_mm: 50.0,
                }],
            }],
            Some(&Outline {
                width_mm: 0.3,
                padding_mm: 1.0,
                color: color_from_hex("#000000").unwrap(),
                fill: color_from_hex("#ffffff"),
            }),
        )
        .unwrap();

        let bytes = fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(" m\n"), "outline path should start with a move");
        assert!(text.matches(" l\n").count() > 12, "outline should have many segments");
        assert!(text.contains("h\nS\n"), "outline path should be stroked");
        // The background covers the silhouette first, then the black border.
        assert!(text.contains("1.0000 1.0000 1.0000 rg\n"));
        assert!(text.contains("0.0000 0.0000 0.0000 RG\n"));
        assert!(text.contains("f\n"));
        assert!(
            text.find(" rg\n").unwrap() < text.find(" Do\n").unwrap(),
            "the background must be painted under the artwork"
        );
        assert!(
            text.find(" rg\n").unwrap() < text.find("RG\n").unwrap(),
            "the background must be painted under the border"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn item(rotation: f64) -> Item {
        Item {
            path: PathBuf::from("x.png"),
            name: "sticker".into(),
            bg: None,
            x_mm: 10.0,
            y_mm: 20.0,
            rotation,
            art_x_mm: 5.0,
            art_y_mm: 3.0,
            art_w_mm: 50.0,
            art_h_mm: 34.0,
        }
    }

    #[test]
    fn the_rotation_turns_the_artwork_around_its_own_centre() {
        let (cx, cy, cos, sin) = item_transform(&item(90.0), 297.0);
        assert!((cx - mm_to_pt(40.0)).abs() < 1e-9);
        assert!((cy - mm_to_pt(297.0 - 20.0 - 20.0)).abs() < 1e-9);
        assert!(cos.abs() < 1e-9 && (sin - 1.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_missing_file() {
        let dir = temp_dir("missing");
        let dest = dir.join("out.pdf");
        let result = export(
            &dest,
            &[PageSpec {
                width_mm: 100.0,
                height_mm: 100.0,
                items: vec![Item {
                    path: dir.join("nope.png"),
                    name: "sticker".into(),
                    bg: None,
                    x_mm: 0.0,
                    y_mm: 0.0,
                    rotation: 0.0,
                    art_x_mm: 0.0,
                    art_y_mm: 0.0,
                    art_w_mm: 10.0,
                    art_h_mm: 10.0,
                }],
            }],
            None,
        );
        assert!(result.is_err());
        assert!(!dest.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}


