//! Pictures, animations and font samples.

use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use eframe::egui::ColorImage;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, Limits};
use resvg::{tiny_skia, usvg};

use crate::doc::{self, Doc, Loaded};

/// Graphics cards refuse larger textures.
const MAX_SIDE: u32 = 8192;

pub struct Picture {
    pub frames: Vec<(ColorImage, Duration)>,
    /// Drawn in the theme's ink colour.
    pub ink: bool,
}

const DIRECT: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "webp", "gif", "bmp", "ico", "cur", "tif", "tiff", "tga", "dds",
    "hdr", "exr", "ff", "qoi", "pbm", "pgm", "ppm", "pnm", "pam",
];
/// Read by ImageMagick, which Toren ships.
const MAGICK: &[&str] = &[
    "psd", "psb", "heic", "heif", "avif", "jp2", "j2k", "jpx", "xcf", "pcx", "xpm", "xbm", "sgi", "rgb", "wbmp", "fits", "dcm",
    "cr2", "cr3", "nef", "arw", "dng", "raf", "orf", "rw2", "pef", "srw", "wmf", "emf", "eps",
];

pub fn handles(ext: &str) -> bool {
    DIRECT.contains(&ext) || MAGICK.contains(&ext) || matches!(ext, "svg" | "svgz" | "jxl" | "kra" | "ora")
}

pub fn to_color(image: DynamicImage) -> ColorImage {
    let image = if image.width().max(image.height()) > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    decode_with_profile(bytes).map(|d| d.0)
}

/// With the colour profile, which a saved copy keeps.
fn decode_with_profile(bytes: &[u8]) -> Result<(DynamicImage, Option<Vec<u8>>)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let turn = decoder.orientation()?;
    let profile = decoder.icc_profile().ok().flatten();
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(turn);
    Ok((image, profile))
}

/// A picture no larger than a side, for the pages of a comic.
pub fn within(bytes: &[u8], side: u32) -> Option<ColorImage> {
    let image = decode(bytes).ok()?;
    Some(to_color(if image.width() > side { image.resize(side, side * 3, image::imageops::FilterType::Triangle) } else { image }))
}

/// The one picture of a file in its full size.
pub fn still(bytes: &[u8], ext: &str) -> Result<(DynamicImage, Option<Vec<u8>>)> {
    Ok(match ext {
        "jxl" => (DynamicImage::from_decoder(jxl_oxide::integration::JxlDecoder::new(Cursor::new(bytes))?)?, None),
        "kra" | "ora" => decode_with_profile(&merged(bytes)?)?,
        _ if MAGICK.contains(&ext) => decode_with_profile(&magick(bytes, ext)?)?,
        // TGA has no mark of its own to be known by
        "tga" => (image::load_from_memory_with_format(bytes, image::ImageFormat::Tga)?, None),
        _ => decode_with_profile(bytes)?,
    })
}

/// Any picture as it is shown, drawings too.
pub fn drawn(path: &Path, ext: &str) -> Result<DynamicImage> {
    if !matches!(ext, "svg" | "svgz") {
        return Ok(still(&doc::read(path)?, ext)?.0);
    }
    let (image, ..) = svg(&doc::read(path)?, 3000.0)?;
    let [w, h] = image.size;
    let bytes = image.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
    Ok(image::RgbaImage::from_raw(w as u32, h as u32, bytes).context("it has no size")?.into())
}

/// For the grid: no side longer than `side`.
pub fn small(path: &Path, ext: &str, side: u32) -> Result<ColorImage> {
    let bytes = doc::read(path)?;
    if matches!(ext, "svg" | "svgz") {
        return Ok(svg(&bytes, side as f32)?.0);
    }
    let image = still(&bytes, ext)?.0;
    Ok(to_color(if image.width().max(image.height()) > side { image.thumbnail(side, side) } else { image }))
}

