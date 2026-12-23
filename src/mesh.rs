//! 3D models: STL, OBJ, PLY and OFF, drawn on the CPU.

use std::path::Path;

use anyhow::{Context, Result, bail};
use eframe::egui::{Color32, ColorImage};

use crate::doc::{self, Doc, Loaded};

const MAX_FACES: usize = 3_000_000;

type V = [f32; 3];

pub struct Mesh {
    faces: Vec<[V; 3]>,
}

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn number(s: Option<&str>) -> Result<f32> {
    s.context("a number is missing")?.parse().context("a number is damaged")
}

fn fan(points: &[V], corners: &[usize], faces: &mut Vec<[V; 3]>) -> Result<()> {
    let at = |i: usize| points.get(i).copied().context("a face names a missing point");
    for k in 2..corners.len() {
        faces.push([at(corners[0])?, at(corners[k - 1])?, at(corners[k])?]);
    }
    if faces.len() > MAX_FACES {
        bail!("the model has too many faces to draw");
    }
    Ok(())
}

pub fn load(path: &Path, ext: &str) -> Result<Loaded> {
    let bytes = doc::read(path)?;
    let mut faces = match ext {
        "stl" => stl(&bytes)?,
        "obj" => obj(&String::from_utf8_lossy(&bytes))?,
        "ply" => ply(&bytes)?,
        _ => off(&String::from_utf8_lossy(&bytes))?,
    };
    faces.retain(|f| f.iter().flatten().all(|v| v.is_finite()));
    if faces.is_empty() {
        bail!("the model has no faces");
    }
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in faces.iter().flatten() {
        for i in 0..3 {
            low[i] = low[i].min(p[i]);
            high[i] = high[i].max(p[i]);
        }
    }
    let size = sub(high, low);
    let far = (size[0].powi(2) + size[1].powi(2) + size[2].powi(2)).sqrt().max(f32::MIN_POSITIVE) / 2.0;
    for p in faces.iter_mut().flatten() {
        for i in 0..3 {
            p[i] = (p[i] - (low[i] + high[i]) / 2.0) / far;
        }
    }
    let count = faces.len();
    Ok(Loaded::new(Doc::Mesh(Mesh { faces }))
        .fact("Faces", count)
        .fact("Size", format!("{:.1} × {:.1} × {:.1}", size[0], size[1], size[2])))
}

fn stl(b: &[u8]) -> Result<Vec<[V; 3]>> {
    let count = b.get(80..84).map_or(0, |c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize);
    if count > 0 && b.len() == 84 + count * 50 {
        if count > MAX_FACES {
            bail!("the model has too many faces to draw");
        }
        let f = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let v = |c: &[u8]| [f(&c[0..]), f(&c[4..]), f(&c[8..])];
        return Ok(b[84..].as_chunks::<50>().0.iter().map(|t| [v(&t[12..]), v(&t[24..]), v(&t[36..])]).collect());
    }
    let (mut faces, mut corners) = (Vec::new(), Vec::new());
    for line in String::from_utf8_lossy(b).lines() {
        let mut w = line.split_whitespace();
        if w.next() == Some("vertex") {
            corners.push([number(w.next())?, number(w.next())?, number(w.next())?]);
            if corners.len() == 3 {
                fan(&corners, &[0, 1, 2], &mut faces)?;
                corners.clear();
            }
        }
    }
    Ok(faces)
}

fn obj(s: &str) -> Result<Vec<[V; 3]>> {
    let (mut points, mut faces) = (Vec::new(), Vec::new());
    for line in s.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("v") => points.push([number(w.next())?, number(w.next())?, number(w.next())?]),
            Some("f") => {
                let corner = |c: &str| -> Result<usize> {
                    let i: i64 = c.split('/').next().unwrap_or("").parse().context("a face is damaged")?;
                    Ok(if i < 0 { points.len() as i64 + i } else { i - 1 } as usize)
                };
                fan(&points, &w.map(corner).collect::<Result<Vec<_>>>()?, &mut faces)?;
            }
            _ => {}
        }
    }
    Ok(faces)
}

fn off(s: &str) -> Result<Vec<[V; 3]>> {
    let mut lines = s.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty());
    let first = lines.next().context("it is empty")?;
    let counts = first.strip_prefix("OFF").context("it is not an OFF model")?.trim();
    let counts = if counts.is_empty() { lines.next().unwrap_or("") } else { counts };
    let mut n = counts.split_whitespace().map(|c| c.parse::<usize>().unwrap_or(0));
    let (points, count) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    indexed(&mut lines, points, count, 0)
}

fn indexed<'a>(lines: &mut impl Iterator<Item = &'a str>, points: usize, count: usize, x: usize) -> Result<Vec<[V; 3]>> {
    let (mut all, mut faces) = (Vec::new(), Vec::new());
    for line in lines.by_ref().take(points) {
        let mut w = line.split_whitespace().skip(x);
        all.push([number(w.next())?, number(w.next())?, number(w.next())?]);
    }
    for line in lines.take(count) {
        let mut w = line.split_whitespace().map(|c| c.parse::<usize>().context("a face is damaged"));
        let n = w.next().context("a face is damaged")??;
        fan(&all, &w.take(n).collect::<Result<Vec<_>>>()?, &mut faces)?;
    }
    Ok(faces)
}

