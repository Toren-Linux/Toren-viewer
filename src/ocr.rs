//! Reads the words in a picture with Tesseract, where that is installed.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use eframe::egui::{Rect, pos2};
use image::DynamicImage;

use crate::files;
use crate::pages::Letter;

/// Void calls it tesseract-ocr, as its "tesseract" is a game.
fn program() -> Option<&'static str> {
    if files::installed("tesseract-ocr") {
        return Some("tesseract-ocr");
    }
    let words = ["/usr/share/tessdata", "/usr/share/tesseract-ocr"].iter().any(|d| Path::new(d).is_dir());
    (words && files::installed("tesseract")).then_some("tesseract")
}

pub fn installed() -> bool {
    program().is_some()
}

/// Every installed language at once, English last: it is the one that guesses.
fn languages(program: &str) -> String {
    let all = files::run(program, ["--list-langs"]).unwrap_or_default();
    let mut all: Vec<&str> = all.lines().skip(1).map(str::trim).filter(|l| !matches!(*l, "" | "osd" | "equ")).collect();
    all.sort_by_key(|l| *l == "eng");
    all.truncate(4);
    if all.is_empty() { "eng".into() } else { all.join("+") }
}

/// The words with their places, in the picture's own dots.
pub fn read(image: &DynamicImage) -> Result<Vec<Letter>> {
    let program = program().context("Install tesseract-ocr to read the words in pictures")?;
    let (w, h) = (image.width().max(1), image.height().max(1));
    let most = w.max(h) as f32;
    // letters of a screen are too small for it, and a large photo only takes longer
    let scale = if most < 2200.0 { 2.0 } else { (4400.0 / most).min(1.0) };
    let grey = image.to_luma8();
    let grey = if scale == 1.0 {
        grey
    } else {
        let side = |n: u32| ((n as f32 * scale).round() as u32).max(1);
        image::imageops::resize(&grey, side(w), side(h), image::imageops::FilterType::Triangle)
    };
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("page.pgm");
    grey.save(&file)?;
    let out = Command::new("timeout")
        .args(["90", "nice", program])
        .arg(&file)
        .args(["-", "-l", &languages(program), "--dpi", "200", "tsv"])
        // one processor: a long scan must not heat the computer
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !out.status.success() {
        bail!("The words could not be read");
    }
    Ok(letters(&String::from_utf8_lossy(&out.stdout), scale))
}

fn letters(table: &str, scale: f32) -> Vec<Letter> {
    let mut all: Vec<Letter> = Vec::new();
    let mut line = None;
    for row in table.lines() {
        let c: Vec<&str> = row.splitn(12, '\t').collect();
        let [level, page, block, part, row, _, x, y, w, h, sure, words] = c[..] else { continue };
        let n = |s: &str| s.parse::<f32>().ok();
        let (Some(x), Some(y), Some(w), Some(h), Some(sure)) = (n(x), n(y), n(w), n(h), n(sure)) else { continue };
        let words = words.trim();
        // specks and edges come back as words it is not sure of
        if level != "5" || words.is_empty() || sure < 30.0 {
            continue;
        }
        let here = [page, block, part, row].map(str::to_string);
        if let Some(last) = all.last() {
            let c = if line.as_ref() == Some(&here) { ' ' } else { '\n' };
            let rect = Rect::from_min_max(last.rect.right_top(), last.rect.right_bottom());
            all.push(Letter { c, rect });
        }
        line = Some(here);
        let count = words.chars().count() as f32;
        for (i, c) in words.chars().enumerate() {
            let at = |i: f32| (x + w * i / count) / scale;
            all.push(Letter { c, rect: Rect::from_min_max(pos2(at(i as f32), y / scale), pos2(at(i as f32 + 1.0), (y + h) / scale)) });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_becomes_lines_of_letters() {
        let row = |line: u8, word: u8, x: u16, sure: &str, text: &str| format!("5\t1\t1\t1\t{line}\t{word}\t{x}\t10\t40\t20\t{sure}\t{text}\n");
        let table = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n".to_string()
            + "4\t1\t1\t1\t1\t0\t0\t0\t9\t9\t-1\t\n"
            + &row(1, 1, 0, "96.1", "One")
            + &row(1, 2, 60, "90", "two")
            + &row(1, 3, 99, "4", "~~")
            + &row(2, 1, 0, "80", "three");
        let all = letters(&table, 2.0);
        assert_eq!(all.iter().map(|l| l.c).collect::<String>(), "One two\nthree");
        assert_eq!(all[4].rect.min, pos2(30.0, 5.0));
        assert_eq!(all[6].rect.right(), 50.0);
    }
}
