//! Word, PowerPoint, OpenDocument, RTF and EPUB: their text, tables and pictures,
//! not the printed layout.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context, Result, bail};
use eframe::egui::ColorImage;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::doc::{self, Block, Doc, Loaded, MAX_MEMBER, Spans, Style};
use crate::{html, picture};

type Zip = zip::ZipArchive<BufReader<File>>;

const LAYOUT: &str = "Text, tables and pictures only: the printed layout is not reproduced";

pub fn open_zip(path: &Path) -> Result<Zip> {
    Ok(zip::ZipArchive::new(BufReader::new(File::open(path)?))?)
}

pub fn member(zip: &mut Zip, name: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    zip.by_name(name)?.take(MAX_MEMBER).read_to_end(&mut out)?;
    Ok(out)
}

/// `a/b/../c` as an archive names it.
fn resolve(folder: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') { Vec::new() } else { folder.split('/').collect() };
    for part in target.split('/') {
        match part {
            ".." => {
                parts.pop();
            }
            "" | "." => {}
            p => parts.push(p),
        }
    }
    parts.retain(|p| !p.is_empty());
    parts.join("/")
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    let found = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == name.as_bytes())?;
    Some(found.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok()?.into_owned())
}

fn rels(zip: &mut Zip, part: &str) -> HashMap<String, String> {
    let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
    let mut map = HashMap::new();
    let Ok(xml) = member(zip, &format!("{folder}/_rels/{file}.rels")) else { return map };
    let mut reader = Reader::from_reader(&xml[..]);
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Empty(e) | Event::Start(e) => {
                if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    map.insert(id, resolve(folder, &target));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    map
}

fn entity(name: &[u8]) -> Option<char> {
    Some(match name {
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        n => {
            let n = std::str::from_utf8(n).ok()?.strip_prefix('#')?;
            let v = match n.strip_prefix('x') {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(v)?
        }
    })
}

/// Word and PowerPoint share these element names.
fn ooxml(xml: &[u8], image: &mut dyn FnMut(&str) -> Option<ColorImage>) -> Result<Vec<Block>> {
    let mut reader = Reader::from_reader(xml);
    let mut out = Vec::new();
    let mut spans: Spans = Vec::new();
    let mut style = Style::default();
    let (mut heading, mut item, mut in_text) = (0u8, None::<usize>, false);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut tables = 0usize;
    loop {
        let event = reader.read_event()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"p" if !empty => (heading, item, style) = (0, None, Style::default()),
                b"pStyle" => {
                    let v = attr(&e, "val").unwrap_or_default().to_lowercase();
                    if let Some(n) = v.strip_prefix("heading") {
                        heading = n.trim().parse().unwrap_or(2).clamp(1, 6);
                    } else if v == "title" {
                        heading = 1;
                    } else if v.starts_with("list") {
                        item = item.or(Some(0));
                    }
                }
                b"ph" if attr(&e, "type").is_some_and(|t| t == "title" || t == "ctrTitle") => heading = 2,
                b"ilvl" => item = attr(&e, "val").and_then(|v| v.parse().ok()).or(Some(0)),
                b"numPr" => item = item.or(Some(0)),
                b"r" => style = Style::default(),
                b"b" => style.bold = attr(&e, "val").is_none_or(|v| v != "0" && v != "false"),
                b"i" => style.italic = attr(&e, "val").is_none_or(|v| v != "0" && v != "false"),
                b"strike" => style.strike = attr(&e, "val").is_none_or(|v| v != "0" && v != "false"),
                b"rPr" => {
                    style.bold |= attr(&e, "b").is_some_and(|v| v == "1");
                    style.italic |= attr(&e, "i").is_some_and(|v| v == "1");
                }
                b"t" => in_text = !empty,
                b"tab" if !spans.is_empty() => spans.push(("    ".into(), style)),
                b"br" => spans.push(("\n".into(), style)),
                b"tbl" if !empty => tables += 1,
                b"tr" if tables > 0 => rows.push(Vec::new()),
                b"tc" => {
                    if let Some(row) = rows.last_mut() {
                        row.push(String::new());
                    }
                }
                b"blip" => {
                    if let Some(i) = attr(&e, "embed").and_then(|id| image(&id)) {
                        out.push(Block::Image(i));
                    }
                }
                _ => {}
            },
            Event::Text(t) if in_text => spans.push((t.decode()?.into_owned(), style)),
            Event::GeneralRef(r) if in_text => {
                if let Some(c) = entity(&r) {
                    spans.push((c.to_string(), style));
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => {
                    let spans = std::mem::take(&mut spans);
                    if tables > 0 {
                        if let Some(cell) = rows.last_mut().and_then(|r| r.last_mut()) {
                            if !cell.is_empty() {
                                cell.push('\n');
                            }
                            cell.extend(spans.into_iter().map(|s| s.0));
                        }
                    } else if spans.iter().any(|s| !s.0.trim().is_empty()) {
                        out.push(match (heading, item) {
                            (h, _) if h > 0 => Block::Heading(h, spans),
                            (_, Some(depth)) => Block::Item { depth, mark: "•".into(), spans },
                            _ => Block::Para(spans),
                        });
                    }
                }
                b"tbl" => {
                    tables = tables.saturating_sub(1);
                    if tables == 0 {
                        out.push(Block::Table(std::mem::take(&mut rows)));
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

fn part(zip: &mut Zip, name: &str) -> Result<Vec<Block>> {
    let xml = member(zip, name)?;
    let rels = rels(zip, name);
    ooxml(&xml, &mut |id| {
        let file = rels.get(id)?;
        picture::embedded(&member(zip, file).ok()?, file)
    })
}

fn rich(blocks: Vec<Block>) -> Loaded {
    Loaded::new(Doc::Rich { blocks, source: None }).note(LAYOUT)
}

pub fn word(path: &Path) -> Result<Loaded> {
    Ok(rich(part(&mut open_zip(path)?, "word/document.xml")?))
}

/// The number in a name, so that slide 10 comes after slide 9.
pub fn natural(name: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let words = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let digits = rest[words..].find(|c: char| !c.is_ascii_digit()).map_or(rest.len(), |i| words + i);
        out.push((0, rest[..words].to_lowercase()));
        out.push((rest[words..digits].parse().unwrap_or(0), rest[words..digits].to_string()));
        rest = &rest[digits..];
    }
    out
}

pub fn slides(path: &Path) -> Result<Loaded> {
    let mut zip = open_zip(path)?;
    let mut names: Vec<String> = zip
        .file_names()
        .filter_map(|n| Some(n.ok()?.into_owned()))
        .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .collect();
    names.sort_by_key(|n| natural(n));
    let mut out = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            out.push(Block::Rule);
        }
        out.push(Block::Para(vec![(format!("Slide {}", i + 1), Style { code: true, ..Style::default() })]));
        out.extend(part(&mut zip, name)?);
    }
    Ok(rich(out).fact("Slides", names.len()))
}

pub fn open_document(path: &Path) -> Result<Loaded> {
    let mut zip = if doc::extension(path) == "fodt" { None } else { Some(open_zip(path)?) };
    let xml = match &mut zip {
        Some(z) => member(z, "content.xml")?,
        None => doc::read(path)?,
    };
    let mut reader = Reader::from_reader(&xml[..]);
    let mut out = Vec::new();
    let mut spans: Spans = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut bold: HashMap<String, (bool, bool)> = HashMap::new();
    let mut naming = None;
    let mut styles = vec![Style::default()];
    let (mut depth, mut tables, mut lists, mut slides, mut body) = (0usize, 0usize, 0usize, 0usize, false);
    let mut heading = 0u8;
    loop {
        let event = reader.read_event()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                b"office:body" => body = true,
                b"style:style" => naming = attr(&e, "name"),
                b"style:text-properties" => {
                    if let Some(name) = &naming {
                        let b = attr(&e, "font-weight").is_some_and(|v| v == "bold");
                        let i = attr(&e, "font-style").is_some_and(|v| v == "italic");
                        bold.insert(name.clone(), (b, i));
                    }
                }
                b"text:h" | b"text:p" if body && !empty => {
                    depth += 1;
                    heading = if e.name().as_ref() == b"text:h" {
                        attr(&e, "outline-level").and_then(|v| v.parse().ok()).unwrap_or(2)
                    } else {
                        0
                    };
                }
                b"text:span" if !empty => {
                    let (b, i) = attr(&e, "style-name").and_then(|n| bold.get(&n).copied()).unwrap_or_default();
                    styles.push(Style { bold: b, italic: i, ..Style::default() });
                }
                b"text:s" => {
                    let n = attr(&e, "c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(200);
                    spans.push((" ".repeat(n), Style::default()));
                }
                b"text:tab" => spans.push(("    ".into(), Style::default())),
                b"text:line-break" => spans.push(("\n".into(), Style::default())),
                b"text:list" if !empty => lists += 1,
                b"table:table" if !empty => tables += 1,
                b"table:table-row" => rows.push(Vec::new()),
                b"table:table-cell" => {
                    if let Some(row) = rows.last_mut() {
                        row.push(String::new());
                    }
                }
                b"draw:page" => {
                    slides += 1;
                    if slides > 1 {
                        out.push(Block::Rule);
                    }
                    out.push(Block::Para(vec![(format!("Slide {slides}"), Style { code: true, ..Style::default() })]));
                }
                b"draw:image" => {
                    if let (Some(z), Some(href)) = (&mut zip, attr(&e, "href"))
                        && let Some(i) = member(z, &resolve("", &href)).ok().and_then(|b| picture::embedded(&b, &href))
                    {
                        out.push(Block::Image(i));
                    }
                }
                _ => {}
            },
            Event::Text(t) if depth > 0 => spans.push((t.decode()?.into_owned(), *styles.last().unwrap_or(&Style::default()))),
            Event::GeneralRef(r) if depth > 0 => {
                if let Some(c) = entity(&r) {
                    spans.push((c.to_string(), *styles.last().unwrap_or(&Style::default())));
                }
            }
            Event::End(e) => match e.name().as_ref() {
                b"style:style" => naming = None,
                b"text:span" if styles.len() > 1 => {
                    styles.pop();
                }
                b"text:list" => lists = lists.saturating_sub(1),
                b"text:h" | b"text:p" if body => {
                    depth = depth.saturating_sub(1);
                    let spans = std::mem::take(&mut spans);
                    if tables > 0 {
                        if let Some(cell) = rows.last_mut().and_then(|r| r.last_mut()) {
                            cell.extend(spans.into_iter().map(|s| s.0));
                        }
                    } else if spans.iter().any(|s| !s.0.trim().is_empty()) {
                        out.push(match (heading, lists) {
                            (h, _) if h > 0 => Block::Heading(h.min(6), spans),
                            (_, l) if l > 0 => Block::Item { depth: l - 1, mark: "•".into(), spans },
                            _ => Block::Para(spans),
                        });
                    }
                }
                b"table:table" => {
                    tables = tables.saturating_sub(1);
                    if tables == 0 {
                        out.push(Block::Table(std::mem::take(&mut rows)));
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    let loaded = rich(out);
    Ok(if slides > 0 { loaded.fact("Slides", slides) } else { loaded })
}

pub fn epub(path: &Path) -> Result<Loaded> {
    let mut zip = open_zip(path)?;
    let container = member(&mut zip, "META-INF/container.xml")?;
    let first = |xml: &[u8], tag: &str, name: &str| {
        let mut reader = Reader::from_reader(xml);
        loop {
            match reader.read_event().ok()? {
                Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == tag.as_bytes() => return attr(&e, name),
                Event::Eof => return None,
                _ => {}
            }
        }
    };
    let package = first(&container, "rootfile", "full-path").context("the book has no contents file")?;
    let folder = package.rsplit_once('/').map_or("", |x| x.0).to_string();
    let xml = member(&mut zip, &package)?;
    let mut reader = Reader::from_reader(&xml[..]);
    let (mut files, mut order) = (HashMap::new(), Vec::new());
    let (mut facts, mut naming, mut text) = (Vec::new(), None::<&str>, String::new());
    loop {
        let event = reader.read_event()?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(e) | Event::Empty(e) => match e.local_name().as_ref() {
                b"item" => {
                    if let (Some(id), Some(href)) = (attr(&e, "id"), attr(&e, "href")) {
                        files.insert(id, resolve(&folder, &percent(&href)));
                    }
                }
                b"itemref" => order.extend(attr(&e, "idref")),
                b"title" if !empty => {
                    naming = Some("Title");
                    text.clear();
                }
                b"creator" if !empty => {
                    naming = Some("Author");
                    text.clear();
                }
                _ => naming = None,
            },
            Event::Text(t) if naming.is_some() => text.push_str(&t.decode()?),
            Event::GeneralRef(r) if naming.is_some() => text.extend(entity(&r)),
            Event::End(e) if matches!(e.local_name().as_ref(), b"title" | b"creator") => {
                if let Some(n) = naming.take()
                    && !text.is_empty()
                {
                    facts.push((n.to_string(), std::mem::take(&mut text)));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut out = Vec::new();
    for name in order.iter().filter_map(|id| files.get(id)) {
        let Ok(page) = member(&mut zip, name) else { continue };
        let inside = name.rsplit_once('/').map_or("", |x| x.0);
        let blocks = html::blocks(&String::from_utf8_lossy(&page), &mut |src| {
            let file = resolve(inside, &percent(src));
            picture::embedded(&member(&mut zip, &file).ok()?, &file)
        });
        if !out.is_empty() && !blocks.is_empty() {
            out.push(Block::Rule);
        }
        out.extend(blocks);
    }
    if out.is_empty() {
        bail!("the book has no readable chapters");
    }
    let mut loaded = Loaded::new(Doc::Rich { blocks: out, source: None }).fact("Chapters", order.len());
    loaded.facts.splice(0..0, facts);
    Ok(loaded)
}

fn percent(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn rtf(path: &Path) -> Result<Loaded> {
    let b = doc::read(path)?;
    let mut out = Vec::new();
    let mut spans: Spans = Vec::new();
    let mut stack = vec![(Style::default(), false)];
    let mut i = 0;
    let mut skip = 0usize;
    let mut raw: Vec<u8> = Vec::new();
    let put = |raw: &mut Vec<u8>, spans: &mut Spans, style: Style| {
        if !raw.is_empty() {
            spans.push((encoding_rs::WINDOWS_1252.decode(raw).0.into_owned(), style));
            raw.clear();
        }
    };
    while i < b.len() {
        let (style, hidden) = *stack.last().unwrap_or(&(Style::default(), false));
        match b[i] {
            b'{' => {
                put(&mut raw, &mut spans, style);
                stack.push((style, hidden));
                i += 1;
            }
            b'}' => {
                put(&mut raw, &mut spans, style);
                stack.pop();
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&c) = b.get(i) else { break };
                if !c.is_ascii_alphabetic() {
                    i += 1;
                    match c {
                        b'\'' => {
                            let h = b.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok());
                            i += 2;
                            if skip > 0 {
                                skip -= 1;
                            } else if let Some(v) = h.and_then(|h| u8::from_str_radix(h, 16).ok()).filter(|_| !hidden) {
                                raw.push(v);
                            }
                        }
                        b'*' => {
                            if let Some(top) = stack.last_mut() {
                                top.1 = true;
                            }
                        }
                        b'~' if !hidden => raw.push(b' '),
                        b'\\' | b'{' | b'}' if !hidden => raw.push(c),
                        _ => {}
                    }
                    continue;
                }
                let start = i;
                while b.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
                    i += 1;
                }
                let word = std::str::from_utf8(&b[start..i])?;
                let digits = i;
                while b.get(i).is_some_and(|c| c.is_ascii_digit() || (i == digits && *c == b'-')) {
                    i += 1;
                }
                let n: Option<i64> = std::str::from_utf8(&b[digits..i])?.parse().ok();
                if b.get(i) == Some(&b' ') {
                    i += 1;
                }
                put(&mut raw, &mut spans, style);
                let Some(top) = stack.last_mut() else { continue };
                match word {
                    "b" => top.0.bold = n != Some(0),
                    "i" => top.0.italic = n != Some(0),
                    "strike" => top.0.strike = n != Some(0),
                    "plain" => top.0 = Style::default(),
                    "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "object" => top.1 = true,
                    "par" | "sect" | "page" if !hidden => out.push(Block::Para(std::mem::take(&mut spans))),
                    "line" if !hidden => spans.push(("\n".into(), style)),
                    "tab" | "cell" if !hidden => spans.push(("    ".into(), style)),
                    "row" if !hidden => out.push(Block::Para(std::mem::take(&mut spans))),
                    "u" if !hidden => {
                        // the characters after it are for readers without Unicode
                        let v = n.unwrap_or(0);
                        spans.push((char::from_u32((if v < 0 { v + 65536 } else { v }) as u32).unwrap_or('\u{fffd}').into(), style));
                        skip = 1;
                    }
                    _ => {}
                }
            }
            b'\r' | b'\n' => i += 1,
            c => {
                if skip > 0 {
                    skip -= 1;
                } else if !hidden {
                    raw.push(c);
                }
                i += 1;
            }
        }
    }
    put(&mut raw, &mut spans, Style::default());
    out.push(Block::Para(spans));
    out.retain(|b| !matches!(b, Block::Para(s) if s.iter().all(|s| s.0.trim().is_empty())));
    Ok(rich(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docx_unescapes_general_refs_in_text() {
        let xml = br#"<w:document><w:body><w:p><w:r><w:t>a &lt; b &amp; &#99; &#x64; &gt; &quot;e&quot; &apos;f&apos;</w:t></w:r></w:p></w:body></w:document>"#;
        let blocks = ooxml(xml, &mut |_| None).unwrap();
        assert_eq!(blocks.len(), 1);
        let Block::Para(spans) = &blocks[0] else { panic!("expected paragraph") };
        let text: String = spans.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(text, "a < b & c d > \"e\" 'f'");
    }
}
