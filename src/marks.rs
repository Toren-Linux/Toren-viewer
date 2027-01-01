//! What is marked on a PDF, and a copy of the file with it. The marks are
//! ordinary PDF notes, which other programs show and can take away again. The
//! first file's bytes stay as they are at the start of the copy.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use eframe::egui::{Pos2, Rect, pos2, vec2};
use lopdf::{Dictionary, Document, IncrementalDocument, Object, Stream, dictionary};

use crate::{doc, files};

/// The height of a written note's letters, in points.
pub const LETTERS: f32 = 14.0;

#[derive(Clone, Debug)]
pub enum What {
    Highlight(Vec<Rect>),
    /// Lines of the pen; a signature is the same.
    Pen(Vec<Vec<Pos2>>, f32),
    /// The top left of the words.
    Note(Pos2, String),
}

/// Places are in points from the top left of the page, as it is shown.
#[derive(Clone, Debug)]
pub struct Mark {
    pub page: usize,
    pub colour: [u8; 3],
    pub what: What,
}

/// From a shown page to the PDF's own measure, as the six numbers of a PDF matrix.
pub type Space = [f64; 6];

fn to_pdf(s: &Space, p: Pos2) -> [f64; 2] {
    let (x, y) = (p.x as f64, p.y as f64);
    [s[0] * x + s[2] * y + s[4], s[1] * x + s[3] * y + s[5]]
}

/// A note is written in one of the letters every PDF program has.
pub fn writable(words: &str) -> bool {
    !encoding_rs::WINDOWS_1252.encode(words).2
}

/// About the width of Helvetica.
pub fn note_size(words: &str) -> eframe::egui::Vec2 {
    let wide = words.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    vec2(wide * LETTERS * 0.62 + 4.0, words.lines().count().max(1) as f32 * LETTERS * 1.25 + 4.0)
}

fn real(n: f64) -> Object {
    Object::Real((n * 1000.0).round() / 1000.0)
}

