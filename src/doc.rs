//! What a file turned into, and which reader handles it.

use std::fs::{self, File};
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use anyhow::{Result, bail};
use eframe::egui::ColorImage;

use crate::{archive, html, markdown, media, mesh, office, pages, picture, table, text};

/// The most of one file that is read into memory.
pub const MAX_READ: u64 = 256 << 20;
/// The most a single compressed member may unpack to.
pub const MAX_MEMBER: u64 = 128 << 20;

pub enum Doc {
    Picture(picture::Picture),
    Pages(pages::Pages),
    Text(text::Text),
    Rich { blocks: Vec<Block>, source: Option<text::Text> },
    Tables(Vec<table::Sheet>),
    Listing(Vec<archive::Entry>),
    Media(media::Media),
    Mesh(mesh::Mesh),
    Bytes(Vec<u8>),
    /// A PDF that asks for a password.
    Locked { wrong: bool },
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

pub type Spans = Vec<(String, Style)>;

/// A paragraph-level piece of a document that is read, not laid out as printed.
pub enum Block {
    Heading(u8, Spans),
    Para(Spans),
    Item { depth: usize, mark: String, spans: Spans },
    Quote(Spans),
    Code(text::Text),
    Table(Vec<Vec<String>>),
    Image(ColorImage),
    Rule,
}

pub struct Loaded {
    pub doc: Doc,
    pub facts: Vec<(String, String)>,
    /// Said above the content, when it is not the whole story.
    pub note: Option<String>,
}

impl Loaded {
    pub fn new(doc: Doc) -> Self {
        Self { doc, facts: Vec::new(), note: None }
    }
    pub fn fact(mut self, name: &str, value: impl ToString) -> Self {
        self.facts.push((name.into(), value.to_string()));
        self
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
    pub fn summary(&self) -> String {
        let facts = self.facts.iter().map(|(k, v)| format!("{k}: {v}"));
        facts.chain(self.note.iter().map(|n| format!("note: {n}"))).collect::<Vec<_>>().join("; ")
    }
}

impl Doc {
    pub fn kind(&self) -> &'static str {
        match self {
            Doc::Picture(_) => "picture",
            Doc::Pages(_) => "pages",
            Doc::Text(_) => "text",
            Doc::Rich { .. } => "document",
            Doc::Tables(_) => "tables",
            Doc::Listing(_) => "listing",
            Doc::Media(_) => "media",
            Doc::Mesh(_) => "3d",
            Doc::Bytes(_) => "bytes",
            Doc::Locked { .. } => "locked",
        }
    }
}

pub fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_READ + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_READ {
        bail!("it is larger than {}", human(MAX_READ));
    }
    Ok(bytes)
}

fn head(path: &Path, n: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(n).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn human(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 {
            return if unit == "B" { format!("{n} B") } else { format!("{v:.1} {unit}") };
        }
        v /= 1024.0;
    }
    format!("{v:.1} TB")
}

/// Reads any file. Never fails: what no reader takes is shown as bytes, and a
/// reader that breaks on a damaged file does not take the window with it.
pub fn load(path: &Path) -> Loaded {
    attempt(path, || open(path))
}

/// Reads a PDF with its password.
pub fn unlock(path: &Path, password: &str) -> Loaded {
    attempt(path, || pages::pdf(path, password))
}

fn attempt(path: &Path, read: impl FnOnce() -> Result<Loaded>) -> Loaded {
    let taken = catch_unwind(AssertUnwindSafe(read));
    match taken {
        Ok(Ok(loaded)) => loaded,
        other => {
            let why = match other {
                Ok(Err(e)) => format!("{e:#}"),
                _ => "the file is damaged".into(),
            };
            match head(path, 1 << 20) {
                Ok(bytes) if text::looks_like_text(&bytes) => {
                    Loaded::new(Doc::Text(text::plain(&bytes))).note(format!("Shown as plain text: {why}"))
                }
                Ok(bytes) => Loaded::new(Doc::Bytes(bytes)).note(format!("Shown as raw bytes: {why}")),
                Err(e) => Loaded::new(Doc::Bytes(Vec::new())).note(format!("Could not open it: {e}")),
            }
        }
    }
}