fn ply(b: &[u8]) -> Result<Vec<[V; 3]>> {
    let mark = b"end_header";
    let end = b.windows(mark.len()).position(|w| w == mark).context("its header is damaged")?;
    let start = end + b[end..].iter().position(|c| *c == b'\n').context("its header is damaged")? + 1;
    let head = String::from_utf8_lossy(&b[..end]).into_owned();
    let (mut points, mut count, mut current) = (0, 0, "");
    let mut fields: Vec<(&str, &str)> = Vec::new();
    let mut list = ("uchar", "int");
    let mut format = "";
    for line in head.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[..] {
            ["format", f, ..] => format = f,
            ["element", name, n] => {
                current = name;
                match name {
                    "vertex" => points = n.parse()?,
                    "face" => count = n.parse()?,
                    _ => {}
                }
            }
            ["property", "list", a, b, _] if current == "face" => list = (a, b),
            ["property", kind, name] if current == "vertex" => fields.push((kind, name)),
            _ => {}
        }
    }
    let x = fields.iter().position(|f| f.1 == "x").context("it has no points")?;
    if format == "ascii" {
        let body = String::from_utf8_lossy(&b[start..]);
        return indexed(&mut body.lines(), points, count, x);
    }
    if format != "binary_little_endian" {
        bail!("this kind of PLY model is not supported");
    }
    let width = |k: &str| match k {
        "char" | "uchar" | "int8" | "uint8" => 1,
        "short" | "ushort" | "int16" | "uint16" => 2,
        "double" | "float64" => 8,
        _ => 4,
    };
    if width(fields[x].0) != 4 {
        bail!("this kind of PLY model is not supported");
    }
    let row: usize = fields.iter().map(|f| width(f.0)).sum();
    let skip: usize = fields[..x].iter().map(|f| width(f.0)).sum();
    let need = points.checked_mul(row).context("its header is damaged")?;
    let body = &b[start..];
    let vertices = body.get(..need).context("it is cut short")?;
    let f = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    let mut all = Vec::with_capacity(points);
    for r in vertices.chunks_exact(row) {
        let p = r.get(skip..skip + 12).context("its header is damaged")?;
        all.push([f(p), f(&p[4..]), f(&p[8..])]);
    }
    let mut rest = &body[need..];
    let mut take = |k: &str| -> Result<usize> {
        let n = width(k);
        let v = rest.get(..n).context("it is cut short")?;
        rest = &rest[n..];
        Ok(v.iter().rev().fold(0, |a, c| (a << 8) | *c as usize))
    };
    let mut faces = Vec::new();
    for _ in 0..count {
        let n = take(list.0)?;
        if n > 1000 {
            bail!("a face is damaged");
        }
        let corners = (0..n).map(|_| take(list.1)).collect::<Result<Vec<_>>>()?;
        fan(&all, &corners, &mut faces)?;
    }
    Ok(faces)
}

impl Mesh {
    pub fn faces(&self) -> usize {
        self.faces.len()
    }

    /// Turned by `yaw` and `pitch`, lit from the viewer.
    pub fn draw(&self, w: usize, h: usize, yaw: f32, pitch: f32, zoom: f32, colour: Color32) -> ColorImage {
        let mut image = ColorImage::new([w, h], Color32::TRANSPARENT);
        let mut depth = vec![f32::MIN; w * h];
        let (sy, cy, sp, cp) = (yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos());
        // models stand on z; the screen's up is y
        let turn = |p: V| {
            let (x, y) = (p[0] * cy - p[1] * sy, p[0] * sy + p[1] * cy);
            [x, p[2] * cp - y * sp, -(y * cp + p[2] * sp)]
        };
        let scale = w.min(h) as f32 * 0.46 * zoom;
        let (mx, my) = (w as f32 / 2.0, h as f32 / 2.0);
        for face in &self.faces {
            let t = face.map(turn);
            let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len == 0.0 {
                continue;
            }
            // either side may face the viewer: many files get the order wrong
            let light = ((n[2].abs() * 0.8 + n[1].abs() * 0.25) / len).min(1.0) * 0.8 + 0.2;
            let c = Color32::from_rgb(
                (colour.r() as f32 * light) as u8,
                (colour.g() as f32 * light) as u8,
                (colour.b() as f32 * light) as u8,
            );
            let p = t.map(|v| [mx + v[0] * scale, my - v[1] * scale, v[2]]);
            let span = |i: usize, max: usize| {
                let low = p.iter().map(|v| v[i]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
                let high = p.iter().map(|v| v[i]).fold(f32::MIN, f32::max).ceil().clamp(0.0, max as f32) as usize;
                low..high
            };
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            if area == 0.0 {
                continue;
            }
            for y in span(1, h) {
                for x in span(0, w) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let edge = |a: [f32; 3], b: [f32; 3]| ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / area;
                    let (a, b, g) = (edge(p[1], p[2]), edge(p[2], p[0]), edge(p[0], p[1]));
                    if a < 0.0 || b < 0.0 || g < 0.0 {
                        continue;
                    }
                    let z = a * p[0][2] + b * p[1][2] + g * p[2][2];
                    let i = y * w + x;
                    if z > depth[i] {
                        depth[i] = z;
                        image.pixels[i] = c;
                    }
                }
            }
        }
        image
    }
}
