//! What can be done with a file: rename, trash, print, a changed copy, the wallpaper.
//! The file itself is only ever moved, never written to.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{Cursor, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageEncoder};

use crate::{doc, picture};

pub fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Runs a program to its end; what it complained about is the error.
pub fn run<S: AsRef<OsStr>>(program: &str, args: impl IntoIterator<Item = S>) -> Result<String> {
    let out = Command::new(program).args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).output();
    let out = out.map_err(|e| match e.kind() {
        ErrorKind::NotFound => anyhow::anyhow!("{program} is not installed"),
        _ => e.into(),
    })?;
    if !out.status.success() {
        let words = String::from_utf8_lossy(&out.stderr);
        bail!("{}", words.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("it did not work").trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn trash(path: &Path) -> Result<()> {
    run("gio", [OsStr::new("trash"), OsStr::new("--"), path.as_os_str()]).map(|_| ())
}

pub fn rename(path: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        bail!("A name cannot be empty or hold a /");
    }
    let to = path.with_file_name(name);
    if to == path {
        return Ok(to);
    }
    if to.symlink_metadata().is_ok() {
        bail!("There is already a file with that name");
    }
    fs::rename(path, &to)?;
    Ok(to)
}

/// `name`, or `name 2`, `name 3` where that is taken.
pub fn free(folder: &Path, stem: &str, ext: &str) -> PathBuf {
    let dot = if ext.is_empty() { "" } else { "." };
    let name = |n: usize| if n == 1 { format!("{stem}{dot}{ext}") } else { format!("{stem} {n}{dot}{ext}") };
    (1..).map(|n| folder.join(name(n))).find(|p| p.symlink_metadata().is_err()).expect("some name is free")
}

/// Turned, then cut: the part is in fractions of the turned picture.
pub fn cut(mut image: DynamicImage, turns: u8, part: Option<[f32; 4]>) -> DynamicImage {
    image = match turns % 4 {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image,
    };
    let Some([left, top, right, bottom]) = part else { return image };
    let (w, h) = (image.width() as f32, image.height() as f32);
    let (x, y) = ((left * w).round().clamp(0.0, w - 1.0), (top * h).round().clamp(0.0, h - 1.0));
    let (wide, high) = (((right * w).round() - x).max(1.0), ((bottom * h).round() - y).max(1.0));
    image.crop_imm(x as u32, y as u32, wide as u32, high as u32)
}

fn png(image: &DynamicImage, profile: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(Cursor::new(&mut out));
    if let Some(p) = profile {
        let _ = encoder.set_icc_profile(p);
    }
    image.write_with_encoder(encoder)?;
    Ok(out)
}

/// Saves the turned or cut picture beside the first one, in its full size.
pub fn save_copy(path: &Path, turns: u8, part: Option<[f32; 4]>) -> Result<PathBuf> {
    let ext = doc::extension(path);
    let (image, profile) = picture::still(&doc::read(path)?, &ext)?;
    let image = cut(image, turns, part);
    let jpeg = matches!(ext.as_str(), "jpg" | "jpeg" | "jpe" | "jfif");
    let bytes = if jpeg {
        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 93);
        if let Some(p) = profile {
            let _ = encoder.set_icc_profile(p);
        }
        DynamicImage::from(image.to_rgb8()).write_with_encoder(encoder)?;
        out
    } else {
        png(&image, profile)?
    };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let to = free(path.parent().unwrap_or(Path::new(".")), &format!("{stem} (edited)"), if jpeg { &ext } else { "png" });
    OpenOptions::new().write(true).create_new(true).open(&to)?.write_all(&bytes)?;
    Ok(to)
}

/// A file the wallpaper and the printer can read: the same one, or a PNG of it.
fn readable(path: &Path, good: &[&str], folder: &Path) -> Result<PathBuf> {
    let ext = doc::extension(path);
    if good.contains(&ext.as_str()) {
        return Ok(path.into());
    }
    let image = picture::drawn(path, &ext)?;
    fs::create_dir_all(folder)?;
    let to = free(folder, &path.file_stem().unwrap_or_default().to_string_lossy(), "png");
    fs::write(&to, png(&image, None)?)?;
    Ok(to)
}

pub fn wallpaper(path: &Path) -> Result<()> {
    let pictures = dirs::picture_dir().or_else(|| Some(dirs::home_dir()?.join("Pictures"))).context("there is no home folder")?;
    let file = readable(path, &["png", "jpg", "jpeg", "webp", "gif"], &pictures.join("Wallpapers"))?;
    run("toren-wallpaper", [OsStr::new("wallpaper"), OsStr::new("set"), file.as_os_str()]).map(|_| ())
}

/// The printers, the usual one first.
pub fn printers() -> Vec<String> {
    let mut all: Vec<String> = run("lpstat", ["-e"]).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect();
    all.retain(|p| !p.is_empty());
    let usual = run("lpstat", ["-d"]).unwrap_or_default();
    if let Some(usual) = usual.rsplit(": ").next().map(str::trim) {
        all.sort_by_key(|p| p != usual);
    }
    all
}

/// "1-3, 7" as the printer takes it; None where it is not understood.
pub fn page_range(words: &str) -> Option<String> {
    let words: String = words.chars().filter(|c| !c.is_whitespace()).collect();
    let good = |part: &str| {
        let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0);
        match part.split_once('-') {
            Some((a, b)) => number(a).zip(number(b)).is_some_and(|(a, b)| a <= b),
            None => number(part).is_some(),
        }
    };
    (words.is_empty() || words.split(',').all(good)).then_some(words)
}

pub fn print(path: &Path, printer: &str, copies: u32, pages: &str) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let file = readable(path, &["pdf", "png", "jpg", "jpeg"], folder.path())?;
    let mut args: Vec<String> = ["-d", printer, "-n", &copies.to_string(), "-o", "fit-to-page"].map(String::from).into();
    if !pages.is_empty() {
        args.extend(["-P".into(), pages.into()]);
    }
    let args = args.iter().map(OsStr::new).chain([OsStr::new("--"), file.as_os_str()]);
    // lp keeps a copy of its own before it returns
    run("lp", args).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert!(rename(&a, "b.txt").is_err());
        assert!(rename(&a, "../c.txt").is_err());
        assert!(rename(&a, " ").is_err());
        assert_eq!(rename(&a, "c d.txt").unwrap(), dir.path().join("c d.txt"));
        assert_eq!(fs::read(&b).unwrap(), b"b");
        assert_eq!(free(dir.path(), "b", "txt"), dir.path().join("b 2.txt"));
    }

    #[test]
    fn a_copy_is_turned_and_cut_and_the_first_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.png");
        let mut image = image::RgbImage::new(40, 20);
        image.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        image.save(&path).unwrap();
        let before = fs::read(&path).unwrap();
        let turned = image::open(save_copy(&path, 1, None).unwrap()).unwrap().to_rgb8();
        assert_eq!((turned.dimensions(), turned.get_pixel(19, 0).0), ((20, 40), [255, 0, 0]));
        let second = save_copy(&path, 0, Some([0.0, 0.0, 0.5, 0.5])).unwrap();
        assert_eq!(second, dir.path().join("p (edited) 2.png"));
        assert_eq!(image::image_dimensions(second).unwrap(), (20, 10));
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn page_ranges_are_checked() {
        assert_eq!(page_range(" 1-3, 7 ").as_deref(), Some("1-3,7"));
        assert_eq!(page_range("").as_deref(), Some(""));
        for bad in ["0", "3-1", "a", "1,,2", "-"] {
            assert_eq!(page_range(bad), None, "{bad}");
        }
    }
}
