//! PDF files and comics: pages drawn one at a time, when they come into view,
//! with the words on them for finding and copying.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Result, bail};
use eframe::egui::{ColorImage, Context, Rect, pos2};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context as Reading, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache,
    InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use hayro::hayro_syntax::object::{Array, Dict, Name, ObjRef, Object, String as PdfString};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{self, Affine, BezPath};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::ImageReader;

use crate::doc::{self, Doc, Loaded};
use crate::{office, picture};

/// One entry of a document's table of contents.
pub struct Chapter {
    pub depth: usize,
    pub title: String,
    pub page: usize,
}

/// A letter and its place on the page, in points from the top left. The spaces and
/// line ends a PDF leaves out are put back, with an empty place.
#[derive(Clone, Copy, Debug)]
pub struct Letter {
    pub c: char,
    pub rect: Rect,
}

pub struct Ask {
    page: usize,
    scale: f32,
    small: bool,
    ctx: Context,
}

pub struct Answer<T> {
    pub page: usize,
    pub scale: f32,
    /// For the previews at the side.
    pub small: bool,
    pub what: Option<T>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Web(String),
    /// A page, and the points from its top.
    Page(usize, f32),
}

impl std::fmt::Display for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Link::Web(to) => f.write_str(to),
            Link::Page(page, _) => write!(f, "Page {}", page + 1),
        }
    }
}

#[derive(Default)]
pub struct Written {
    pub letters: Vec<Letter>,
    pub links: Vec<(Rect, Link)>,
}

pub struct Words {
    ask: Sender<Ask>,
    pub ready: Receiver<Answer<Written>>,
}

impl Words {
    pub fn request(&self, page: usize, ctx: &Context) {
        let _ = self.ask.send(Ask { page, scale: 1.0, small: false, ctx: ctx.clone() });
    }
}

pub struct Pages {
    /// Width and height of each page, in points.
    pub sizes: Vec<[f32; 2]>,
    pub contents: Vec<Chapter>,
    /// Comics have none.
    pub words: Option<Words>,
    /// Reads the words in the picture of a page, for scans.
    pub scan: Option<Words>,
    /// From the page as it is shown to the PDF's own measure.
    pub spaces: Vec<[f64; 6]>,
    ask: Sender<Ask>,
    pub ready: Receiver<Answer<ColorImage>>,
}

impl Pages {
    pub fn request(&self, page: usize, scale: f32, small: bool, ctx: &Context) {
        let _ = self.ask.send(Ask { page, scale, small, ctx: ctx.clone() });
    }
}

/// Answers the newest request first: the pages scrolled past can wait.
fn serve<T>(ask: Receiver<Ask>, ready: Sender<Answer<T>>, mut make: impl FnMut(usize, f32) -> Option<T>) {
    let mut waiting = Vec::new();
    loop {
        if waiting.is_empty() {
            match ask.recv() {
                Ok(a) => waiting.push(a),
                Err(_) => return,
            }
        }
        waiting.extend(ask.try_iter());
        let Some(Ask { page, scale, small, ctx }) = waiting.pop() else { continue };
        // a damaged page must not end the pages after it
        let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(page, scale))).ok().flatten();
        if ready.send(Answer { page, scale, small, what }).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