fn note(mark: &Mark, space: &Space, doc: &mut Document) -> Result<Dictionary> {
    let [r, g, b] = mark.colour.map(|c| c as f64 / 255.0);
    let mut ink = String::new();
    let mut corners: Vec<[f64; 2]> = Vec::new();
    let mut edge = 1.0;
    let mut resources = Dictionary::new();
    let mut own = Dictionary::new();
    match &mark.what {
        What::Highlight(rects) => {
            resources.set("ExtGState", dictionary! { "M" => dictionary! { "Type" => "ExtGState", "BM" => "Multiply" } });
            ink += &format!("/M gs {r:.3} {g:.3} {b:.3} rg\n");
            let mut quads = Vec::new();
            for q in rects {
                let c = [q.left_top(), q.right_top(), q.right_bottom(), q.left_bottom()].map(|p| to_pdf(space, p));
                ink += &format!("{:.3} {:.3} m {:.3} {:.3} l {:.3} {:.3} l {:.3} {:.3} l h f\n", c[0][0], c[0][1], c[1][0], c[1][1], c[2][0], c[2][1], c[3][0], c[3][1]);
                quads.extend([c[0], c[1], c[3], c[2]].into_iter().flatten().map(real));
                corners.extend(c);
            }
            own.set("Subtype", "Highlight");
            own.set("QuadPoints", quads);
        }
        What::Pen(lines, width) => {
            edge = *width as f64;
            ink += &format!("{r:.3} {g:.3} {b:.3} RG {width:.2} w 1 J 1 j\n");
            let mut list = Vec::new();
            for line in lines.iter().filter(|l| !l.is_empty()) {
                let points: Vec<[f64; 2]> = line.iter().map(|p| to_pdf(space, *p)).collect();
                for (i, [x, y]) in points.iter().enumerate() {
                    ink += &format!("{x:.3} {y:.3} {}\n", if i == 0 { "m" } else { "l" });
                }
                if let [[x, y]] = points[..] {
                    // a dot
                    ink += &format!("{x:.3} {y:.3} l\n");
                }
                ink += "S\n";
                list.push(Object::Array(points.iter().flatten().map(|n| real(*n)).collect()));
                corners.extend(points);
            }
            own.set("Subtype", "Ink");
            own.set("InkList", list);
            own.set("BS", dictionary! { "W" => real(edge) });
        }
        What::Note(at, words) => {
            let (_, _, strange) = encoding_rs::WINDOWS_1252.encode(words);
            if strange {
                bail!("A note can hold only Latin letters");
            }
            let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" };
            resources.set("Font", dictionary! { "F" => font });
            ink += &format!("BT {r:.3} {g:.3} {b:.3} rg /F {LETTERS} Tf\n");
            for (i, line) in words.lines().enumerate() {
                let [x, y] = to_pdf(space, *at + vec2(2.0, LETTERS * (1.0 + 1.25 * i as f32)));
                // upright on a page that is shown turned
                ink += &format!("{:.4} {:.4} {:.4} {:.4} {x:.3} {y:.3} Tm <", space[0], space[1], -space[2], -space[3]);
                ink.extend(encoding_rs::WINDOWS_1252.encode(line).0.iter().map(|b| format!("{b:02x}")));
                ink += "> Tj\n";
            }
            ink += "ET\n";
            let whole = Rect::from_min_size(*at, note_size(words));
            corners.extend([whole.min, whole.max].map(|p| to_pdf(space, p)));
            own.set("Subtype", "FreeText");
            own.set("DA", Object::string_literal(format!("{r:.3} {g:.3} {b:.3} rg /Helv {LETTERS} Tf")));
            let wide: Vec<u8> = [0xfe, 0xff].into_iter().chain(words.encode_utf16().flat_map(u16::to_be_bytes)).collect();
            own.set("Contents", Object::string_literal(wide));
        }
    }
    let side = |i: usize, start: f64, pick: fn(f64, f64) -> f64| corners.iter().map(|c| c[i]).fold(start, pick);
    let (low, high) = (f64::INFINITY, f64::NEG_INFINITY);
    let whole = [side(0, low, f64::min) - edge, side(1, low, f64::min) - edge, side(0, high, f64::max) + edge, side(1, high, f64::max) + edge];
    if whole.iter().any(|n| !n.is_finite()) {
        bail!("There is nothing in this mark");
    }
    let whole: Vec<Object> = whole.into_iter().map(real).collect();
    let look = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => whole.clone(), "Resources" => resources },
        ink.into_bytes(),
    );
    let look = doc.add_object(look);
    own.set("Type", "Annot");
    own.set("Rect", whole);
    own.set("C", [r, g, b].map(real).to_vec());
    // printed with the page
    own.set("F", 4);
    own.set("AP", dictionary! { "N" => look });
    Ok(own)
}

fn marked(bytes: Vec<u8>, marks: &[Mark], spaces: &[Space]) -> Result<Vec<u8>> {
    let old = Document::load_mem(&bytes).map_err(|_| anyhow::anyhow!("This PDF is damaged, so it cannot be marked"))?;
    if old.is_encrypted() || old.trailer.has(b"Encrypt") {
        bail!("A protected PDF cannot be marked");
    }
    let pages: Vec<_> = old.get_pages().into_values().collect();
    if pages.len() != spaces.len() {
        bail!("This PDF is damaged, so it cannot be marked");
    }
    let mut out = IncrementalDocument::create_from(bytes, old);
    let mut touched: Vec<usize> = marks.iter().map(|m| m.page).collect();
    touched.sort_unstable();
    touched.dedup();
    for page in touched {
        let (id, space) = (*pages.get(page).context("no such page")?, &spaces[page]);
        let before = {
            let old = out.get_prev_documents();
            let annots = old.get_dictionary(id)?.get(b"Annots").ok();
            annots.and_then(|a| old.dereference(a).ok()).and_then(|(_, a)| a.as_array().ok().cloned()).unwrap_or_default()
        };
        let mut all = before;
        for mark in marks.iter().filter(|m| m.page == page) {
            let mut own = note(mark, space, &mut out.new_document)?;
            own.set("P", id);
            all.push(out.new_document.add_object(own).into());
        }
        out.opt_clone_object_to_new_document(id)?;
        out.new_document.get_dictionary_mut(id)?.set("Annots", all);
    }
    let mut bytes = Vec::new();
    out.save_to(&mut bytes)?;
    Ok(bytes)
}

