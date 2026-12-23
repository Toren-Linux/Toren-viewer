//! What is inside an archive or a folder. Nothing is unpacked to disk.

use std::fs::{self, File};
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::doc::{Doc, Loaded, human};
use crate::{office, text};

const MAX_ENTRIES: usize = 100_000;

pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
}

fn listing(mut entries: Vec<Entry>) -> Loaded {
    for e in &mut entries {
        e.folder |= e.name.ends_with('/');
        e.name = e.name.trim_start_matches("./").trim_end_matches('/').to_string();
    }
    entries.retain(|e| !e.name.is_empty());
    let cut = entries.len() >= MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    entries.sort_by_cached_key(|e| {
        // a folder comes right before what it holds
        e.name.split('/').map(office::natural).collect::<Vec<_>>()
    });
    let files = entries.iter().filter(|e| !e.folder).count();
    let total: u64 = entries.iter().filter_map(|e| e.size).sum();
    let mut loaded = Loaded::new(Doc::Listing(entries)).fact("Files", files);
    if total > 0 {
        loaded = loaded.fact("Unpacked", human(total));
    }
    if cut { loaded.note(format!("Only the first {MAX_ENTRIES} entries are shown")) } else { loaded }
}

pub fn folder(path: &Path) -> Result<Loaded> {
    let mut entries = Vec::new();
    for e in fs::read_dir(path)?.flatten().take(MAX_ENTRIES) {
        let meta = fs::metadata(e.path()).ok();
        let folder = meta.as_ref().is_some_and(|m| m.is_dir());
        let size = meta.filter(|m| m.is_file()).map(|m| m.len());
        entries.push(Entry { name: e.file_name().to_string_lossy().into_owned(), folder, size });
    }
    let mut loaded = listing(entries);
    if let Doc::Listing(l) = &mut loaded.doc {
        l.sort_by_key(|e| !e.folder);
    }
    loaded.facts.retain(|f| f.0 != "Unpacked");
    Ok(loaded)
}

pub fn zip(path: &Path) -> Result<Loaded> {
    let mut zip = office::open_zip(path)?;
    let mut entries = Vec::new();
    for i in 0..zip.len().min(MAX_ENTRIES) {
        let f = zip.by_index_raw(i)?;
        entries.push(Entry { name: String::from_utf8_lossy(f.name_raw()).into_owned(), folder: f.is_dir(), size: Some(f.size()) });
    }
    Ok(listing(entries))
}

pub fn seven(path: &Path) -> Result<Loaded> {
    let archive = sevenz_rust2::Archive::open(path)?;
    let entry = |f: &sevenz_rust2::ArchiveEntry| Entry { name: f.name.clone(), folder: f.is_directory, size: Some(f.size) };
    Ok(listing(archive.files.iter().take(MAX_ENTRIES).map(entry).collect()))
}

pub fn tarball(path: &Path) -> Result<Loaded> {
    let mut file = BufReader::new(File::open(path)?);
    let mut magic = [0; 6];
    let n = file.read(&mut magic)?;
    file.rewind()?;
    let mut inner: Box<dyn Read> = match &magic[..n] {
        [0x1f, 0x8b, ..] => Box::new(flate2::read::MultiGzDecoder::new(file)),
        [0xfd, b'7', b'z', b'X', b'Z', ..] => Box::new(xz2::read::XzDecoder::new_multi_decoder(file)),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Box::new(zstd::Decoder::new(file)?),
        [b'B', b'Z', b'h', ..] => Box::new(bzip2::read::MultiBzDecoder::new(file)),
        _ => Box::new(file),
    };
    // one compressed file, or a whole tar?
    let mut start = Vec::new();
    inner.by_ref().take(1 << 20).read_to_end(&mut start)?;
    if start.get(257..262) != Some(b"ustar") {
        if !text::looks_like_text(&start) {
            let cut = start.len() == 1 << 20;
            let loaded = Loaded::new(Doc::Bytes(start)).note("The unpacked content of this file");
            return Ok(if cut { loaded.fact("Shown", "the first 1 MB") } else { loaded });
        }
        inner.take(8 << 20).read_to_end(&mut start)?;
        let stem = path.with_extension("");
        let ext = crate::doc::extension(&stem);
        return Ok(Loaded::new(Doc::Text(text::highlighted(&start, &ext))).note("The unpacked content of this file"));
    }
    let mut tar = tar::Archive::new(std::io::Cursor::new(start).chain(inner));
    let mut entries = Vec::new();
    for e in tar.entries()?.take(MAX_ENTRIES) {
        // a damaged end still leaves the names before it
        let Ok(e) = e else { break };
        let name = String::from_utf8_lossy(&e.path_bytes()).into_owned();
        entries.push(Entry { name, folder: e.header().entry_type().is_dir(), size: Some(e.size()) });
    }
    if entries.is_empty() {
        bail!("the archive could not be read");
    }
    Ok(listing(entries))
}

/// RAR, ISO, DEB and the rest, through libarchive's own tool.
pub fn with_bsdtar(path: &Path) -> Result<Loaded> {
    let out = Command::new("timeout")
        .args(["20", "bsdtar", "-tvf"])
        .arg(path)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("bsdtar is not installed")?;
    let mut entries = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines().take(MAX_ENTRIES) {
        // mode links owner group size month day time name
        let mut rest = line;
        let mut columns = Vec::new();
        for _ in 0..8 {
            rest = rest.trim_start();
            let end = rest.find(' ').unwrap_or(rest.len());
            columns.push(&rest[..end]);
            rest = &rest[end..];
        }
        let name = rest.trim_start().split(" -> ").next().unwrap_or("").to_string();
        entries.push(Entry { name, folder: line.starts_with('d'), size: columns[4].parse().ok() });
    }
    if entries.is_empty() {
        bail!("bsdtar is not installed, or could not read this archive");
    }
    Ok(listing(entries))
}