pub fn pdf(path: &Path, password: &str) -> Result<Loaded> {
    let data = Arc::new(doc::read(path)?);
    let pdf = match Pdf::new_with_password(data, password) {
        Ok(p) => Arc::new(p),
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => {
            return Ok(Loaded::new(Doc::Locked { wrong: !password.is_empty() }));
        }
        Err(LoadPdfError::Decryption(_)) => bail!("this PDF is protected in a way that cannot be read"),
        Err(_) => bail!("the PDF is damaged"),
    };
    let sizes: Vec<[f32; 2]> = pdf.pages().iter().map(|p| <[f32; 2]>::from(p.render_dimensions())).collect();
    if sizes.is_empty() {
        bail!("the PDF has no pages");
    }
    let count = sizes.len();
    // a damaged table of contents must not cost the pages
    let contents = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| contents(&pdf))).unwrap_or_default();
    let (ask, asked) = channel();
    let (done, ready) = channel();
    let spaces = pdf.pages().iter().map(|p| p.initial_transform(true).to_kurbo().inverse().as_coeffs()).collect();
    let (own, scanned) = (pdf.clone(), pdf.clone());
    std::thread::spawn(move || {
        let cache = RenderCache::new();
        let settings = InterpreterSettings::default();
        serve(asked, done, |i, scale| {
            let page = own.pages().get(i)?;
            let (w, h) = page.render_dimensions();
            // the picture's sides are 16-bit
            let scale = scale.min(8000.0 / w.max(h)).max(0.05);
            let look = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
            let map = render(page, &cache, &settings, &RenderSettings::default(), &look);
            let size = [map.width() as usize, map.height() as usize];
            Some(ColorImage::from_rgba_premultiplied(size, map.data_as_u8_slice()))
        });
    });
    let (ask_words, asked) = channel();
    let (done, words_ready) = channel();
    std::thread::spawn(move || {
        let cache = InterpreterCache::new();
        let places = Places::new(&pdf);
        serve(asked, done, |i, _| Some(Written { letters: letters(&pdf, i, &cache)?, links: links(&pdf, i, &places) }));
    });
    let words = Some(Words { ask: ask_words, ready: words_ready });
    let (ask_scan, asked) = channel();
    let (done, scan_ready) = channel();
    std::thread::spawn(move || {
        serve(asked, done, |i, _| {
            let page = scanned.pages().get(i)?;
            let (w, h) = page.render_dimensions();
            // about 200 dots an inch
            let scale = (200.0_f32 / 72.0).min(4400.0 / w.max(h));
            let look = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
            // a cache of its own for each page: the pictures of a long scan are large
            let map = render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &look);
            let image = image::RgbaImage::from_raw(map.width() as u32, map.height() as u32, map.data_as_u8_slice().to_vec())?;
            let mut letters = crate::ocr::read(&image.into()).ok()?;
            for l in &mut letters {
                l.rect = l.rect / scale;
            }
            Some(Written { letters, links: Vec::new() })
        });
    });
    let scan = Some(Words { ask: ask_scan, ready: scan_ready });
    Ok(Loaded::new(Doc::Pages(Pages { sizes, contents, words, scan, spaces, ask, ready })).fact("Pages", count))
}

/// The first page, for the grid.
pub fn cover(path: &Path, side: f32) -> Option<ColorImage> {
    let pdf = Pdf::new(Arc::new(doc::read(path).ok()?)).ok()?;
    let page = pdf.pages().first()?;
    let (w, h) = page.render_dimensions();
    let scale = side / w.max(h).max(1.0);
    let look = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
    let map = render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &look);
    Some(ColorImage::from_rgba_premultiplied([map.width() as usize, map.height() as usize], map.data_as_u8_slice()))
}

pub fn comic(path: &Path) -> Result<Loaded> {
    let mut zip = office::open_zip(path)?;
    let picture = |n: &str| ["jpg", "jpeg", "png", "webp", "gif", "bmp"].contains(&doc::extension(Path::new(n)).as_str());
    let mut names: Vec<String> = zip.file_names().filter_map(|n| Some(n.ok()?.into_owned())).filter(|n| picture(n)).collect();
    names.sort_by_key(|n| office::natural(n));
    let mut sizes = Vec::new();
    names.retain(|n| {
        let size = office::member(&mut zip, n).ok().and_then(|b| {
            ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok()
        });
        // shown about as wide as a printed page
        sizes.extend(size.map(|(w, h)| [700.0, 700.0 * h as f32 / w.max(1) as f32]));
        size.is_some()
    });
    if names.is_empty() {
        bail!("the comic has no pictures");
    }
    let count = names.len();
    let (ask, asked) = channel();
    let (done, ready) = channel();
    std::thread::spawn(move || {
        serve(asked, done, |i, scale| {
            let most = if scale < 0.5 { 400 } else { 1600 };
            picture::within(&office::member(&mut zip, names.get(i)?).ok()?, most)
        });
    });
    Ok(Loaded::new(Doc::Pages(Pages { sizes, contents: Vec::new(), words: None, scan: None, spaces: Vec::new(), ask, ready })).fact("Pages", count))
}

/// Collects the letters that drawing a page would show.
#[derive(Default)]
struct Scribe {
    letters: Vec<Letter>,
}

