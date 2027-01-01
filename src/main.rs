//! Toren Viewer: opens almost any file in one window.

mod app;
mod apps;
mod archive;
mod awake;
mod doc;
mod files;
mod html;
mod markdown;
mod marks;
mod media;
mod mesh;
mod ocr;
mod office;
mod pages;
mod picture;
mod places;
mod player;
mod sound;
mod table;
mod text;
mod theme;
mod thumbs;

use std::path::PathBuf;

use eframe::egui;

const USAGE: &str = "Usage: toren-viewer [--play] FILE\n\n  --play      start a video or sound at once\n  --version   print the version\n  --help      print this\n\nKeys: arrows next/previous file, Space or Esc close, + - 0 zoom, F fullscreen,\nR rotate, S slideshow, I details, B files, Ctrl+F find, U source,\nEnter open in another app, G small pictures, T read the words in a picture,\nM mark and sign a PDF, C crop, Ctrl+P print,\nCtrl+E extract an archive, F2 rename, Delete move to the trash.\nVideo and sound: Space play or pause, left/right 5 seconds, up/down volume, M mute.\nCtrl+left/right always changes the file.";

fn main() -> eframe::Result<()> {
    let mut path = None;
    let mut play = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("toren-viewer {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            // read a file without a window: which reader took it, for tests and bug reports
            Some("--play") => play = true,
            Some("--check") => {}
            _ => path = Some(PathBuf::from(arg)),
        }
    }
    let path = path.map(|p| std::path::absolute(&p).unwrap_or(p));
    if std::env::args_os().any(|a| a == "--check") {
        let Some(path) = path else {
            eprintln!("{USAGE}");
            std::process::exit(2);
        };
        let loaded = doc::load(&path);
        let mut summary = loaded.summary();
        if let doc::Doc::Pages(p) = &loaded.doc {
            p.request(0, 1.0, false, &egui::Context::default());
            let drawn = p.ready.recv().ok().and_then(|r| r.what);
            summary += &drawn.map_or("; not drawn".into(), |i| format!("; first page {}x{}", i.size[0], i.size[1]));
            if let Some(words) = &p.words {
                words.request(0, &egui::Context::default());
                let words = words.ready.recv().ok().and_then(|r| r.what).unwrap_or_default();
                summary += &format!("; words: {}", pages::plain(&words.letters).replace('\n', " "));
                let links = words.links.iter().map(|(_, l)| l.to_string()).collect::<Vec<_>>();
                if !links.is_empty() {
                    summary += &format!("; links: {}", links.join(", "));
                }
            }
            let contents = p.contents.iter().map(|c| format!("{}{} p{}", "-".repeat(c.depth), c.title, c.page + 1));
            summary += &format!("; contents: {}", contents.collect::<Vec<_>>().join(", "));
        }
        println!("{}\t{summary}", loaded.doc.kind());
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Toren Viewer")
            .with_app_id("org.toren.viewer")
            .with_inner_size([1040.0, 760.0])
            .with_min_inner_size([420.0, 320.0]),
        // With vsync on, a hidden window waits inside a draw for a frame that the
        // desktop sends only to visible ones. Until then it answers nothing, and the
        // desktop reports it as not responding. `update` keeps the frame rate down.
        vsync: false,
        ..Default::default()
    };
    eframe::run_native(
        "Toren Viewer",
        options,
        Box::new(move |cc| Ok(Box::new(app::Viewer::new(cc, path, play)))),
    )
}