/// The format from the first bytes, for a missing or wrong extension.
fn sniff(b: &[u8]) -> Option<&'static str> {
    let at = |i: usize, m: &[u8]| b.get(i..i + m.len()) == Some(m);
    Some(match () {
        _ if at(0, b"\x89PNG") => "png",
        _ if at(0, b"\xff\xd8\xff") => "jpg",
        _ if at(0, b"GIF8") => "gif",
        _ if at(0, b"RIFF") && at(8, b"WEBP") => "webp",
        _ if at(0, b"RIFF") && at(8, b"WAVE") => "wav",
        _ if at(0, b"%PDF") => "pdf",
        _ if at(0, b"SQLite format 3\0") => "sqlite",
        _ if at(0, b"7z\xbc\xaf\x27\x1c") => "7z",
        _ if at(0, b"Rar!") => "rar",
        _ if at(0, b"PK\x03\x04") => "zip",
        _ if at(0, b"\x1f\x8b") => "gz",
        _ if at(0, b"\xfd7zXZ") => "xz",
        _ if at(0, b"\x28\xb5\x2f\xfd") => "zst",
        _ if at(0, b"BZh") => "bz2",
        _ if at(257, b"ustar") => "tar",
        _ if at(0, b"8BPS") => "psd",
        _ if at(0, b"OggS") => "ogg",
        _ if at(0, b"fLaC") => "flac",
        _ if at(0, b"ID3") => "mp3",
        _ if at(0, b"\x1aE\xdf\xa3") => "mkv",
        _ if at(4, b"ftypheic") || at(4, b"ftypmif1") => "heic",
        _ if at(4, b"ftypavif") => "avif",
        _ if at(4, b"ftyp") => "mp4",
        _ if at(0, b"\0\x01\0\0") || at(0, b"OTTO") || at(0, b"true") => "ttf",
        _ if at(0, b"{\\rtf") => "rtf",
        _ => return None,
    })
}

fn open(path: &Path) -> Result<Loaded> {
    let meta = fs::metadata(path)?;
    if meta.is_dir() {
        return archive::folder(path);
    }
    if !meta.is_file() {
        bail!("it is not a regular file");
    }
    let start = head(path, 8192)?;
    if start.is_empty() {
        return Ok(Loaded::new(Doc::Text(text::plain(b""))).note("This file is empty"));
    }
    let ext = extension(path);
    let magic = sniff(&start);
    match by_type(path, &ext) {
        // a wrong extension: believe the content
        Err(e) if magic.is_some_and(|m| m != ext) => by_type(path, magic.unwrap_or_default()).map_err(|_| e),
        Ok(None) => match magic {
            Some(m) => by_type(path, m).and_then(|l| l.map_or_else(|| other(path, &start), Ok).map(Some)),
            None => other(path, &start).map(Some),
        },
        done => done,
    }
    .and_then(|l| l.map_or_else(|| other(path, &start), Ok))
}

fn other(path: &Path, start: &[u8]) -> Result<Loaded> {
    if text::looks_like_text(start) {
        return text::file(path);
    }
    Ok(Loaded::new(Doc::Bytes(head(path, 1 << 20)?)).note("No reader for this format, so these are its raw bytes"))
}

fn by_type(path: &Path, ext: &str) -> Result<Option<Loaded>> {
    Ok(Some(match ext {
        "md" | "markdown" | "mdown" | "mkd" => {
            let bytes = read(path)?;
            let blocks = markdown::blocks(&text::decode(&bytes), path.parent());
            Loaded::new(Doc::Rich { blocks, source: Some(text::highlighted(&bytes, "md")) })
        }
        "ipynb" => {
            let bytes = read(path)?;
            Loaded::new(Doc::Rich { blocks: markdown::notebook(&bytes)?, source: Some(text::highlighted(&bytes, "json")) })
        }
        "html" | "htm" | "xhtml" => {
            let bytes = read(path)?;
            let blocks = html::blocks(&text::decode(&bytes), &mut |_| None);
            Loaded::new(Doc::Rich { blocks, source: Some(text::highlighted(&bytes, "html")) })
                .note("Text of the page only: scripts, styles and web pictures are left out")
        }
        "docx" | "docm" | "dotx" => office::word(path)?,
        "pptx" | "pptm" | "ppsx" => office::slides(path)?,
        "odt" | "ott" | "odp" | "fodt" => office::open_document(path)?,
        "rtf" => office::rtf(path)?,
        "epub" => office::epub(path)?,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => table::workbook(path)?,
        "csv" | "tsv" | "psv" => table::delimited(path)?,
        "sqlite" | "sqlite3" | "db" | "db3" | "sl3" | "s3db" => match table::sqlite(path) {
            Ok(l) => l,
            Err(e) if ext == "db" => return other(path, &head(path, 8192)?).map(Some).map_err(|_| e),
            Err(e) => return Err(e),
        },
        "pdf" => pages::pdf(path, "")?,
        "cbz" => pages::comic(path)?,
        "zip" | "jar" | "apk" | "aab" | "war" | "whl" | "xpi" | "vsix" | "kmz" | "nupkg" | "ipa" => archive::zip(path)?,
        "7z" => archive::seven(path)?,
        "tar" | "gz" | "tgz" | "xz" | "txz" | "zst" | "tzst" | "bz2" | "tbz" | "tbz2" | "xbps" | "crate" => {
            archive::tarball(path)?
        }
        "rar" | "cab" | "iso" | "deb" | "rpm" | "cpio" | "lha" | "lzh" | "ar" | "xar" | "pkg" | "cbr" | "cb7" => {
            archive::with_bsdtar(path)?
        }
        "ttf" | "otf" | "ttc" | "otc" | "woff" => picture::font(path)?,
        "stl" | "obj" | "ply" | "off" => mesh::load(path, ext)?,
        _ if media::handles(ext) => media::load(path)?,
        _ if picture::handles(ext) => picture::load(path, ext)?,
        _ => return Ok(None),
    }))
}