impl Scribe {
    fn run(&mut self, run: &GlyphRun<'_, '_>, place: Affine) {
        let mut new = Vec::new();
        for glyph in run.glyphs() {
            let (words, wide) = match &**glyph {
                Glyph::Outline(g) => (g.as_unicode(), g.advance_width()),
                Glyph::Type3(g) => (g.as_unicode(), g.advance_width()),
            };
            // letters are drawn on a square of a thousand units
            let wide = wide.unwrap_or(500.0) as f64;
            let words = match words {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let count = words.chars().count() as f64;
            for (i, c) in words.chars().enumerate() {
                let (from, to) = (wide * i as f64 / count, wide * (i as f64 + 1.0) / count);
                let r = (place * glyph.transform()).transform_rect_bbox(kurbo::Rect::new(from, -220.0, to, 780.0));
                let rect = Rect::from_min_max(pos2(r.x0 as f32, r.y0 as f32), pos2(r.x1 as f32, r.y1 as f32));
                if rect.is_finite() && !c.is_control() {
                    new.push(Letter { c: if c == '\u{a0}' { ' ' } else { c }, rect });
                }
            }
        }
        // outlined and false bold letters are drawn twice
        let twice = |(a, b): (&Letter, &Letter)| a.c == b.c && a.rect.min.distance(b.rect.min) < b.rect.height() * 0.1;
        if self.letters.len() >= new.len() && self.letters[self.letters.len() - new.len()..].iter().zip(&new).all(twice) {
            return;
        }
        for letter in new {
            self.add(letter);
        }
    }

    fn add(&mut self, next: Letter) {
        if let Some(last) = self.letters.last().copied() {
            let high = last.rect.height().min(next.rect.height()).max(0.1);
            let line = (last.rect.center().y - next.rect.center().y).abs() < high * 0.5;
            let gap = next.rect.left() - last.rect.right();
            let between = if !line {
                Some('\n')
            } else {
                (!last.c.is_whitespace() && next.c != ' ' && !(-high..high * 0.18).contains(&gap)).then_some(' ')
            };
            if let Some(c) = between {
                let end = last.rect.right_top();
                self.letters.push(Letter { c, rect: Rect::from_min_max(end, last.rect.right_bottom()) });
            }
        }
        self.letters.push(next);
    }
}

impl<'a> Device<'a> for Scribe {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        self.run(run, props.transform);
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn letters<'a>(pdf: &'a Pdf, page: usize, cache: &InterpreterCache<'a>) -> Option<Vec<Letter>> {
    let page = pdf.pages().get(page)?;
    let (w, h) = page.render_dimensions();
    let whole = kurbo::Rect::new(0.0, 0.0, w as f64, h as f64);
    let place = page.initial_transform(true).to_kurbo();
    let mut reading = Reading::new(place, whole, cache, page.xref(), InterpreterSettings::default());
    let mut scribe = Scribe::default();
    interpret_page(page, &mut reading, &mut scribe);
    Some(scribe.letters)
}

/// Where the words of `query` are: the first letter and the one after the last.
pub fn find(letters: &[Letter], query: &str) -> Vec<(usize, usize)> {
    let plain = |c: char| if c.is_whitespace() { ' ' } else { c.to_lowercase().next().unwrap_or(c) };
    let query: Vec<char> = query.chars().map(plain).collect();
    if query.is_empty() {
        return Vec::new();
    }
    let text: Vec<char> = letters.iter().map(|l| plain(l.c)).collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at + query.len() <= text.len() {
        if text[at..at + query.len()] == query[..] {
            found.push((at, at + query.len()));
            at += query.len();
        } else {
            at += 1;
        }
    }
    found
}

/// One box for each line of a run of letters.
pub fn lines(letters: &[Letter]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for l in letters.iter().filter(|l| l.c != '\n' && l.rect.width() > 0.0) {
        match out.last_mut() {
            Some(r) if (r.center().y - l.rect.center().y).abs() < r.height() * 0.5 && l.rect.left() >= r.left() - 1.0 => {
                *r = r.union(l.rect)
            }
            _ => out.push(l.rect),
        }
    }
    out
}

/// The place between two letters that is nearest to a point on the page.
pub fn nearest(letters: &[Letter], x: f32, y: f32) -> Option<usize> {
    let far = |r: &Rect| {
        let dy = (r.top() - y).max(y - r.bottom()).max(0.0);
        let dx = (r.left() - x).max(x - r.right()).max(0.0);
        // the line counts more than the place in it
        dy * 20.0 + dx
    };
    let seen = letters.iter().enumerate().filter(|(_, l)| l.rect.width() > 0.0);
    let (i, l) = seen.min_by(|a, b| far(&a.1.rect).total_cmp(&far(&b.1.rect)))?;
    Some(if x > l.rect.center().x { i + 1 } else { i })
}

fn title_of(bytes: &[u8]) -> String {
    let words = match bytes {
        [0xfe, 0xff, rest @ ..] => encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0,
        [0xff, 0xfe, rest @ ..] => encoding_rs::UTF_16LE.decode_without_bom_handling(rest).0,
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest),
        other => encoding_rs::WINDOWS_1252.decode_without_bom_handling(other).0,
    };
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The places a PDF gives a name to.
fn named<'a>(node: &Dict<'a>, depth: usize, out: &mut HashMap<Vec<u8>, Object<'a>>) {
    let mut pairs = node.get::<Array<'_>>("Names").into_iter().flat_map(|a| a.iter::<Object<'_>>());
    while let (Some(name), Some(place)) = (pairs.next(), pairs.next()) {
        if let Some(name) = name.into_string() {
            out.insert(name.as_bytes().to_vec(), place);
        }
    }
    if depth < 20 && out.len() < 100_000 {
        for kid in node.get::<Array<'_>>("Kids").into_iter().flat_map(|a| a.iter::<Dict<'_>>()) {
            named(&kid, depth + 1, out);
        }
    }
}