/// What the camera wrote down.
fn photo(bytes: &[u8]) -> Vec<(&'static str, String)> {
    use exif::{In, Tag, Value};
    let Ok(all) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else { return Vec::new() };
    let words = |tag: Tag| -> Option<String> {
        let field = all.get_field(tag, In::PRIMARY)?;
        let s = match &field.value {
            Value::Ascii(v) => v.iter().map(|s| String::from_utf8_lossy(s)).collect::<Vec<_>>().join(" "),
            _ => field.display_value().with_unit(&all).to_string(),
        };
        let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string();
        (!s.is_empty()).then_some(s)
    };
    let camera = match (words(Tag::Make), words(Tag::Model)) {
        // many models begin with the maker's name
        (Some(make), Some(model)) => {
            let first = make.split(' ').next().unwrap_or("").to_lowercase();
            Some(if model.to_lowercase().starts_with(&first) { model } else { format!("{make} {model}") })
        }
        (make, model) => model.or(make),
    };
    // 2026:12:31 23:59:00 is how a photo has it
    let taken = words(Tag::DateTimeOriginal).map(|t| match t.split_once(' ') {
        Some((day, time)) => format!("{} {time}", day.replace(':', "-")),
        None => t,
    });
    let angle = |tag: Tag, side: Tag, minus: &str| -> Option<f64> {
        let Value::Rational(v) = &all.get_field(tag, In::PRIMARY)?.value else { return None };
        let n = |i: usize| v.get(i).map(|r| r.to_f64()).filter(|n| n.is_finite());
        let size = n(0)? + n(1).unwrap_or(0.0) / 60.0 + n(2).unwrap_or(0.0) / 3600.0;
        Some(if words(side).is_some_and(|s| s.starts_with(minus)) { -size } else { size })
    };
    let place = angle(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S").zip(angle(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W"));
    [
        ("Camera", camera),
        ("Taken", taken),
        ("Lens", words(Tag::LensModel)),
        ("Exposure", words(Tag::ExposureTime)),
        ("Aperture", words(Tag::FNumber)),
        ("ISO", words(Tag::PhotographicSensitivity)),
        ("Focal length", words(Tag::FocalLength)),
        ("Place", place.filter(|p| *p != (0.0, 0.0)).map(|(a, b)| format!("{a:.5}, {b:.5}"))),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k, v?)))
    .collect()
}

/// A picture inside a document.
pub fn embedded(bytes: &[u8], name: &str) -> Option<ColorImage> {
    if name.to_lowercase().ends_with(".svg") {
        return svg(bytes, 1200.0).ok().map(|x| x.0);
    }
    decode(bytes).ok().map(|i| {
        let i = if i.width() > 1600 { i.resize(1600, 4000, image::imageops::FilterType::Triangle) } else { i };
        to_color(i)
    })
}

fn animation<'a>(decoder: impl AnimationDecoder<'a>) -> Result<Vec<(ColorImage, Duration)>> {
    let mut frames = Vec::new();
    let mut room = 512usize << 20;
    for frame in decoder.into_frames() {
        let frame = frame?;
        let wait = Duration::from(frame.delay()).max(Duration::from_millis(20));
        let image = to_color(DynamicImage::ImageRgba8(frame.into_buffer()));
        let Some(left) = room.checked_sub(image.pixels.len() * 4) else { break };
        room = left;
        frames.push((image, wait));
    }
    if frames.is_empty() {
        bail!("it has no pictures");
    }
    Ok(frames)
}

