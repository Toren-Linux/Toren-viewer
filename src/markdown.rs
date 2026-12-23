//! Markdown and notebooks.

use std::path::Path;

use anyhow::{Context, Result};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::doc::{self, Block, Spans, Style};
use crate::{html, picture, text};

/// `base` is the folder pictures are looked up in. Web pictures are not fetched.
pub fn blocks(source: &str, base: Option<&Path>) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut out = Vec::new();
    let mut spans: Spans = Vec::new();
    let mut style = Style::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut mark: Option<String> = None;
    let mut quote = 0usize;
    let mut code: Option<(String, String)> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut in_table = false;
    let mut raw_html = String::new();
    let mut skip = false;

    fn flush(out: &mut Vec<Block>, spans: &mut Spans, quote: usize, lists: &[Option<u64>], mark: &mut Option<String>) {
        if spans.is_empty() {
            return;
        }
        let spans = std::mem::take(spans);
        out.push(if quote > 0 {
            Block::Quote(spans)
        } else if !lists.is_empty() {
            Block::Item { depth: lists.len() - 1, mark: mark.take().unwrap_or_default(), spans }
        } else {
            Block::Para(spans)
        });
    }

    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => flush(&mut out, &mut spans, quote, &lists, &mut mark),
                Tag::BlockQuote(_) => quote += 1,
                Tag::CodeBlock(kind) => {
                    flush(&mut out, &mut spans, quote, &lists, &mut mark);
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split([' ', ',']).next().unwrap_or("").to_lowercase(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::List(first) => {
                    flush(&mut out, &mut spans, quote, &lists, &mut mark);
                    lists.push(first);
                }
                Tag::Item => {
                    mark = Some(match lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "•".into(),
                    });
                }
                Tag::Table(_) => in_table = true,
                Tag::TableHead | Tag::TableRow => rows.push(Vec::new()),
                Tag::Emphasis => style.italic = true,
                Tag::Strong => style.bold = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { .. } => style.link = true,
                Tag::MetadataBlock(_) => skip = true,
                Tag::Image { dest_url, .. } => {
                    let local = base.filter(|_| !dest_url.contains("://") && !dest_url.starts_with("data:"));
                    if let Some(file) = local.map(|b| b.join(dest_url.as_ref()))
                        && file.is_file()
                        && let Some(image) = doc::read(&file).ok().and_then(|b| picture::embedded(&b, &dest_url))
                    {
                        flush(&mut out, &mut spans, quote, &lists, &mut mark);
                        out.push(Block::Image(image));
                        skip = true;
                    } else {
                        style.italic = true;
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(level) => {
                    out.push(Block::Heading(level as u8, std::mem::take(&mut spans)));
                }
                TagEnd::Paragraph | TagEnd::Item => flush(&mut out, &mut spans, quote, &lists, &mut mark),
                TagEnd::BlockQuote(_) => {
                    flush(&mut out, &mut spans, quote, &lists, &mut mark);
                    quote = quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, body)) = code.take() {
                        out.push(Block::Code(text::coloured(&body, extension(&lang), "")));
                    }
                }
                TagEnd::List(_) => {
                    flush(&mut out, &mut spans, quote, &lists, &mut mark);
                    lists.pop();
                }
                TagEnd::Table => {
                    in_table = false;
                    out.push(Block::Table(std::mem::take(&mut rows)));
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut spans).into_iter().map(|s| s.0).collect();
                    if let Some(row) = rows.last_mut() {
                        row.push(cell);
                    }
                }
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strong => style.bold = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => style.link = false,
                TagEnd::Image => {
                    skip = false;
                    style.italic = false;
                }
                TagEnd::MetadataBlock(_) => skip = false,
                TagEnd::HtmlBlock => {
                    out.extend(html::blocks(&std::mem::take(&mut raw_html), &mut |src| {
                        let file = base?.join(src);
                        file.is_file().then(|| doc::read(&file).ok())?.and_then(|b| picture::embedded(&b, src))
                    }));
                }
                _ => {}
            },
            Event::Text(t) => match &mut code {
                Some((_, body)) => body.push_str(&t),
                None if skip => {}
                None => spans.push((t.into_string(), style)),
            },
            Event::Code(t) => spans.push((t.into_string(), Style { code: true, ..style })),
            Event::Html(t) => raw_html.push_str(&t),
            Event::InlineHtml(t) if t.starts_with("<br") => spans.push(("\n".into(), style)),
            Event::SoftBreak => spans.push((" ".into(), style)),
            Event::HardBreak => spans.push((if in_table { " " } else { "\n" }.into(), style)),
            Event::Rule => out.push(Block::Rule),
            Event::TaskListMarker(done) => mark = Some(if done { "☑" } else { "☐" }.into()),
            _ => {}
        }
    }
    flush(&mut out, &mut spans, quote, &lists, &mut mark);
    out
}

fn extension(lang: &str) -> &str {
    match lang {
        "rust" => "rs",
        "python" => "py",
        "javascript" | "typescript" => "js",
        "shell" | "console" | "fish" => "sh",
        "markdown" => "md",
        "ruby" => "rb",
        "golang" => "go",
        "c++" => "cpp",
        "csharp" => "cs",
        other => other,
    }
}

pub fn notebook(bytes: &[u8]) -> Result<Vec<Block>> {
    let v: serde_json::Value = serde_json::from_slice(bytes)?;
    let joined = |v: &serde_json::Value| match v {
        serde_json::Value::Array(a) => a.iter().filter_map(|s| s.as_str()).collect::<String>(),
        other => other.as_str().unwrap_or("").to_string(),
    };
    let mut out = Vec::new();
    for cell in v["cells"].as_array().context("it has no cells")? {
        let source = joined(&cell["source"]);
        if cell["cell_type"] == "markdown" {
            out.extend(blocks(&source, None));
            continue;
        }
        out.push(Block::Code(text::coloured(&source, "py", "")));
        for output in cell["outputs"].as_array().into_iter().flatten() {
            let png = joined(&output["data"]["image/png"]);
            if let Some(image) = html::base64(&png).filter(|b| !b.is_empty()).and_then(|b| picture::embedded(&b, "")) {
                out.push(Block::Image(image));
                continue;
            }
            let said = joined(&output["text"]) + &joined(&output["data"]["text/plain"]);
            if !said.is_empty() {
                out.push(Block::Quote(vec![(said.trim_end().into(), Style { code: true, ..Style::default() })]));
            }
        }
    }
    Ok(out)
}