/// Finds the page a link or a chapter leads to.
struct Places<'a> {
    pdf: &'a Pdf,
    pages: HashMap<(u32, i32), usize>,
    names: HashMap<Vec<u8>, Object<'a>>,
    old: Option<Dict<'a>>,
}

impl<'a> Places<'a> {
    fn new(pdf: &'a Pdf) -> Self {
        let id = |(i, p): (usize, &hayro::hayro_syntax::page::Page<'_>)| p.raw().obj_id().map(|id| ((id.obj_number, id.gen_number), i));
        let pages = pdf.pages().iter().enumerate().filter_map(id).collect();
        let root = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id());
        let mut names = HashMap::new();
        if let Some(tree) = root.as_ref().and_then(|r| r.get::<Dict<'_>>("Names")?.get::<Dict<'_>>("Dests")) {
            named(&tree, 0, &mut names);
        }
        Self { pdf, pages, names, old: root.and_then(|r| r.get::<Dict<'_>>("Dests")) }
    }

    /// The page, and the points from its top.
    fn find(&self, place: Object<'a>) -> Option<(usize, f32)> {
        let mut place = place;
        for _ in 0..4 {
            place = match place {
                Object::Array(a) => {
                    let page = match a.raw_iter().next()?.as_obj_ref() {
                        Some(ObjRef { obj_number, gen_number }) => *self.pages.get(&(obj_number, gen_number))?,
                        None => a.iter::<i32>().next().and_then(|n| usize::try_from(n).ok())?,
                    };
                    return Some((page, self.top(page, &a).unwrap_or(0.0))).filter(|p| p.0 < self.pdf.pages().len());
                }
                Object::Dict(d) => d.get::<Object<'_>>("D")?,
                Object::String(s) => self.names.get(s.as_bytes())?.clone(),
                Object::Name(n) => self.old.as_ref()?.get::<Object<'_>>(n)?,
                _ => return None,
            };
        }
        None
    }

    fn top(&self, page: usize, place: &Array<'a>) -> Option<f32> {
        let parts: Vec<Object<'_>> = place.iter::<Object<'_>>().collect();
        let Object::Name(how) = parts.get(1)? else { return None };
        let number = |i: usize| parts.get(i).cloned().and_then(Object::into_f32).map(f64::from);
        let at = match how.as_str() {
            "XYZ" => (number(2).unwrap_or(0.0), number(3)?),
            "FitH" | "FitBH" => (0.0, number(2)?),
            _ => return None,
        };
        let page = self.pdf.pages().get(page)?;
        let shown = page.initial_transform(true).to_kurbo() * kurbo::Point::from(at);
        // a little room above it
        Some((shown.y as f32 - 12.0).clamp(0.0, page.render_dimensions().1))
    }

    /// What a chapter or a link does when it is clicked.
    fn target(&self, item: &Dict<'a>) -> Option<Link> {
        if let Some(to) = item.get::<Object<'_>>("Dest") {
            return self.find(to).map(|(p, y)| Link::Page(p, y));
        }
        let action = item.get::<Dict<'_>>("A")?;
        match action.get::<Name<'_>>("S")?.as_str() {
            "GoTo" => self.find(action.get::<Object<'_>>("D")?).map(|(p, y)| Link::Page(p, y)),
            "URI" => {
                let to = title_of(action.get::<PdfString<'_>>("URI")?.as_bytes());
                let to = if to.starts_with("www.") { format!("https://{to}") } else { to };
                // nothing that could start a program or read a file
                let safe = ["http://", "https://", "mailto:"].iter().any(|s| to.to_lowercase().starts_with(s));
                safe.then_some(Link::Web(to))
            }
            _ => None,
        }
    }
}

fn links<'a>(pdf: &'a Pdf, page: usize, places: &Places<'a>) -> Vec<(Rect, Link)> {
    let Some(page) = pdf.pages().get(page) else { return Vec::new() };
    let place = page.initial_transform(true).to_kurbo();
    let all = page.raw().get::<Array<'_>>("Annots").into_iter().flat_map(|a| a.iter::<Dict<'_>>()).take(5000);
    all.filter(|a| a.get::<Name<'_>>("Subtype").is_some_and(|s| s.as_str() == "Link"))
        .filter_map(|a| {
            let r = a.get::<hayro::hayro_syntax::object::Rect>("Rect")?;
            let r = place.transform_rect_bbox(kurbo::Rect::new(r.x0, r.y0, r.x1, r.y1));
            let rect = Rect::from_min_max(pos2(r.x0 as f32, r.y0 as f32), pos2(r.x1 as f32, r.y1 as f32));
            Some((rect, places.target(&a)?))
        })
        .collect()
}

fn contents(pdf: &Pdf) -> Vec<Chapter> {
    const MOST: usize = 5000;
    let root = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id());
    let Some(top) = root.and_then(|r| r.get::<Dict<'_>>("Outlines")) else { return Vec::new() };
    let places = Places::new(pdf);
    let mut out = Vec::new();
    let mut steps = 0;
    let mut waiting: Vec<(usize, Dict<'_>)> = top.get::<Dict<'_>>("First").map(|d| (0, d)).into_iter().collect();
    while let Some((depth, item)) = waiting.pop() {
        steps += 1;
        if steps > MOST {
            break;
        }
        let title = item.get::<PdfString<'_>>("Title").map(|t| title_of(t.as_bytes())).unwrap_or_default();
        if let Some(Link::Page(page, _)) = places.target(&item).filter(|_| !title.is_empty()) {
            out.push(Chapter { depth, title, page });
        }
        waiting.extend(item.get::<Dict<'_>>("Next").map(|d| (depth, d)));
        if depth < 12 {
            waiting.extend(item.get::<Dict<'_>>("First").map(|d| (depth + 1, d)));
        }
    }
    out
}

/// The words of one page, for --check.
pub fn plain(letters: &[Letter]) -> String {
    letters.iter().map(|l| l.c).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(words: &str, y: f32) -> Scribe {
        let mut s = Scribe::default();
        for (i, c) in words.chars().enumerate().filter(|(_, c)| *c != ' ') {
            s.add(Letter { c, rect: Rect::from_min_max(pos2(i as f32 * 10.0, y), pos2(i as f32 * 10.0 + 10.0, y + 20.0)) });
        }
        s
    }

    #[test]
    fn spaces_and_lines_are_put_back() {
        let mut s = line("One two", 0.0);
        for l in line("three", 30.0).letters {
            s.add(l);
        }
        assert_eq!(plain(&s.letters), "One two\nthree");
        assert_eq!(find(&s.letters, "TWO THREE"), [(4, 13)]);
        assert_eq!(find(&s.letters, "t"), [(4, 5), (8, 9)]);
        assert_eq!(lines(&s.letters[4..13]).len(), 2);
    }

    #[test]
    fn a_point_finds_the_letter_beside_it() {
        let s = line("abc", 0.0);
        assert_eq!(nearest(&s.letters, 1.0, 5.0), Some(0));
        assert_eq!(nearest(&s.letters, 900.0, 5.0), Some(3));
        assert_eq!(nearest(&[], 0.0, 0.0), None);
    }

    #[test]
    fn a_locked_pdf_opens_with_its_password() {
        let dir = tempfile::tempdir().unwrap();
        let made = std::process::Command::new("python3").arg("tests/samples.py").arg(dir.path()).status().unwrap();
        assert!(made.success());
        let path = dir.path().join("locked.pdf");
        assert!(matches!(pdf(&path, "").unwrap().doc, Doc::Locked { wrong: false }));
        assert!(matches!(pdf(&path, "nope").unwrap().doc, Doc::Locked { wrong: true }));
        let Doc::Pages(p) = pdf(&path, "toren").unwrap().doc else { panic!("still locked") };
        let words = p.words.unwrap();
        words.request(2, &Context::default());
        let letters = words.ready.recv().unwrap().what.unwrap().letters;
        assert_eq!(plain(&letters), "Page 3\nSome words to find.");
        assert_eq!(p.contents[1].title, "The end");
        // the place of the words, from the top of the page
        assert!((letters[0].rect.left() - 80.0).abs() < 1.0 && (100.0..145.0).contains(&letters[0].rect.top()));
    }

    #[test]
    fn titles_are_read_in_each_encoding() {
        assert_eq!(title_of(b"\xfe\xff\0A\0 \x20\xac"), "A €");
        assert_eq!(title_of(b"caf\xe9"), "café");
    }
}
