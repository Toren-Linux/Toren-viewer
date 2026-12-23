//! Plain text and source code.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::doc::{self, Doc, Loaded};

static SYNTAX: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

/// Colouring costs far more than reading; past this it is plain.
const MAX_COLOURED: usize = 1 << 20;
const MAX_LINE: usize = 4000;

/// One run of a line: its colour in the dark and the light theme, and its text.
/// `None` is the plain ink colour.
pub type Run = (Option<([u8; 3], [u8; 3])>, String);

#[derive(Default)]
pub struct Text {
    pub lines: Vec<Vec<Run>>,
    pub widest: usize,
}

impl Text {
    pub fn line(&self, i: usize) -> String {
        self.lines[i].iter().map(|(_, t)| t.as_str()).collect()
    }
}

pub fn looks_like_text(b: &[u8]) -> bool {
    if b.starts_with(&[0xff, 0xfe]) || b.starts_with(&[0xfe, 0xff]) {
        return true;
    }
    let b = &b[..b.len().min(8192)];
    let odd = b.iter().filter(|c| **c < 32 && !matches!(**c, b'\n' | b'\r' | b'\t' | 0x0c | 0x1b)).count();
    if b.contains(&0) || odd * 50 > b.len() {
        return false;
    }
    // the sample may end inside a character
    match std::str::from_utf8(b) {
        Ok(_) => true,
        Err(e) if e.error_len().is_none() => true,
        Err(_) => b.iter().filter(|c| **c >= 128).count() * 4 < b.len(),
    }
}

pub fn decode(b: &[u8]) -> String {
    let encoding = match encoding_rs::Encoding::for_bom(b) {
        Some((e, _)) => e,
        None if std::str::from_utf8(b).is_ok() => encoding_rs::UTF_8,
        None => encoding_rs::WINDOWS_1252,
    };
    encoding.decode(b).0.into_owned()
}

fn cut(line: &str) -> String {
    let line = line.trim_end_matches(['\n', '\r']).replace('\t', "    ");
    if line.chars().count() > MAX_LINE {
        let mut s: String = line.chars().take(MAX_LINE).collect();
        s.push_str(" …");
        return s;
    }
    line
}

fn finish(lines: Vec<Vec<Run>>) -> Text {
    let width = |l: &Vec<Run>| l.iter().map(|(_, t)| t.chars().count()).sum();
    let widest = lines.iter().map(width).max().unwrap_or(0);
    Text { lines, widest }
}

pub fn plain(b: &[u8]) -> Text {
    finish(decode(b).lines().map(|l| vec![(None, cut(l))]).collect())
}

fn syntax_for(ext: &str, name: &str, first: &str) -> Option<&'static SyntaxReference> {
    // names the bundled syntaxes do not know, by the closest one they do
    let ext = match ext {
        "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "qml" => "js",
        "jsonc" | "json5" | "webmanifest" | "geojson" => "json",
        "zsh" | "bash" | "ksh" | "ebuild" | "install" => "sh",
        "toml" | "ini" | "conf" | "cfg" | "desktop" | "service" | "properties" | "env" => "yaml",
        "kt" | "kts" | "swift" | "dart" | "gradle" => "java",
        "hh" | "cu" | "ino" | "glsl" | "frag" | "vert" | "wgsl" | "zig" => "cpp",
        "scss" | "sass" | "less" => "css",
        "svg" | "xml" | "ui" | "plist" | "gpx" | "kml" | "fodt" => "xml",
        "vue" | "svelte" | "astro" => "html",
        other => other,
    };
    SYNTAX
        .find_syntax_by_extension(ext)
        .or_else(|| SYNTAX.find_syntax_by_extension(name))
        .or_else(|| SYNTAX.find_syntax_by_first_line(first))
}

pub fn highlighted(b: &[u8], ext: &str) -> Text {
    coloured(&decode(b), ext, "")
}

pub fn coloured(s: &str, ext: &str, name: &str) -> Text {
    let syntax = syntax_for(ext, name, s.lines().next().unwrap_or(""));
    let Some(syntax) = syntax.filter(|x| x.name != "Plain Text" && s.len() <= MAX_COLOURED) else {
        return plain(s.as_bytes());
    };
    let theme = |n: &str| -> &'static Theme { &THEMES.themes[n] };
    let mut dark = HighlightLines::new(syntax, theme("base16-ocean.dark"));
    let mut light = HighlightLines::new(syntax, theme("InspiredGitHub"));
    let mut lines = Vec::new();
    for line in s.split_inclusive('\n') {
        // one endless line would hold the highlighter for minutes
        if line.len() > MAX_LINE {
            lines.push(vec![(None, cut(line))]);
            continue;
        }
        let (Ok(d), Ok(l)) = (dark.highlight_line(line, &SYNTAX), light.highlight_line(line, &SYNTAX)) else {
            lines.push(vec![(None, cut(line))]);
            continue;
        };
        // the two themes can split a line differently: walk both
        let mut out: Vec<Run> = Vec::new();
        let (mut at, mut li, mut lend) = (0, 0, l.first().map_or(0, |x| x.1.len()));
        for (style, piece) in d {
            while at >= lend && li + 1 < l.len() {
                li += 1;
                lend += l[li].1.len();
            }
            let c = |c: syntect::highlighting::Color| [c.r, c.g, c.b];
            let day = l.get(li).map_or([40; 3], |x| c(x.0.foreground));
            out.push((Some((c(style.foreground), day)), cut(piece)));
            at += piece.len();
        }
        lines.push(out);
    }
    finish(lines)
}

pub fn file(path: &Path) -> Result<Loaded> {
    let ext = doc::extension(path);
    let bytes = doc::read(path)?;
    let mut s = decode(&bytes);
    let mut note = None;
    if matches!(ext.as_str(), "json" | "geojson" | "webmanifest")
        && s.lines().any(|l| l.len() > 500)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&s)
        && let Ok(pretty) = serde_json::to_string_pretty(&v)
    {
        s = pretty;
        note = Some("Laid out over several lines to make it readable".to_string());
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = coloured(&s, &ext, &name);
    let mut loaded = Loaded::new(Doc::Text(Text::default())).fact("Lines", text.lines.len());
    loaded.doc = Doc::Text(text);
    loaded.note = note;
    Ok(loaded)
}