pub fn load(path: &Path, ext: &str) -> Result<Loaded> {
    let bytes = doc::read(path)?;
    let mut size = None;
    let frames = match ext {
        "svg" | "svgz" => {
            let (image, w, h) = svg(&bytes, 2000.0)?;
            size = Some((w.round() as u32, h.round() as u32));
            vec![(image, Duration::ZERO)]
        }
        "gif" => animation(image::codecs::gif::GifDecoder::new(Cursor::new(&bytes))?)?,
        "webp" if image::codecs::webp::WebPDecoder::new(Cursor::new(&bytes)).is_ok_and(|d| d.has_animation()) => {
            animation(image::codecs::webp::WebPDecoder::new(Cursor::new(&bytes))?)?
        }
        "png" | "apng" if image::codecs::png::PngDecoder::new(Cursor::new(&bytes)).is_ok_and(|d| d.is_apng().unwrap_or(false)) => {
            animation(image::codecs::png::PngDecoder::new(Cursor::new(&bytes))?.apng()?)?
        }
        _ => {
            let (image, _) = still(&bytes, ext)?;
            size = Some((image.width(), image.height()));
            vec![(to_color(image), Duration::ZERO)]
        }
    };
    let [w, h] = frames[0].0.size;
    let (w, h) = size.unwrap_or((w as u32, h as u32));
    let count = frames.len();
    let mut loaded = Loaded::new(Doc::Picture(Picture { frames, ink: false })).fact("Size", format!("{w} × {h}"));
    // a damaged note of the camera must not cost the picture
    for (name, value) in std::panic::catch_unwind(|| photo(&bytes)).unwrap_or_default() {
        loaded = loaded.fact(name, value);
    }
    Ok(if count > 1 { loaded.fact("Frames", count) } else { loaded })
}

/// Krita and OpenRaster files carry the finished picture beside their layers.
fn merged(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut out = Vec::new();
    zip.by_name("mergedimage.png")?.take(doc::MAX_MEMBER).read_to_end(&mut out)?;
    Ok(out)
}

/// The file goes in through stdin: ImageMagick gives characters in a file name a
/// meaning of their own.
fn magick(bytes: &[u8], ext: &str) -> Result<Vec<u8>> {
    let mut child = Command::new("timeout")
        .args(["40", "magick", "-limit", "memory", "1GiB", "-limit", "disk", "1GiB"])
        .arg(format!("{ext}:-[0]"))
        .args(["-auto-orient", "png:-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("ImageMagick is not installed")?;
    let mut stdin = child.stdin.take().context("no input")?;
    let out = std::thread::scope(|s| {
        s.spawn(move || stdin.write_all(bytes));
        child.wait_with_output()
    })?;
    if out.stdout.is_empty() {
        bail!("ImageMagick could not read this {} file", ext.to_uppercase());
    }
    Ok(out.stdout)
}

fn svg(bytes: &[u8], side: f32) -> Result<(ColorImage, f32, f32)> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    // a drawing may name other files; it is shown without them
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(bytes, &options)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = (side / w.max(h)).max(0.01);
    let mut map = tiny_skia::Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32).context("it has no size")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut map.as_mut());
    let size = [map.width() as usize, map.height() as usize];
    Ok((ColorImage::from_rgba_premultiplied(size, map.data()), w, h))
}

struct Outline(String, f32, f32);

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0 += &format!("M{} {}", self.1 + x, self.2 - y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0 += &format!("L{} {}", self.1 + x, self.2 - y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0 += &format!("Q{} {} {} {}", self.1 + a, self.2 - b, self.1 + x, self.2 - y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let (ox, oy) = (self.1, self.2);
        self.0 += &format!("C{} {} {} {} {} {}", ox + a, oy - b, ox + c, oy - d, ox + x, oy - y);
    }
    fn close(&mut self) {
        self.0.push('Z');
    }
}

/// WOFF is a font whose tables are compressed one by one.
fn unwoff(b: &[u8]) -> Result<Vec<u8>> {
    let u16_at = |i: usize| b.get(i..i + 2).map(|x| u16::from_be_bytes([x[0], x[1]]) as usize).context("it is cut short");
    let u32_at = |i: usize| b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]) as usize).context("it is cut short");
    let count = u16_at(12)?;
    let mut out = b.get(4..8).context("it is cut short")?.to_vec();
    out.extend((count as u16).to_be_bytes());
    out.extend([0; 6]);
    out.resize(12 + count * 16, 0);
    for t in 0..count {
        let e = 44 + t * 20;
        let (at, packed, full) = (u32_at(e + 4)?, u32_at(e + 8)?, u32_at(e + 12)?);
        let data = b.get(at..at.saturating_add(packed)).context("it is cut short")?;
        let start = out.len();
        if packed < full {
            flate2::read::ZlibDecoder::new(data).take(doc::MAX_MEMBER).read_to_end(&mut out)?;
        } else {
            out.extend(data);
        }
        let len = out.len() - start;
        out.resize(out.len().next_multiple_of(4), 0);
        let d = 12 + t * 16;
        out[d..d + 4].copy_from_slice(&b[e..e + 4]);
        out[d + 8..d + 12].copy_from_slice(&(start as u32).to_be_bytes());
        out[d + 12..d + 16].copy_from_slice(&(len as u32).to_be_bytes());
    }
    Ok(out)
}

