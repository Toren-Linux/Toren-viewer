//! The readable text of HTML, for web pages and e-books. Nothing is run or fetched.

use eframe::egui::ColorImage;

use crate::doc::{Block, Spans, Style};
use crate::{picture, text};

pub fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|c| c == b';');
        let known = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                "mdash" => '—',
                "ndash" => '–',
                "hellip" => '…',
                "lsquo" => '‘',
                "rsquo" => '’',
                "ldquo" => '“',
                "rdquo" => '”',
                "copy" => '©',
                "reg" => '®',
                "trade" => '™',
                "bull" => '•',
                "middot" => '·',
                "times" => '×',
                "deg" => '°',
                "euro" => '€',
                "eacute" => 'é',
                _ => {
                    let n = name.strip_prefix('#')?;
                    let v = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(v)?
                }
            };
            Some((c, e))
        });
        match known {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(i) = rest.find(name) {
        let fresh = rest[..i].ends_with(|c: char| c.is_whitespace());
        let after = rest[i + name.len()..].trim_start();
        rest = &rest[i + name.len()..];
        if let Some(v) = after.strip_prefix('=').filter(|_| fresh) {
            let v = v.trim_start();
            let value = match v.chars().next()? {
                q @ ('"' | '\'') => v[1..].split(q).next()?,
                _ => v.split(|c: char| c.is_whitespace() || c == '>').next()?,
            };
            return Some(unescape(value));
        }
    }
    None
}

/// Finds `needle` (ASCII, lower case) whatever its case.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    hay.as_bytes().windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

#[derive(Default)]
struct Page {
    out: Vec<Block>,
    spans: Spans,
    heading: u8,
    quote: usize,
    lists: Vec<Option<u64>>,
    mark: Option<String>,
    rows: Vec<Vec<String>>,
    tables: usize,
}

impl Page {
    fn flush(&mut self) {
        let mut spans = std::mem::take(&mut self.spans);
        if let Some(first) = spans.first_mut() {
            first.0 = first.0.trim_start().to_string();
        }
        if spans.iter().all(|s| s.0.trim().is_empty()) {
            return;
        }
        if self.tables > 0 {
            let words = spans.into_iter().map(|s| s.0).collect::<String>();
            if let Some(cell) = self.rows.last_mut().and_then(|r| r.last_mut()) {
                if !cell.is_empty() {
                    cell.push(' ');
                }
                cell.push_str(words.trim());
                return;
            }
            self.out.push(Block::Para(vec![(words, Style::default())]));
            return;
        }
        self.out.push(if self.heading > 0 {
            Block::Heading(self.heading, spans)
        } else if self.quote > 0 {
            Block::Quote(spans)
        } else if !self.lists.is_empty() {
            Block::Item { depth: self.lists.len() - 1, mark: self.mark.take().unwrap_or_default(), spans }
        } else {
            Block::Para(spans)
        });
    }
}

/// `find` gives the picture a `src` names, when the document carries it.
pub fn blocks(source: &str, find: &mut dyn FnMut(&str) -> Option<ColorImage>) -> Vec<Block> {
    let mut p = Page::default();
    let mut style = Style::default();
    let mut rest = source;
    while !rest.is_empty() {
        let lt = rest.find('<').unwrap_or(rest.len());
        if lt > 0 {
            let piece = unescape(&rest[..lt]);
            let mut words = piece.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            if piece.starts_with(|c: char| c.is_ascii_whitespace()) && !p.spans.is_empty() {
                words.insert(0, ' ');
            }
            if !words.trim().is_empty() && piece.ends_with(|c: char| c.is_ascii_whitespace()) {
                words.push(' ');
            }
            if !words.is_empty() {
                p.spans.push((words, style));
            }
            rest = &rest[lt..];
            continue;
        }
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |i| &rest[i + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let closing = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_lowercase();
        match name.as_str() {
            "script" | "style" | "head" | "template" | "svg" | "noscript" if !closing && !tag.ends_with('/') => {
                let close = format!("</{name}");
                rest = find_ci(rest, &close).map_or("", |i| rest[i..].split_once('>').map_or("", |x| x.1));
            }
            "pre" if !closing => {
                p.flush();
                let stop = find_ci(rest, "</pre").unwrap_or(rest.len());
                let mut body = String::new();
                for (i, part) in rest[..stop].split('<').enumerate() {
                    body.push_str(if i == 0 { part } else { part.split_once('>').map_or("", |x| x.1) });
                }
                p.out.push(Block::Code(text::plain(unescape(body.trim_matches('\n')).as_bytes())));
                rest = rest[stop..].split_once('>').map_or("", |x| x.1);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                p.flush();
                p.heading = if closing { 0 } else { name.as_bytes()[1] - b'0' };
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside" | "figure"
            | "figcaption" | "dl" | "dt" | "dd" | "body" | "address" | "form" | "title" => p.flush(),
            "br" => p.spans.push((if p.tables > 0 { " " } else { "\n" }.into(), style)),
            "hr" => {
                p.flush();
                p.out.push(Block::Rule);
            }
            "blockquote" => {
                p.flush();
                p.quote = if closing { p.quote.saturating_sub(1) } else { p.quote + 1 };
            }
            "ul" | "ol" => {
                p.flush();
                if closing {
                    p.lists.pop();
                } else {
                    p.lists.push((name == "ol").then_some(1));
                }
            }
            "li" => {
                p.flush();
                if !closing {
                    if p.lists.is_empty() {
                        p.lists.push(None);
                    }
                    p.mark = Some(match p.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "•".into(),
                    });
                }
            }
            "table" => {
                p.flush();
                if closing {
                    p.tables = p.tables.saturating_sub(1);
                    if p.tables == 0 {
                        let mut rows = std::mem::take(&mut p.rows);
                        rows.retain(|r| r.iter().any(|c| !c.is_empty()));
                        if !rows.is_empty() {
                            p.out.push(Block::Table(rows));
                        }
                    }
                } else {
                    p.tables += 1;
                }
            }
            "tr" if !closing && p.tables > 0 => {
                p.flush();
                p.rows.push(Vec::new());
            }
            "td" | "th" => {
                p.flush();
                if !closing && let Some(row) = p.rows.last_mut() {
                    row.push(String::new());
                }
            }
            "b" | "strong" => style.bold = !closing,
            "i" | "em" | "cite" => style.italic = !closing,
            "code" | "kbd" | "tt" | "samp" => style.code = !closing,
            "s" | "del" | "strike" => style.strike = !closing,
            "a" => style.link = !closing && attribute(tag, "href").is_some(),
            "img" | "image" => {
                let src = attribute(tag, "src").or_else(|| attribute(tag, "href"));
                let image = src.and_then(|s| match s.strip_prefix("data:") {
                    Some(data) => {
                        let (kind, body) = data.split_once(";base64,")?;
                        picture::embedded(&base64(body)?, if kind.contains("svg") { ".svg" } else { "" })
                    }
                    None => find(&s),
                });
                if let Some(image) = image {
                    p.flush();
                    p.out.push(Block::Image(image));
                } else if let Some(alt) = attribute(tag, "alt").filter(|a| !a.is_empty()) {
                    p.spans.push((alt, Style { italic: true, ..style }));
                }
            }
            _ => {}
        }
    }
    p.flush();
    p.out
}
