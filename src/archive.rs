//! What is inside an archive or a folder. Nothing is unpacked to disk.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use tempfile::TempDir;

use crate::doc::{Doc, Loaded, human};
use crate::{files, office, text};

const MAX_ENTRIES: usize = 100_000;

pub struct Entry {
    pub name: String,
    /// The name as the archive has it, where that is another.
    pub raw: Option<String>,
    pub folder: bool,
    pub size: Option<u64>,
}

/// The most one member may unpack to, for looking at it.
const MAX_LOOK: u64 = 1 << 30;

fn bsdtar() -> Command {
    let mut c = Command::new("bsdtar");
    // it would ask for a password on the terminal the viewer was started from
    c.args(["--passphrase", "-"]).env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    c
}

fn trouble(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let said = said.to_lowercase();
    if said.contains("passphrase") || said.contains("encrypted") || said.contains("password") {
        "This archive is protected with a password".into()
    } else if said.contains("no space left") {
        "There is not enough room on the disk".into()
    } else {
        "Some of it could not be unpacked".into()
    }
}

/// Unpacks one file to a folder of its own, which goes away with the returned guard.
pub fn member(path: &Path, entry: &str) -> Result<(TempDir, PathBuf)> {
    let dir = tempfile::Builder::new().prefix("toren-viewer-").tempdir()?;
    let name = entry.rsplit('/').next().filter(|n| !matches!(*n, "" | "." | "..")).context("it has no name")?;
    let to = dir.path().join(name);
    // bsdtar takes a name for a pattern
    let plain: String = entry.chars().flat_map(|c| ['\\'].into_iter().filter(move |_| "*?[]\\".contains(c)).chain([c])).collect();
    let mut child = bsdtar()
        .args(["-x", "-O", "-q", "-f"])
        .arg(path)
        .args(["--", &plain])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("bsdtar is not installed")?;
    let out = child.stdout.take().context("no output")?;
    let size = std::io::copy(&mut out.take(MAX_LOOK + 1), &mut File::create(&to)?);
    let big = matches!(size, Ok(n) if n > MAX_LOOK);
    if big || size.is_err() {
        let _ = child.kill();
    }
    let done = child.wait_with_output()?;
    if big {
        bail!("It is larger than {}: extract the archive to open it", human(MAX_LOOK));
    }
    size?;
    if !done.status.success() {
        bail!("{}", trouble(&done.stderr));
    }
    Ok((dir, to))
}

/// Unpacks everything into a new folder beside the archive, or in Downloads where
/// that cannot be written. Names that lead out of the folder are refused by bsdtar.
pub fn extract(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let stem = match name.rsplit_once('.').map(|(s, _)| s).filter(|s| !s.is_empty()) {
        Some(s) => s.strip_suffix(".tar").filter(|s| !s.is_empty()).unwrap_or(s),
        None => &name,
    };
    let places = path.parent().map(Path::to_path_buf).into_iter().chain(dirs::download_dir()).chain(dirs::home_dir());
    let made = places.map(|p| files::free(&p, stem, "")).find(|to| fs::create_dir(to).is_ok());
    let to = made.context("There is no folder it can be unpacked to")?;
    let done = bsdtar().args(["-x", "-f"]).arg(path).arg("-C").arg(&to).stdout(Stdio::null()).stderr(Stdio::piped()).output();
    let done = match done {
        Ok(d) => d,
        Err(_) => {
            let _ = fs::remove_dir(&to);
            bail!("bsdtar is not installed");
        }
    };
    if !done.status.success() {
        // only an empty folder is removed
        let _ = fs::remove_dir(&to);
        bail!("{}", trouble(&done.stderr));
    }
    Ok(to)
}

/// Many archives name only their files: the folders those are in are added, so
/// that they show and can be closed.
fn add_folders(entries: &mut Vec<Entry>) {
    let mut known: HashSet<String> = entries.iter().map(|e| e.name.clone()).collect();
    for i in 0..entries.len() {
        let mut name = entries[i].name.clone();
        while let Some(at) = name.rfind('/').filter(|at| *at > 0) {
            name.truncate(at);
            if !known.insert(name.clone()) {
                break;
            }
            entries.push(Entry { name: name.clone(), raw: None, folder: true, size: None });
        }
    }
}