pub fn font(path: &Path) -> Result<Loaded> {
    let mut bytes = doc::read(path)?;
    if bytes.starts_with(b"wOFF") {
        bytes = unwoff(&bytes)?;
    }
    let face = ttf_parser::Face::parse(&bytes, 0)?;
    let em = face.units_per_em() as f32;
    let has = |s: &str| s.chars().filter(|c| *c != ' ').all(|c| face.glyph_index(c).is_some());
    let mut samples: Vec<(String, f32)> = Vec::new();
    let latin = "The quick brown fox jumps over the lazy dog";
    if has(latin) {
        for size in [84.0, 56.0, 36.0, 24.0] {
            samples.push((latin.into(), size));
        }
        for s in ["ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz", "0123456789  .,:;!?&@#%()[]{}", "áéíóú ñ ç ß ø å  € £ ₹"] {
            if has(s) {
                samples.push((s.into(), 44.0));
            }
        }
    } else {
        // a symbol or other-script font: its own first characters
        let mut chars = Vec::new();
        for table in face.tables().cmap.into_iter().flat_map(|c| c.subtables).filter(|t| t.is_unicode()) {
            table.codepoints(|c| if chars.len() < 160 && c > 32 { chars.extend(char::from_u32(c)) });
        }
        for row in chars.chunks(16) {
            samples.push((row.iter().flat_map(|c| [*c, ' ']).collect(), 52.0));
        }
    }
    let (mut body, mut y, mut wide) = (String::new(), 0.0f32, 1.0f32);
    for (line, size) in &samples {
        let scale = size / em;
        y += size * 1.35;
        let mut pen = Outline(String::new(), 0.0, 0.0);
        for c in line.chars() {
            if let Some(g) = face.glyph_index(c) {
                face.outline_glyph(g, &mut pen);
                pen.1 += face.glyph_hor_advance(g).unwrap_or(0) as f32;
            } else {
                pen.1 += em * 0.3;
            }
        }
        wide = wide.max(pen.1 * scale);
        body += &format!("<path fill=\"#fff\" transform=\"translate(0 {y}) scale({scale})\" d=\"{}\"/>", pen.0);
    }
    let svg_text = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{wide}\" height=\"{}\">{body}</svg>", y + 40.0);
    let (image, ..) = svg(svg_text.as_bytes(), wide.max(y + 40.0).min(4000.0))?;
    let named = |id| face.names().into_iter().filter(|n| n.name_id == id).find_map(|n| n.to_string());
    let mut loaded = Loaded::new(Doc::Picture(Picture { frames: vec![(image, Duration::ZERO)], ink: true }));
    for (label, id) in [("Family", 1), ("Style", 2), ("Version", 5), ("Designer", 9), ("Licence", 13)] {
        if let Some(v) = named(id) {
            loaded = loaded.fact(label, v);
        }
    }
    Ok(loaded.fact("Characters", face.number_of_glyphs()))
}
