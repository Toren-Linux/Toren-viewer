//! Small pictures of files, made beside the window for the grid.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{ColorImage, Context};

use crate::{doc, pages, picture};

pub const SIDE: u32 = 360;
/// Larger files are shown by their icon.
const MOST: u64 = 80 << 20;

#[derive(Default)]
struct Wanted {
    list: Vec<PathBuf>,
    now: HashSet<PathBuf>,
    over: bool,
}

pub struct Thumbs {
    wanted: Arc<(Mutex<Wanted>, Condvar)>,
    pub ready: Receiver<(PathBuf, Option<ColorImage>)>,
}

pub fn handles(path: &Path) -> bool {
    let ext = doc::extension(path);
    picture::handles(&ext) || ext == "pdf"
}

fn make(path: &Path) -> Option<ColorImage> {
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    match doc::extension(path).as_str() {
        "pdf" => pages::cover(path, SIDE as f32),
        ext => picture::small(path, ext, SIDE).ok(),
    }
}

impl Thumbs {
    pub fn new(ctx: &Context) -> Self {
        let wanted: Arc<(Mutex<Wanted>, Condvar)> = Arc::default();
        let (send, ready) = channel();
        let count = std::thread::available_parallelism().map_or(1, |n| n.get() / 4).clamp(1, 3);
        for _ in 0..count {
            let (wanted, send, ctx) = (wanted.clone(), send.clone(), ctx.clone());
            std::thread::spawn(move || work(&wanted, &send, &ctx));
        }
        Self { wanted, ready }
    }

    /// What is on screen and not made yet, in place of what was wanted before.
    pub fn want(&self, mut list: Vec<PathBuf>) {
        let (wanted, bell) = &*self.wanted;
        let Ok(mut w) = wanted.lock() else { return };
        list.retain(|p| !w.now.contains(p));
        // the workers take from the end
        list.reverse();
        w.list = list;
        bell.notify_all();
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        if let Ok(mut w) = self.wanted.0.lock() {
            w.over = true;
        }
        self.wanted.1.notify_all();
    }
}

fn work(wanted: &(Mutex<Wanted>, Condvar), send: &Sender<(PathBuf, Option<ColorImage>)>, ctx: &Context) {
    loop {
        let path = {
            let Ok(mut w) = wanted.0.lock() else { return };
            loop {
                if w.over {
                    return;
                }
                if let Some(p) = w.list.pop() {
                    w.now.insert(p.clone());
                    break p;
                }
                w = match wanted.1.wait(w) {
                    Ok(w) => w,
                    Err(_) => return,
                };
            }
        };
        let image = std::panic::catch_unwind(|| make(&path)).ok().flatten();
        // sent before it may be asked for again
        if send.send((path.clone(), image)).is_err() {
            return;
        }
        if let Ok(mut w) = wanted.0.lock() {
            w.now.remove(&path);
        }
        ctx.request_repaint();
    }
}
