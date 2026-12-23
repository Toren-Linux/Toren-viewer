//! Audio and video: a picture and the details here, playing in mpv.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use eframe::egui::ColorImage;
use serde_json::Value;

use crate::doc::{Doc, Loaded};
use crate::picture;

pub struct Media {
    pub poster: Option<ColorImage>,
    /// The poster is a waveform, drawn in the theme's accent.
    pub wave: bool,
}

pub fn handles(ext: &str) -> bool {
    matches!(
        ext,
        "mp4" | "m4v" | "mkv" | "webm" | "mov" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "m2ts" | "mts" | "3gp" | "ogv"
            | "vob" | "mxf" | "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "aac" | "m4a" | "m4b" | "wma" | "aiff"
            | "aif" | "ape" | "ac3" | "amr" | "mka" | "wv" | "dsf" | "au"
    )
}

/// A name ffmpeg cannot take for an option or for another protocol.
fn input(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push(path);
    s
}

fn run(program: &str, args: &[&str], path: &Path, after: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("timeout")
        .args(["15", program, "-v", "error", "-protocol_whitelist", "file,pipe,crypto,data"])
        .args(args)
        .arg("-i")
        .arg(input(path))
        .args(after)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .with_context(|| format!("{program} is not installed"))?;
    Ok(out.stdout)
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn load(path: &Path) -> Result<Loaded> {
    let out = run("ffprobe", &["-print_format", "json", "-show_format", "-show_streams"], path, &[])?;
    let info: Value = serde_json::from_slice(&out).unwrap_or(Value::Null);
    let streams = info["streams"].as_array().cloned().unwrap_or_default();
    if streams.is_empty() {
        bail!("ffmpeg found no sound or picture in it");
    }
    let cover = |s: &Value| s["disposition"]["attached_pic"] == 1;
    let video = streams.iter().find(|s| s["codec_type"] == "video" && !cover(s));
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    let seconds: f64 = info["format"]["duration"].as_str().and_then(|d| d.parse().ok()).unwrap_or(0.0);

    let scale = "scale='min(1280,iw)':-2";
    let still = ["-frames:v", "1", "-vf", scale, "-f", "image2pipe", "-c:v", "png", "-"];
    let mut wave = false;
    let png = if video.is_some() {
        // a little way in: the first frame is often black
        let at = format!("{:.2}", (seconds * 0.1).min(60.0));
        let png = run("ffmpeg", &["-ss", &at], path, &still)?;
        if png.is_empty() { run("ffmpeg", &[], path, &still)? } else { png }
    } else if streams.iter().any(cover) {
        run("ffmpeg", &[], path, &still)?
    } else {
        wave = true;
        let draw = "aformat=channel_layouts=mono,showwavespic=s=1200x240:colors=white";
        run("ffmpeg", &[], path, &["-filter_complex", draw, "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])?
    };
    let poster = picture::embedded(&png, "");
    let mut loaded = Loaded::new(Doc::Media(Media { wave: wave && poster.is_some(), poster }));
    let tags = &info["format"]["tags"];
    let tag = |name: &str| {
        let own = tags.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?;
        own.1.as_str().filter(|s| !s.trim().is_empty()).map(|s| s.to_string())
    };
    for (label, name) in [("Title", "title"), ("Artist", "artist"), ("Album", "album"), ("Date", "date")] {
        if let Some(v) = tag(name) {
            loaded = loaded.fact(label, v);
        }
    }
    if seconds > 0.0 {
        loaded = loaded.fact("Length", clock(seconds));
    }
    if let Some(v) = video {
        loaded = loaded
            .fact("Picture", format!("{} × {}", v["width"], v["height"]))
            .fact("Video", v["codec_name"].as_str().unwrap_or("unknown"));
        let rate = v["avg_frame_rate"].as_str().and_then(|r| r.split_once('/'));
        if let Some((a, b)) = rate.and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?)))
            && b > 0.0
        {
            loaded = loaded.fact("Frame rate", format!("{:.0} fps", a / b));
        }
    }
    if let Some(a) = audio {
        let hz = a["sample_rate"].as_str().and_then(|r| r.parse::<f64>().ok()).unwrap_or(0.0);
        loaded = loaded.fact("Sound", format!("{}, {:.1} kHz", a["codec_name"].as_str().unwrap_or("unknown"), hz / 1000.0));
    }
    Ok(loaded)
}
