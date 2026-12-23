//! PDF files and comics: pages drawn one at a time, when they come into view.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::{Result, anyhow, bail};
use eframe::egui::{ColorImage, Context};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::ImageReader;

use crate::doc::{self, Doc, Loaded};
use crate::{office, picture};

pub struct Pages {
    /// Width and height of each page, in points.
    pub sizes: Vec<[f32; 2]>,
    ask: Sender<(usize, f32, Context)>,
    pub ready: Receiver<(usize, f32, Option<ColorImage>)>,
}

impl Pages {
    pub fn request(&self, page: usize, scale: f32, ctx: &Context) {
        let _ = self.ask.send((page, scale, ctx.clone()));
    }
}

type Asked = Receiver<(usize, f32, Context)>;
type Ready = Sender<(usize, f32, Option<ColorImage>)>;

/// Answers the newest request first: the pages scrolled past can wait.
fn serve(ask: Asked, ready: Ready, mut draw: impl FnMut(usize, f32) -> Option<ColorImage>) {
    let mut waiting = Vec::new();
    loop {
        if waiting.is_empty() {
            match ask.recv() {
                Ok(a) => waiting.push(a),
                Err(_) => return,
            }
        }
        waiting.extend(ask.try_iter());
        let Some((page, scale, ctx)) = waiting.pop() else { continue };
        // a damaged page must not end the pages after it
        let image = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(page, scale))).ok().flatten();
        if ready.send((page, scale, image)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

pub fn pdf(path: &Path) -> Result<Loaded> {
    let data = Arc::new(doc::read(path)?);
    let pdf = Pdf::new(data).map_err(|e| match e {
        LoadPdfError::Decryption(_) => anyhow!("this PDF is protected with a password"),
        _ => anyhow!("the PDF is damaged"),
    })?;
    let sizes: Vec<[f32; 2]> = pdf.pages().iter().map(|p| <[f32; 2]>::from(p.render_dimensions())).collect();
    if sizes.is_empty() {
        bail!("the PDF has no pages");
    }
    let count = sizes.len();
    let (ask, asked) = channel();
    let (done, ready) = channel();
    std::thread::spawn(move || {
        let cache = RenderCache::new();
        let settings = InterpreterSettings::default();
        serve(asked, done, |i, scale| {
            let page = pdf.pages().get(i)?;
            let (w, h) = page.render_dimensions();
            // the picture's sides are 16-bit
            let scale = scale.min(8000.0 / w.max(h)).max(0.05);
            let look = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
            let map = render(page, &cache, &settings, &RenderSettings::default(), &look);
            let size = [map.width() as usize, map.height() as usize];
            Some(ColorImage::from_rgba_premultiplied(size, map.data_as_u8_slice()))
        });
    });
    Ok(Loaded::new(Doc::Pages(Pages { sizes, ask, ready })).fact("Pages", count))
}

pub fn comic(path: &Path) -> Result<Loaded> {
    let mut zip = office::open_zip(path)?;
    let picture = |n: &str| ["jpg", "jpeg", "png", "webp", "gif", "bmp"].contains(&doc::extension(Path::new(n)).as_str());
    let mut names: Vec<String> = zip.file_names().filter_map(|n| Some(n.ok()?.into_owned())).filter(|n| picture(n)).collect();
    names.sort_by_key(|n| office::natural(n));
    let mut sizes = Vec::new();
    names.retain(|n| {
        let size = office::member(&mut zip, n).ok().and_then(|b| {
            ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok()
        });
        // shown about as wide as a printed page
        sizes.extend(size.map(|(w, h)| [700.0, 700.0 * h as f32 / w.max(1) as f32]));
        size.is_some()
    });
    if names.is_empty() {
        bail!("the comic has no pictures");
    }
    let count = names.len();
    let (ask, asked) = channel();
    let (done, ready) = channel();
    std::thread::spawn(move || {
        serve(asked, done, |i, _| picture::embedded(&office::member(&mut zip, names.get(i)?).ok()?, ""));
    });
    Ok(Loaded::new(Doc::Pages(Pages { sizes, ask, ready })).fact("Pages", count))
}