/// Saves the PDF with the marks beside the first one.
pub fn save(path: &Path, marks: &[Mark], spaces: &[Space]) -> Result<PathBuf> {
    let bytes = marked(doc::read(path)?, marks, spaces)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let to = files::free(path.parent().unwrap_or(Path::new(".")), &format!("{stem} (marked)"), "pdf");
    OpenOptions::new().write(true).create_new(true).open(&to)?.write_all(&bytes)?;
    Ok(to)
}

fn signature_file() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("toren-viewer/signature.json"))
}

/// The lines of the drawn signature, its width being 1.
pub fn signature() -> Option<Vec<Vec<Pos2>>> {
    let all: Vec<Vec<[f32; 2]>> = serde_json::from_str(&std::fs::read_to_string(signature_file()?).ok()?).ok()?;
    let all: Vec<Vec<Pos2>> = all.into_iter().map(|l| l.into_iter().map(|[x, y]| pos2(x, y)).collect()).collect();
    all.iter().flatten().all(|p| p.is_finite()).then_some(all).filter(|a| a.iter().any(|l| !l.is_empty()))
}

/// Cut to what is drawn and kept for the next time, readable by its owner only.
pub fn keep_signature(lines: &[Vec<Pos2>]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let whole = Rect::from_points(&lines.concat());
    let size = whole.width().max(whole.height() * 0.5).max(1.0);
    let small: Vec<Vec<[f32; 2]>> =
        lines.iter().map(|l| l.iter().map(|p| [(p.x - whole.left()) / size, (p.y - whole.top()) / size]).collect()).collect();
    let file = signature_file().context("there is no home folder")?;
    std::fs::create_dir_all(file.parent().context("no folder")?)?;
    let _ = std::fs::remove_file(&file);
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file)?.write_all(serde_json::to_string(&small)?.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Doc;
    use crate::pages;

    #[test]
    fn a_marked_copy_opens_and_the_first_bytes_stay() {
        let dir = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("python3").arg("tests/samples.py").arg(dir.path()).status().unwrap().success());
        let path = dir.path().join("paper.pdf");
        let before = std::fs::read(&path).unwrap();
        let Doc::Pages(p) = pages::pdf(&path, "").unwrap().doc else { panic!("no pages") };
        let spot = Rect::from_min_max(pos2(200.0, 600.0), pos2(300.0, 650.0));
        let marks = [
            Mark { page: 1, colour: [255, 0, 0], what: What::Highlight(vec![spot]) },
            Mark { page: 1, colour: [0, 0, 255], what: What::Pen(vec![vec![pos2(50.0, 700.0), pos2(250.0, 700.0)], vec![pos2(9.0, 9.0)]], 4.0) },
            Mark { page: 2, colour: [0, 0, 0], what: What::Note(pos2(80.0, 700.0), "Café (ok)\nline".into()) },
        ];
        let to = save(&path, &marks, &p.spaces).unwrap();
        let after = std::fs::read(&to).unwrap();
        assert!(after.starts_with(&before));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // marked again, the first marks stay
        let again = save(&to, &marks[..1], &p.spaces).unwrap();
        for file in [&to, &again] {
            let Doc::Pages(p) = pages::pdf(file, "").unwrap().doc else { panic!("no pages") };
            assert_eq!(p.sizes.len(), 12);
            p.request(1, 1.0, false, &Default::default());
            let image = p.ready.recv().unwrap().what.unwrap();
            let dot = |x: usize, y: usize| image.pixels[y * image.size[0] + x].to_array();
            assert_eq!(dot(250, 625), [255, 0, 0, 255]);
            assert_eq!(dot(150, 700), [0, 0, 255, 255]);
            assert_eq!(dot(400, 760), [255, 255, 255, 255]);
            p.request(2, 1.0, false, &Default::default());
            let image = p.ready.recv().unwrap().what.unwrap();
            let black = (680..740).any(|y| (80..160).any(|x| image.pixels[y * image.size[0] + x].r() < 90));
            assert!(black, "the note is not drawn");
        }
        assert!(save(&dir.path().join("locked.pdf"), &marks, &p.spaces[..3]).is_err());
        assert!(!writable("नमस्ते") && writable("naïve €"));
    }
}