fn listing(mut entries: Vec<Entry>) -> Loaded {
    for e in &mut entries {
        e.folder |= e.name.ends_with('/');
        let name = e.name.trim_start_matches("./").trim_end_matches('/').to_string();
        e.raw = (name != e.name).then(|| std::mem::replace(&mut e.name, name));
    }
    entries.retain(|e| !e.name.is_empty());
    add_folders(&mut entries);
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
        entries.push(Entry { name: e.file_name().to_string_lossy().into_owned(), raw: None, folder, size });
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
        entries.push(Entry { name: String::from_utf8_lossy(f.name_raw()).into_owned(), raw: None, folder: f.is_dir(), size: Some(f.size()) });
    }
    Ok(listing(entries))
}

pub fn seven(path: &Path) -> Result<Loaded> {
    let archive = sevenz_rust2::Archive::open(path)?;
    let entry = |f: &sevenz_rust2::ArchiveEntry| Entry { name: f.name.clone(), raw: None, folder: f.is_directory, size: Some(f.size) };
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
        entries.push(Entry { name, raw: None, folder: e.header().entry_type().is_dir(), size: Some(e.size()) });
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
        entries.push(Entry { name, raw: None, folder: line.starts_with('d'), size: columns[4].parse().ok() });
    }
    if entries.is_empty() {
        bail!("bsdtar is not installed, or could not read this archive");
    }
    Ok(listing(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(names: &[&str]) -> Vec<(String, bool)> {
        let entries = names.iter().map(|n| Entry { name: n.to_string(), raw: None, folder: false, size: Some(1) }).collect();
        let Doc::Listing(l) = listing(entries).doc else { panic!("not a listing") };
        l.into_iter().map(|e| (e.name, e.folder)).collect()
    }

    #[test]
    fn folders_an_archive_does_not_name_are_shown() {
        let want = [("a", true), ("a/b.txt", false), ("a/c", true), ("a/c/d.txt", false), ("e.txt", false)];
        assert_eq!(shown(&["a/b.txt", "a/c/d.txt", "e.txt"]), want.map(|(n, f)| (n.to_string(), f)));
    }

    #[test]
    fn folders_an_archive_names_are_shown_once() {
        let want = [("a", true), ("a/c", true), ("a/c/d.txt", false)];
        assert_eq!(shown(&["a/", "a/c/", "a/c/d.txt"]), want.map(|(n, f)| (n.to_string(), f)));
        assert_eq!(shown(&["/etc/x"]).len(), 2);
    }

    /// A zip of these files, each holding its own name.
    fn packed(names: &[&str]) -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.v1.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for n in names {
            zip.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, n.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        (dir, path)
    }

    #[test]
    fn one_file_is_unpacked_by_its_exact_name() {
        if !files::installed("bsdtar") {
            return;
        }
        let names = ["d/a1.txt", "d/a[1].txt", "d/*.txt", "./e/é b.txt", "--help"];
        let (_dir, path) = packed(&names);
        let Doc::Listing(l) = zip(&path).unwrap().doc else { panic!("not a listing") };
        let files: Vec<&Entry> = l.iter().filter(|e| !e.folder).collect();
        assert_eq!(files.len(), names.len());
        for e in files {
            let raw = e.raw.as_deref().unwrap_or(&e.name);
            let (guard, file) = member(&path, raw).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), raw);
            drop(guard);
            assert!(!file.exists());
        }
    }

    #[test]
    fn unpacking_stays_in_its_folder() {
        if !files::installed("bsdtar") {
            return;
        }
        let (dir, path) = packed(&["a/b.txt", "c.txt"]);
        assert_eq!(extract(&path).unwrap(), dir.path().join("pack.v1"));
        assert_eq!(extract(&path).unwrap(), dir.path().join("pack.v1 2"));
        assert!(dir.path().join("pack.v1/a/b.txt").is_file());
        let (dir, path) = packed(&["../out.txt"]);
        assert!(extract(&path).is_err());
        assert!(!dir.path().join("out.txt").exists());
    }
}
