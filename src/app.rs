//! The window: what is shown, the tools around it, and the keys.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Label, Layout, Margin, Modifiers, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand, pos2, vec2,
};

use crate::awake::Awake;
use crate::doc::{self, Block, Doc, Loaded, Spans, human};
use crate::text::Text;
use crate::theme::{self, Theme};
use crate::player::Player;
use crate::sound::Spectrum;
use crate::{apps, files, media, office, pages, picture, places};

mod crop;
mod dialogs;
mod grid;
mod marking;
mod pdf;

use dialogs::{Dialog, News};
use marking::Marking;

mod ico {
    pub const LIST: &str = "\u{f114}";
    pub const PREV: &str = "\u{e5cb}";
    pub const NEXT: &str = "\u{e5cc}";
    pub const DOWN: &str = "\u{e5cf}";
    pub const FIND: &str = "\u{e8b6}";
    pub const IN: &str = "\u{e145}";
    pub const OUT: &str = "\u{e15b}";
    pub const FIT: &str = "\u{ea10}";
    pub const TURN: &str = "\u{e41a}";
    pub const INFO: &str = "\u{e88e}";
    pub const OPEN: &str = "\u{e89e}";
    pub const FULL: &str = "\u{e5d0}";
    pub const CODE: &str = "\u{e86f}";
    pub const PLAY: &str = "\u{e037}";
    pub const PAUSE: &str = "\u{e034}";
    pub const SHOW: &str = "\u{e41b}";
    pub const COPY: &str = "\u{e14d}";
    pub const FOLDER: &str = "\u{e2c7}";
    pub const PICTURE: &str = "\u{e3f4}";
    pub const MOVIE: &str = "\u{e02c}";
    pub const MUSIC: &str = "\u{e405}";
    pub const ZIP: &str = "\u{eb2c}";
    pub const TABLE: &str = "\u{e265}";
    pub const PAGES: &str = "\u{e415}";
    pub const TEXT: &str = "\u{e873}";
    pub const FILE: &str = "\u{e24d}";
    pub const LOUD: &str = "\u{e050}";
    pub const MUTE: &str = "\u{e04f}";
    pub const WORDS: &str = "\u{e048}";
    pub const NOTE: &str = "\u{e405}";
    pub const MORE: &str = "\u{e5d4}";
    pub const BACK: &str = "\u{e5c4}";
    pub const CROP: &str = "\u{e3be}";
    pub const SAVE: &str = "\u{e161}";
    pub const TRASH: &str = "\u{e872}";
    pub const RENAME: &str = "\u{e3c9}";
    pub const WALLPAPER: &str = "\u{e1bc}";
    pub const PRINT: &str = "\u{e8ad}";
    pub const EXTRACT: &str = "\u{e169}";
    pub const GRID: &str = "\u{e9b0}";
    pub const SCAN: &str = "\u{e5fa}";
    pub const HIGHLIGHT: &str = "\u{e6d1}";
    pub const PEN: &str = "\u{e746}";
    pub const NOTES: &str = "\u{e262}";
    pub const SIGN: &str = "\u{f82e}";
    pub const UNDO: &str = "\u{e166}";
    pub const LOCK: &str = "\u{e897}";
}

/// How many bars move with the sound.
const BARS: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollKind {
    None,
    Pages,
    Text,
    Rich,
    Table(usize),
    Listing,
    Bytes,
}

/// What the panel at the side shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Files,
    Previews,
    Contents,
}

/// The archive a shown file came from, as it was left.
struct Back {
    path: PathBuf,
    closed: HashSet<usize>,
    scroll: f32,
    /// Holds the unpacked file, and removes it when dropped.
    dir: TempDir,
}

/// What the user did to the current file's view.
struct View {
    /// 0 fits the window.
    zoom: f32,
    pan: Vec2,
    turns: u8,
    textures: HashMap<usize, TextureHandle>,
    /// Pages: the scale each texture was drawn at, and the ones on their way.
    scales: HashMap<usize, f32>,
    asked: HashMap<usize, f32>,
    page: usize,
    heights: Vec<f32>,
    width: f32,
    source: bool,
    sheet: usize,
    /// Bring the chosen sheet's name into view.
    sheet_moved: bool,
    cell: Option<(usize, usize)>,
    closed: HashSet<usize>,
    frame: usize,
    since: Instant,
    paused: bool,
    look: (f32, f32),
    drawn: (f32, f32, f32, usize, usize),
    find: Option<String>,
    focus_find: bool,
    hits: Vec<usize>,
    hit: usize,
    go: Option<usize>,
    /// Last scroll offset, scale and viewport, so zooming keeps the middle still.
    scroll: Vec2,
    scroll_scale: f32,
    scroll_view: Vec2,
    scroll_kind: ScrollKind,
    /// Rich view: the block in the middle and the part of it, plus frames left to refine after zooming.
    rich_anchor: Option<(usize, f32)>,
    rich_fix: u8,
    wave: Vec<f32>,
    spectrum: Option<Spectrum>,
    bars: Vec<f32>,
    /// Pages: the words read so far, the found ones and the chosen ones.
    words: HashMap<usize, Vec<pages::Letter>>,
    words_asked: HashSet<usize>,
    found: Vec<(usize, usize, usize)>,
    pick: Option<[(usize, usize); 2]>,
    links: HashMap<usize, Vec<(Rect, pages::Link)>>,
    /// Read the pages that are only pictures; the ones asked for, and done.
    scan: bool,
    scans_asked: HashSet<usize>,
    scanned: HashSet<usize>,
    /// A picture's words were read, and a drag chooses them.
    reading: bool,
    marking: Option<Marking>,
    /// Not saved yet.
    marks: Vec<crate::marks::Mark>,
    copy_all: bool,
    /// Go to a page, and to these points on it.
    jump: Option<(usize, f32)>,
    /// The page at the top of the window, and the part of it above.
    place: f64,
    previews: HashMap<usize, TextureHandle>,
    previews_asked: HashSet<usize>,
    preview: Option<usize>,
    preview_held: bool,
    headings: Vec<(usize, String, usize)>,
    password: String,
    focus_password: bool,
    /// Listing: where it was before a file in it was opened.
    start: Option<f32>,
    /// Seconds a video continues at.
    resume: Option<f64>,
    /// The part of the picture to keep, in fractions of it.
    crop: Option<Rect>,
    grab: Option<[bool; 4]>,
}

impl View {
    fn new() -> Self {
        Self {
            zoom: 0.0,
            pan: Vec2::ZERO,
            turns: 0,
            textures: HashMap::new(),
            scales: HashMap::new(),
            asked: HashMap::new(),
            page: 0,
            heights: Vec::new(),
            width: 0.0,
            source: false,
            sheet: 0,
            sheet_moved: false,
            cell: None,
            closed: HashSet::new(),
            frame: 0,
            since: Instant::now(),
            paused: false,
            look: (0.6, 0.45),
            drawn: (0.0, 0.0, 0.0, 0, 0),
            find: None,
            focus_find: false,
            hits: Vec::new(),
            hit: 0,
            go: None,
            scroll: Vec2::ZERO,
            scroll_scale: 0.0,
            scroll_view: Vec2::ZERO,
            scroll_kind: ScrollKind::None,
            rich_anchor: None,
            rich_fix: 0,
            wave: Vec::new(),
            spectrum: None,
            bars: vec![0.0; BARS],
            words: HashMap::new(),
            words_asked: HashSet::new(),
            found: Vec::new(),
            pick: None,
            links: HashMap::new(),
            scan: false,
            scans_asked: HashSet::new(),
            scanned: HashSet::new(),
            reading: false,
            marking: None,
            marks: Vec::new(),
            copy_all: false,
            jump: None,
            place: 0.0,
            previews: HashMap::new(),
            previews_asked: HashSet::new(),
            preview: None,
            preview_held: false,
            headings: Vec::new(),
            password: String::new(),
            focus_password: true,
            start: None,
            resume: None,
            crop: None,
            grab: None,
        }
    }
}

/// The shortest time between two frames, as there is no vsync to wait for.
const FRAME: Duration = Duration::from_millis(6);
const RICH_TOP: f32 = 22.0;
const RICH_GAP: f32 = 10.0;

pub struct Viewer {
    ctx: egui::Context,
    last_frame: Instant,
    theme: Theme,
    icons: bool,
    path: PathBuf,
    size: u64,
    siblings: Vec<PathBuf>,
    loaded: Option<Loaded>,
    view: View,
    generation: u64,
    started: Instant,
    send: Sender<(u64, PathBuf, Loaded)>,
    receive: Receiver<(u64, PathBuf, Loaded)>,
    notice_send: Sender<News>,
    notice_receive: Receiver<News>,
    dialog: Option<Dialog>,
    /// What is being done in the background.
    busy: Option<String>,
    back: Vec<Back>,
    side: Side,
    can_wallpaper: bool,
    can_read: bool,
    /// Folders are shown as small pictures.
    grid: bool,
    /// The file the grid was opened from.
    grid_from: Option<PathBuf>,
    thumbs: Option<crate::thumbs::Thumbs>,
    small: HashMap<PathBuf, Option<TextureHandle>>,
    /// The next picture, read before it is asked for.
    ahead: Option<(PathBuf, Loaded)>,
    list: bool,
    info: bool,
    full: bool,
    show: Option<Instant>,
    text_size: f32,
    message: Option<(String, Instant)>,
    player: Option<Player>,
    awake: Awake,
    /// Play the first file at once.
    play: bool,
}

enum Act {
    Open(PathBuf),
    Step(isize),
    Zoom(f32),
    Fit,
    Turn,
    Find,
    Default,
    Folder,
    /// Play from here, or play and pause.
    Play(Option<f64>),
    CopyPath,
    CopyContent,
    Full,
    /// Open a file of the archive.
    Member(usize),
    Back,
    Unlock,
    Extract,
    Rename,
    Trash,
    Wallpaper,
    Print,
    Crop,
    SaveCopy,
    /// Open or close the tools that mark a PDF.
    Mark,
    /// Close them and drop the marks.
    Unmark,
    Undo,
    ReadWords,
    Grid,
}

impl Viewer {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>, play: bool) -> Self {
        theme::fonts(&cc.egui_ctx);
        let theme = Theme::read();
        theme.apply(&cc.egui_ctx);
        let (send, receive) = channel();
        let (notice_send, notice_receive) = channel();
        let mut me = Self {
            ctx: cc.egui_ctx.clone(),
            last_frame: Instant::now(),
            theme,
            icons: theme::has_icons(),
            path: PathBuf::new(),
            size: 0,
            siblings: Vec::new(),
            loaded: None,
            view: View::new(),
            generation: 0,
            started: Instant::now(),
            send,
            receive,
            notice_send,
            notice_receive,
            dialog: None,
            busy: None,
            back: Vec::new(),
            side: Side::Files,
            can_wallpaper: files::installed("toren-wallpaper"),
            can_read: crate::ocr::installed(),
            grid: false,
            grid_from: None,
            thumbs: None,
            small: HashMap::new(),
            ahead: None,
            list: false,
            info: false,
            full: false,
            show: None,
            text_size: 14.0,
            message: None,
            player: None,
            awake: Awake::default(),
            play,
        };
        let start = path.or_else(dirs::home_dir).unwrap_or_else(|| "/".into());
        me.open(&cc.egui_ctx, start);
        me
    }

    fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.remember();
        self.dialog = None;
        while self.back.last().is_some_and(|b| !path.starts_with(b.dir.path())) {
            self.back.pop();
        }
        if self.path.parent() != path.parent() || self.siblings.is_empty() {
            self.siblings = siblings(&path);
        }
        self.size = std::fs::metadata(&path).map_or(0, |m| m.len());
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        ctx.send_viewport_cmd(ViewportCommand::Title(name));
        if let Some(p) = &mut self.player {
            p.stop();
        }
        self.awake.set(false);
        self.path = path;
        self.generation += 1;
        self.started = Instant::now();
        self.view = View::new();
        self.loaded = None;
        if self.ahead.as_ref().is_some_and(|a| a.0 == self.path) {
            self.loaded = self.ahead.take().map(|a| a.1);
            self.look_ahead(ctx);
            return;
        }
        self.ahead = None;
        self.read(ctx, self.path.clone());
    }

    fn read(&self, ctx: &egui::Context, path: PathBuf) {
        let (send, ctx, generation) = (self.send.clone(), ctx.clone(), self.generation);
        std::thread::spawn(move || {
            let loaded = doc::load(&path);
            let _ = send.send((generation, path, loaded));
            ctx.request_repaint();
        });
    }

    /// Writes down where a long document or video is left.
    fn remember(&self) {
        let Some(loaded) = self.loaded.as_ref().filter(|_| self.back.is_empty()) else { return };
        let at = match &loaded.doc {
            Doc::Pages(_) if self.view.scroll_kind == ScrollKind::Pages && self.view.jump.is_none() => {
                Some(self.view.place).filter(|p| *p >= 0.5)
            }
            Doc::Rich { .. } if self.view.scroll_kind == ScrollKind::Rich && !self.view.source => {
                let far = self.view.scroll.y > self.view.scroll_view.y * 2.0;
                self.view.rich_anchor.filter(|_| far).map(|a| a.0 as f64)
            }
            Doc::Media(m) if m.video || m.seconds >= 600.0 => match self.player.as_ref().filter(|p| p.on) {
                Some(p) => Some(p.now()).filter(|s| p.length >= 300.0 && (30.0..p.length * 0.95).contains(s)),
                None => return,
            },
            _ => return,
        };
        places::set(&self.path, at);
    }

    /// Goes on where the file was left.
    fn resume(&mut self) {
        let Some(loaded) = self.loaded.as_ref() else { return };
        self.view.headings = Self::headings(&loaded.doc);
        if !self.back.is_empty() {
            return;
        }
        let words = match (&loaded.doc, places::get(&self.path)) {
            (Doc::Pages(p), Some(at)) => {
                let page = (at as usize).min(p.sizes.len() - 1);
                self.view.jump = Some((page, at.fract() as f32 * p.sizes[page][1]));
                format!("Back at page {}", page + 1)
            }
            (Doc::Rich { blocks, .. }, Some(at)) if (at as usize) < blocks.len() => {
                self.view.go = Some(at as usize);
                "Back where you stopped reading".into()
            }
            (Doc::Media(m), Some(at)) if at < m.seconds => {
                self.view.resume = Some(at);
                format!("Goes on at {}", media::clock(at))
            }
            _ => return,
        };
        self.say(words);
    }

    fn look_ahead(&mut self, ctx: &egui::Context) {
        if !matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Picture(_))) {
            return;
        }
        if let Some(next) = self.neighbour(1).filter(|n| picture::handles(&doc::extension(n)))
            && std::fs::metadata(&next).is_ok_and(|m| m.len() < 40 << 20)
        {
            self.read(ctx, next);
        }
    }

    fn neighbour(&self, step: isize) -> Option<PathBuf> {
        let count = self.siblings.len() as isize;
        let at = self.siblings.iter().position(|p| *p == self.path)? as isize;
        (count > 1).then(|| self.siblings[(at + step).rem_euclid(count) as usize].clone())
    }

    fn say(&mut self, words: impl Into<String>) {
        self.message = Some((words.into(), Instant::now()));
    }

    fn act(&mut self, ctx: &egui::Context, act: Act) {
        if !self.view.marks.is_empty() && matches!(act, Act::Open(_) | Act::Step(_) | Act::Back | Act::Grid) {
            self.dialog = Some(Dialog::Leave(Some(Box::new(act))));
            return;
        }
        match act {
            Act::Open(p) => self.open(ctx, p),
            Act::Step(n) => {
                if let Some(p) = self.neighbour(n) {
                    self.open(ctx, p);
                }
            }
            Act::Zoom(by) => match self.loaded.as_ref().map(|l| &l.doc) {
                Some(Doc::Picture(_) | Doc::Pages(_) | Doc::Mesh(_)) => {
                    let now = if self.view.zoom == 0.0 { self.view.width.max(0.01) } else { self.view.zoom };
                    self.view.zoom = (now * by).clamp(0.02, 40.0);
                }
                _ => {
                    self.text_size = (self.text_size * by).clamp(8.0, 40.0);
                    self.view.heights.clear();
                }
            },
            Act::Fit => {
                (self.view.zoom, self.view.pan) = (0.0, Vec2::ZERO);
                self.text_size = 14.0;
                self.view.heights.clear();
            }
            Act::Turn => {
                self.view.turns = (self.view.turns + 1) % 4;
                if self.view.reading {
                    self.end_reading();
                }
                // the frame turns with the picture
                let turned = |r: Rect| Rect::from_min_max(pos2(1.0 - r.max.y, r.min.x), pos2(1.0 - r.min.y, r.max.x));
                self.view.crop = self.view.crop.map(turned);
            }
            Act::Find => {
                self.view.find.get_or_insert_default();
                self.view.focus_find = true;
            }
            Act::Default => self.open_other(ctx),
            Act::Folder => {
                if let Some(folder) = self.path.parent().map(Path::to_path_buf) {
                    self.start("xdg-open", &folder);
                }
            }
            Act::Play(from) => self.play(ctx, from),
            Act::CopyPath => {
                ctx.copy_text(self.path.to_string_lossy().into_owned());
                self.say("Path copied");
            }
            Act::CopyContent => self.copy(ctx),
            Act::Full => {
                self.full = !self.full;
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.full));
            }
            Act::Member(i) => self.member(ctx, i),
            Act::Back => self.go_back(ctx),
            Act::Unlock => {
                let password = std::mem::take(&mut self.view.password);
                self.generation += 1;
                self.started = Instant::now();
                self.loaded = None;
                self.view.focus_password = true;
                let (send, ctx, generation, path) = (self.send.clone(), ctx.clone(), self.generation, self.path.clone());
                std::thread::spawn(move || {
                    let loaded = doc::unlock(&path, &password);
                    let _ = send.send((generation, path, loaded));
                    ctx.request_repaint();
                });
            }
            other => self.file_act(ctx, other),
        }
    }

    fn play(&mut self, ctx: &egui::Context, from: Option<f64>) {
        let Some(Doc::Media(m)) = self.loaded.as_ref().map(|l| &l.doc) else { return };
        let (video, seconds) = (m.video, m.seconds);
        if self.player.is_none() {
            match Player::new(ctx) {
                Ok(p) => self.player = Some(p),
                Err(e) => return self.say(format!("{e:#}")),
            }
        }
        let Some(p) = &mut self.player else { return };
        match from {
            _ if !p.on => {
                p.length = seconds;
                p.play(&self.path, from.or(self.view.resume.take()).unwrap_or(0.0), video);
            }
            Some(to) => p.seek(to),
            None => p.toggle(),
        }
    }

    fn open_other(&self, ctx: &egui::Context) {
        let (path, send, ctx) = (self.path.clone(), self.notice_send.clone(), ctx.clone());
        // only plain-text documents and source-backed formats fall back to text/plain
        let is_text = matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Text(_) | Doc::Rich { source: Some(_), .. }));
        std::thread::spawn(move || {
            if let Err(words) = apps::open_other(&path, is_text) {
                let _ = send.send(News::Say(words));
                ctx.request_repaint();
            }
        });
    }

    /// With an absolute path or an address, which cannot be taken for an option.
    fn start(&mut self, program: &str, path: impl AsRef<OsStr>) {
        let child = Command::new(program).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        match child {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(_) => self.say(format!("{program} is not installed")),
        }
    }

    fn copy(&mut self, ctx: &egui::Context) {
        if let Some(words) = self.picked_words() {
            ctx.copy_text(words);
            return self.say("Copied");
        }
        if let Some(loaded) = self.loaded.take_if(|l| matches!(&l.doc, Doc::Pages(p) if p.words.is_some())) {
            if let Doc::Pages(p) = &loaded.doc {
                self.all_words(ctx, p);
            }
            self.view.copy_all = true;
            self.loaded = Some(loaded);
            return self.say("Copying the words…");
        }
        let words = match self.loaded.as_ref().map(|l| &l.doc) {
            Some(Doc::Picture(p)) if !p.ink => {
                ctx.copy_image(p.frames[self.view.frame.min(p.frames.len() - 1)].0.clone());
                self.say("Picture copied");
                return;
            }
            Some(Doc::Text(t)) => (0..t.lines.len()).map(|i| t.line(i)).collect::<Vec<_>>().join("\n"),
            Some(Doc::Rich { blocks, .. }) => blocks.iter().map(words_of).collect::<Vec<_>>().join("\n\n"),
            Some(Doc::Tables(s)) => match (self.view.cell, s.get(self.view.sheet)) {
                (Some((r, c)), Some(s)) => s.rows.get(r).and_then(|r| r.get(c)).cloned().unwrap_or_default(),
                (_, Some(s)) => s.rows.iter().map(|r| r.join("\t")).collect::<Vec<_>>().join("\n"),
                _ => return,
            },
            Some(Doc::Listing(l)) => l.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join("\n"),
            _ => return self.act(ctx, Act::CopyPath),
        };
        ctx.copy_text(words);
        self.say("Copied");
    }

    fn keys(&mut self, ctx: &egui::Context) {
        // a question is answered first
        if self.dialog.is_some() {
            return;
        }
        if ctx.wants_keyboard_input() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.end_find();
            }
            return;
        }
        let hit = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        let none = Modifiers::NONE;
        let command = Modifiers::COMMAND;
        if self.view.pick.is_some() && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.act(ctx, Act::CopyContent);
        }
        if self.view.crop.is_some() {
            if hit(none, Key::Escape) {
                self.view.crop = None;
            }
            if hit(none, Key::Enter) {
                self.act(ctx, Act::SaveCopy);
            }
        }
        for (m, key, act) in [
            (command, Key::P, Act::Print),
            (command, Key::S, Act::SaveCopy),
            (command, Key::E, Act::Extract),
            (none, Key::F2, Act::Rename),
            (none, Key::Delete, Act::Trash),
            (none, Key::C, Act::Crop),
            (none, Key::G, Act::Grid),
            (none, Key::T, Act::ReadWords),
            (command, Key::Z, Act::Undo),
            (none, Key::Backspace, if self.back.is_empty() && self.grid && self.path.is_file() { Act::Grid } else { Act::Back }),
        ] {
            if hit(m, key) {
                self.act(ctx, act);
            }
        }
        if hit(command, Key::F) || hit(none, Key::Slash) {
            self.act(ctx, Act::Find);
        }
        if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::C) {
            self.act(ctx, Act::CopyPath);
        }
        // selected words are copied by egui itself; this is for the whole file
        if hit(command, Key::K) {
            self.act(ctx, Act::CopyContent);
        }
        if hit(command, Key::W) || hit(command, Key::Q) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if hit(none, Key::Escape) {
            if self.view.find.is_some() {
                self.end_find();
            } else if self.view.reading {
                self.end_reading();
            } else if self.view.marking.is_some() && self.view.marks.is_empty() {
                self.view.marking = None;
            } else if self.full {
                self.act(ctx, Act::Full);
            } else if !self.back.is_empty() {
                self.act(ctx, Act::Back);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        let media = matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Media(_)));
        if !media && hit(none, Key::M) {
            self.act(ctx, Act::Mark);
        }
        if media && (hit(none, Key::Space) || hit(none, Key::P)) {
            self.act(ctx, Act::Play(None));
        }
        if hit(none, Key::Space) || hit(none, Key::Q) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if media && let Some(p) = self.player.as_mut().filter(|p| p.on) {
            for (key, by) in [(Key::ArrowLeft, -5.0), (Key::ArrowRight, 5.0)] {
                if hit(none, key) {
                    p.seek(p.now() + by);
                }
            }
            for (key, by) in [(Key::ArrowUp, 5.0), (Key::ArrowDown, -5.0)] {
                if hit(none, key) {
                    p.set_volume(p.volume + by);
                }
            }
            if hit(none, Key::M) {
                p.set_muted(!p.muted);
            }
        }
        for (key, step) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] {
            if hit(command, key) || hit(none, key) {
                self.act(ctx, Act::Step(step));
            }
        }
        for key in [Key::Plus, Key::Equals] {
            if hit(none, key) || hit(command, key) {
                self.act(ctx, Act::Zoom(1.25));
            }
        }
        if hit(none, Key::Minus) || hit(command, Key::Minus) {
            self.act(ctx, Act::Zoom(0.8));
        }
        if hit(none, Key::Num0) || hit(command, Key::Num0) {
            self.act(ctx, Act::Fit);
        }
        if hit(none, Key::Num1) {
            self.view.zoom = 1.0;
        }
        let sheets = match self.loaded.as_ref().map(|l| &l.doc) {
            Some(Doc::Tables(s)) => s.len(),
            _ => 0,
        };
        for (key, step) in [(Key::PageUp, sheets.saturating_sub(1)), (Key::PageDown, 1)] {
            if sheets > 1 && hit(command, key) {
                self.show_sheet((self.view.sheet + step) % sheets);
            }
        }
        if hit(none, Key::R) {
            self.act(ctx, Act::Turn);
        }
        if hit(none, Key::F) || hit(none, Key::F11) {
            self.act(ctx, Act::Full);
        }
        if hit(none, Key::I) {
            self.info = !self.info;
        }
        if hit(none, Key::B) {
            self.list = !self.list;
        }
        if hit(none, Key::S) {
            self.show = if self.show.is_some() { None } else { Some(Instant::now()) };
        }
        if hit(none, Key::U) {
            self.view.source = !self.view.source;
            self.search();
        }
        if hit(none, Key::P) {
            self.view.paused = !self.view.paused;
        }
        if hit(none, Key::Enter) {
            self.act(ctx, Act::Default);
        }
    }

    fn end_find(&mut self) {
        self.view.find = None;
        self.view.hits.clear();
        self.view.found.clear();
        self.view.hit = 0;
        self.view.go = None;
    }

    fn search(&mut self) {
        let Some(query) = self.view.find.as_ref().map(|q| q.to_lowercase()) else { return };
        self.view.hits.clear();
        self.view.hit = 0;
        self.view.go = None;
        self.view.found.clear();
        if query.is_empty() {
            return;
        }
        if let Some(loaded) = self.loaded.take_if(|l| matches!(l.doc, Doc::Pages(_))) {
            self.find_in_pages(&query);
            self.view.go = self.view.hits.first().copied();
            if let Doc::Pages(p) = &loaded.doc {
                // the last words read are of the pages that were not asked for
                if self.view.words_asked.len() < p.sizes.len() {
                    self.all_words(&self.ctx.clone(), p);
                }
            }
            self.loaded = Some(loaded);
            return;
        }
        let Some(loaded) = &self.loaded else { return };
        let has = |s: &str| s.to_lowercase().contains(&query);
        let in_text = |t: &Text| (0..t.lines.len()).filter(|i| has(&t.line(*i))).collect::<Vec<_>>();
        self.view.hits = match &loaded.doc {
            Doc::Text(t) => in_text(t),
            Doc::Rich { source: Some(t), .. } if self.view.source => in_text(t),
            Doc::Rich { blocks, .. } => (0..blocks.len()).filter(|i| has(&words_of(&blocks[*i]))).collect(),
            Doc::Tables(s) => match s.get(self.view.sheet) {
                Some(s) => (0..s.rows.len()).filter(|i| s.rows[*i].iter().any(|c| has(c))).collect(),
                None => Vec::new(),
            },
            Doc::Listing(l) => (0..l.len()).filter(|i| has(&l[*i].name)).collect(),
            _ => Vec::new(),
        };
        self.view.go = self.view.hits.first().copied();
    }

    fn button(&self, ui: &mut Ui, icon: &str, word: &str, tip: &str, on: bool) -> bool {
        let text = if self.icons { RichText::new(icon).font(theme::icon(19.0)) } else { RichText::new(word) };
        let text = text.color(if on { self.theme.accent } else { self.theme.dim });
        let fill = if on { self.theme.accent.gamma_multiply(0.16) } else { Color32::TRANSPARENT };
        ui.add(egui::Button::new(text).fill(fill).min_size(vec2(32.0, 30.0))).on_hover_text(tip).clicked()
    }

    fn top(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::symmetric(10, 7));
        egui::TopBottomPanel::top("top").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if self.button(ui, ico::LIST, "Files", "Files in this folder  (B)", self.list) {
                    self.list = !self.list;
                }
                if !self.back.is_empty() && self.button(ui, ico::BACK, "Back", "Back to the archive  (Backspace)", false) {
                    acts.push(Act::Back);
                }
                if self.grid && self.own_file() && self.button(ui, ico::GRID, "Grid", "Back to the small pictures  (Backspace)", false) {
                    acts.push(Act::Grid);
                }
                if self.siblings.len() > 1 {
                    if self.button(ui, ico::PREV, "<", "Previous file  (←)", false) {
                        acts.push(Act::Step(-1));
                    }
                    if self.button(ui, ico::NEXT, ">", "Next file  (→)", false) {
                        acts.push(Act::Step(1));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.tools(ui, acts);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned();
                        let mut job = LayoutJob::default();
                        job.append(&name, 0.0, TextFormat::simple(FontId::new(15.0, theme::strong()), self.theme.ink));
                        if let Some(at) = self.siblings.iter().position(|p| *p == self.path).filter(|_| self.siblings.len() > 1) {
                            let count = format!("{} of {}", at + 1, self.siblings.len());
                            job.append(&count, 12.0, TextFormat::simple(FontId::proportional(12.5), self.theme.dim));
                        }
                        ui.add(Label::new(job).truncate().selectable(false)).on_hover_text(self.path.to_string_lossy());
                    });
                });
            });
        });
    }

    fn tools(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        if self.button(ui, ico::FULL, "Full", "Full screen  (F)", self.full) {
            acts.push(Act::Full);
        }
        // a small window keeps the main ones; the rest have keys, or are in the menu
        let narrow = ui.ctx().screen_rect().width() < 620.0;
        self.menu(ui, narrow, acts);
        if self.path.is_dir() && self.button(ui, ico::GRID, "Grid", "Small pictures  (G)", self.grid) {
            acts.push(Act::Grid);
        }
        if self.button(ui, ico::INFO, "Info", "Details  (I)", self.info) {
            self.info = !self.info;
        }
        if !narrow && self.button(ui, ico::OPEN, "Open", "Open in another app  (Enter)", false) {
            acts.push(Act::Default);
        }
        if !narrow && self.button(ui, ico::COPY, "Copy", "Copy all of it  (Ctrl+K)", false) {
            acts.push(Act::CopyContent);
        }
        let Some(loaded) = &self.loaded else { return };
        let (zoomable, find, picture, moving, source) = match &loaded.doc {
            Doc::Picture(p) => (true, false, true, p.frames.len() > 1, false),
            Doc::Pages(p) => (true, p.words.is_some(), false, false, false),
            Doc::Mesh(_) => (true, false, false, false, false),
            Doc::Text(_) => (true, true, false, false, false),
            Doc::Rich { source, .. } => (true, true, false, false, source.is_some()),
            Doc::Tables(_) | Doc::Listing(_) => (true, true, false, false, false),
            Doc::Bytes(_) => (true, false, false, false, false),
            Doc::Media(_) | Doc::Locked { .. } => (false, false, false, false, false),
        };
        if picture {
            if !narrow && self.button(ui, ico::SHOW, "Show", "Slideshow  (S)", self.show.is_some()) {
                self.show = if self.show.is_some() { None } else { Some(Instant::now()) };
            }
            if self.button(ui, ico::TURN, "Turn", "Rotate  (R)", false) {
                acts.push(Act::Turn);
            }
        }
        if moving {
            let icon = if self.view.paused { ico::PLAY } else { ico::PAUSE };
            if self.button(ui, icon, "Pause", "Play or pause  (P)", false) {
                self.view.paused = !self.view.paused;
            }
        }
        if source && self.button(ui, ico::CODE, "Source", "Show the source  (U)", self.view.source) {
            self.view.source = !self.view.source;
            self.search();
        }
        if zoomable && !narrow {
            if self.button(ui, ico::FIT, "Fit", "Reset the size  (0)", false) {
                acts.push(Act::Fit);
            }
            if self.button(ui, ico::IN, "+", "Larger  (+)", false) {
                acts.push(Act::Zoom(1.25));
            }
            if self.button(ui, ico::OUT, "-", "Smaller  (-)", false) {
                acts.push(Act::Zoom(0.8));
            }
        }
        if find && self.button(ui, ico::FIND, "Find", "Find  (Ctrl+F)", self.view.find.is_some()) {
            acts.push(Act::Find);
        }
    }

    fn find_bar(&mut self, ctx: &egui::Context) {
        if self.view.find.is_none() {
            return;
        }
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::symmetric(14, 6));
        egui::TopBottomPanel::top("find").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let mut query = self.view.find.clone().unwrap_or_default();
                let edit = egui::TextEdit::singleline(&mut query).hint_text("Find in this file").desired_width(280.0).margin(vec2(10.0, 6.0));
                let edit = ui.add(edit.background_color(self.theme.raised));
                if std::mem::take(&mut self.view.focus_find) {
                    edit.request_focus();
                }
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if edit.changed() {
                    self.view.find = Some(query);
                    self.search();
                }
                let count = self.view.hits.len();
                let back = ui.input(|i| i.modifiers.shift);
                let mut step = 0isize;
                if count > 1 {
                    if self.button(ui, ico::PREV, "<", "Previous match  (Shift+Enter)", false) {
                        step = -1;
                    }
                    if self.button(ui, ico::NEXT, ">", "Next match  (Enter)", false) {
                        step = 1;
                    }
                }
                if enter {
                    step = if back { -1 } else { 1 };
                    edit.request_focus();
                }
                if let Some((hit, go)) = step_hit(&self.view.hits, self.view.hit, step) {
                    self.view.hit = hit;
                    self.view.go = Some(go);
                }
                let reading = match self.loaded.as_ref().map(|l| &l.doc) {
                    Some(Doc::Pages(p)) => self.view.words.len() < p.sizes.len(),
                    _ => false,
                };
                let said = match (count, self.view.find.as_deref()) {
                    (_, Some("") | None) => String::new(),
                    (0, _) if reading => "Looking…".into(),
                    (0, _) => "No matches".into(),
                    (n, _) => format!("{} of {n}", self.view.hit.min(n - 1) + 1),
                };
                ui.label(RichText::new(said).color(self.theme.dim));
                if !reading && self.view.find.is_some() && self.is_scan() && !self.view.scan && ui.button("Read the words in this scan").clicked() {
                    self.view.scan = true;
                    if !self.can_read {
                        self.view.scan = false;
                        self.say("Install tesseract-ocr to read the words in pictures");
                    }
                }
            });
        });
    }

    fn side_list(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let pages = matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Pages(_)));
        let contents = !self.view.headings.is_empty();
        let side = match self.side {
            Side::Previews if pages => Side::Previews,
            Side::Contents if contents => Side::Contents,
            _ => Side::Files,
        };
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin { left: 8, right: 4, top: 4, bottom: 8 });
        egui::SidePanel::left("files").frame(frame).default_width(250.0).show_separator_line(false).show(ctx, |ui| {
            if pages || contents {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (to, words, has) in [(Side::Files, "Files", true), (Side::Previews, "Pages", pages), (Side::Contents, "Contents", contents)] {
                        let on = side == to;
                        let text = RichText::new(words).size(13.0).color(if on { self.theme.accent } else { self.theme.dim });
                        let fill = if on { self.theme.accent.gamma_multiply(0.16) } else { Color32::TRANSPARENT };
                        if has && ui.add(egui::Button::new(text).fill(fill)).clicked() {
                            self.side = to;
                        }
                    }
                });
                ui.add_space(4.0);
            }
            if side != Side::Files
                && let Some(loaded) = self.loaded.take()
            {
                match &loaded.doc {
                    Doc::Pages(p) if side == Side::Previews => self.previews(ui, p),
                    doc => self.contents(ui, doc),
                }
                self.loaded = Some(loaded);
                return;
            }
            let row = 30.0;
            ScrollArea::vertical().auto_shrink(false).show_rows(ui, row, self.siblings.len(), |ui, range| {
                for i in range {
                    let path = &self.siblings[i];
                    let on = *path == self.path;
                    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, row), Sense::click());
                    let fill = match (on, response.hovered()) {
                        (true, _) => self.theme.accent.gamma_multiply(0.18),
                        (_, true) => self.theme.hover,
                        _ => Color32::TRANSPARENT,
                    };
                    ui.painter().rect_filled(rect, self.round(), fill);
                    let ink = if on { self.theme.accent } else { self.theme.ink };
                    let mut x = rect.left() + 10.0;
                    if self.icons {
                        let at = pos2(x, rect.center().y);
                        ui.painter().text(at, Align2::LEFT_CENTER, icon_for(path), theme::icon(17.0), if on { ink } else { self.theme.dim });
                        x += 26.0;
                    }
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    clipped(ui, Rect::from_min_max(pos2(x, rect.top()), rect.max), &name, FontId::proportional(13.5), ink);
                    if response.on_hover_text(name).clicked() {
                        acts.push(Act::Open(path.clone()));
                    }
                }
            });
        });
    }

    fn details(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::same(16));
        egui::SidePanel::right("info").frame(frame).default_width(270.0).show_separator_line(false).show(ctx, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.label(RichText::new("Details").font(FontId::new(17.0, theme::strong())));
                ui.add_space(8.0);
                let mut facts: Vec<(String, String)> = Vec::new();
                facts.push(("Name".into(), self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()));
                if let Some(back) = self.back.last() {
                    facts.push(("Inside".into(), back.path.file_name().unwrap_or_default().to_string_lossy().into_owned()));
                } else if let Some(folder) = self.path.parent() {
                    facts.push(("Folder".into(), folder.to_string_lossy().into_owned()));
                }
                if let Ok(meta) = std::fs::metadata(&self.path) {
                    if meta.is_file() {
                        facts.push(("File size".into(), human(meta.len())));
                    }
                    if let Some(ago) = meta.modified().ok().and_then(|t| t.elapsed().ok()) {
                        facts.push(("Changed".into(), since(ago)));
                    }
                }
                facts.extend(self.loaded.iter().flat_map(|l| l.facts.clone()));
                for (name, value) in facts {
                    ui.label(RichText::new(name).size(12.0).color(self.theme.dim));
                    ui.add(Label::new(value).wrap());
                    ui.add_space(5.0);
                }
                ui.add_space(8.0);
                if !self.back.is_empty() {
                    return;
                }
                if ui.button("Copy path").clicked() {
                    acts.push(Act::CopyPath);
                }
                if ui.button("Show in its folder").clicked() {
                    acts.push(Act::Folder);
                }
            });
        });
    }

    fn round(&self) -> CornerRadius {
        CornerRadius::same(self.theme.round)
    }

    fn bottom(&mut self, ctx: &egui::Context) {
        let mut words = Vec::new();
        if let Some(loaded) = &self.loaded {
            match &loaded.doc {
                Doc::Pages(p) => words.push(format!("Page {} of {}", self.view.page + 1, p.sizes.len())),
                Doc::Tables(s) => {
                    let cell = self.view.cell.and_then(|(r, c)| s.get(self.view.sheet)?.rows.get(r)?.get(c));
                    words.extend(cell.map(|c| c.replace('\n', " ")));
                }
                _ => words.extend(loaded.facts.iter().take(3).map(|(k, v)| format!("{k}: {v}"))),
            }
            if matches!(loaded.doc, Doc::Picture(_) | Doc::Pages(_)) {
                let zoom = if self.view.zoom == 0.0 { self.view.width } else { self.view.zoom };
                words.push(format!("{:.0}%", zoom * 100.0));
            }
        }
        if self.path.is_file() {
            words.push(human(self.size));
        }
        let note = self.loaded.as_ref().and_then(|l| l.note.clone());
        let message = self.message.as_ref().filter(|m| m.1.elapsed() < Duration::from_secs(3)).map(|m| m.0.clone());
        let (asked, read) = (self.view.scans_asked.len(), self.view.scanned.len());
        let scan = (read < asked).then(|| format!("Reading the words: {read} of {asked} pages"));
        let message = self.busy.clone().or(message).or(scan);
        let frame = Frame::new().fill(self.theme.surface).inner_margin(Margin::symmetric(14, 5));
        egui::TopBottomPanel::bottom("bottom").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let small = |s: String, c| Label::new(RichText::new(s).size(12.0).color(c)).truncate();
                ui.add(small(words.join("   ·   "), self.theme.dim));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| match message {
                    Some(m) => {
                        ui.add(small(m, self.theme.accent));
                        ctx.request_repaint_after(Duration::from_secs(3));
                    }
                    None => {
                        ui.add(small(note.unwrap_or_default(), self.theme.dim));
                    }
                });
            });
        });
    }

    fn content(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let Some(loaded) = self.loaded.take() else {
            // no flash of a spinner for what loads at once
            if self.started.elapsed() > Duration::from_millis(200) {
                ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().size(28.0).color(self.theme.accent)));
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        };
        match &loaded.doc {
            Doc::Picture(p) => self.picture(ui, p),
            Doc::Pages(p) => self.pages(ui, p),
            Doc::Text(t) => self.text(ui, t),
            Doc::Rich { source: Some(t), .. } if self.view.source => self.text(ui, t),
            Doc::Rich { blocks, .. } => self.rich(ui, blocks),
            Doc::Tables(s) => self.tables(ui, s),
            Doc::Listing(l) if self.grid && self.path.is_dir() => self.photo_grid(ui, l, acts),
            Doc::Listing(l) => self.listing(ui, l, acts),
            Doc::Media(m) => self.media(ui, m, &loaded.facts, acts),
            Doc::Mesh(m) => self.mesh(ui, m),
            Doc::Bytes(b) => self.bytes(ui, b),
            Doc::Locked { wrong } => self.locked(ui, *wrong, acts),
        }
        self.loaded = Some(loaded);
    }

    /// A wheel that zooms around the pointer, a drag that moves.
    fn hold(&mut self, ui: &Ui, response: &egui::Response, middle: Pos2, now: f32) {
        // the drag chooses words where they were read
        if !self.view.reading {
            self.view.pan += response.drag_delta();
        }
        if let Some(at) = response.hover_pos() {
            let (wheel, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let by = (wheel * 0.004).exp() * pinch;
            if by != 1.0 {
                let zoom = (now * by).clamp(0.02, 40.0);
                let from = at - middle - self.view.pan;
                self.view.pan += from * (1.0 - zoom / now);
                self.view.zoom = zoom;
            }
        }
        if response.double_clicked() && !self.view.reading {
            self.view.zoom = if self.view.zoom == 0.0 { 1.0 } else { 0.0 };
            self.view.pan = Vec2::ZERO;
        }
    }

    fn picture(&mut self, ui: &mut Ui, p: &picture::Picture) {
        let count = p.frames.len();
        if count > 1 && !self.view.paused {
            let wait = p.frames[self.view.frame].1;
            let past = self.view.since.elapsed();
            if past >= wait {
                self.view.frame = (self.view.frame + 1) % count;
                self.view.since = Instant::now();
            }
            ui.ctx().request_repaint_after(wait.saturating_sub(past));
        }
        let frame = self.view.frame;
        let image = &p.frames[frame].0;
        // one texture at a time for an animation: the frames are already in memory
        let texture = match self.view.scales.get(&0) {
            Some(shown) if *shown == frame as f32 => self.view.textures[&0].clone(),
            _ => {
                let t = ui.ctx().load_texture("picture", image.clone(), TextureOptions { mipmap_mode: None, ..TextureOptions::LINEAR });
                self.view.scales.insert(0, frame as f32);
                self.view.textures.insert(0, t.clone());
                t
            }
        };
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let points = ui.ctx().pixels_per_point();
        let mut size = texture.size_vec2() / points;
        if self.view.turns % 2 == 1 {
            size = vec2(size.y, size.x);
        }
        let room = rect.size() - vec2(24.0, 24.0);
        let fit = (room.x / size.x).min(room.y / size.y).min(if p.ink { 1.5 } else { 1.0 }).max(0.001);
        self.view.width = fit;
        let zoom = if self.view.zoom == 0.0 { fit } else { self.view.zoom };
        if self.view.crop.is_none() {
            self.hold(ui, &response, rect.center(), zoom);
        }
        let place = Rect::from_center_size(rect.center() + self.view.pan, size * zoom);
        let tint = if p.ink { self.theme.ink } else { Color32::WHITE };
        let uv = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
        let corners = [place.left_top(), place.right_top(), place.right_bottom(), place.left_bottom()];
        let mut mesh = egui::Mesh::with_texture(texture.id());
        for (i, corner) in corners.iter().enumerate() {
            let from = (i + 4 - self.view.turns as usize) % 4;
            mesh.vertices.push(egui::epaint::Vertex { pos: *corner, uv: uv[from], color: tint });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        ui.painter_at(rect).add(mesh);
        self.crop_frame(ui, &response, place);
        if self.view.reading {
            self.marks(&ui.new_child(egui::UiBuilder::new().max_rect(rect)), 0, place, zoom);
            self.choose(ui, &response, &[(0, place)], zoom);
        }
    }

    fn pages(&mut self, ui: &mut Ui, p: &crate::pages::Pages) {
        for pages::Answer { page, scale, small, what: image } in p.ready.try_iter() {
            if small {
                let load = |i| ui.ctx().load_texture(format!("preview{page}"), i, TextureOptions::LINEAR);
                self.view.previews.extend(image.map(|i| (page, load(i))));
                continue;
            }
            self.view.asked.remove(&page);
            self.view.scales.insert(page, scale);
            if let Some(image) = image {
                self.view.textures.insert(page, ui.ctx().load_texture(format!("page{page}"), image, TextureOptions::LINEAR));
            }
        }
        self.words(ui.ctx(), p);
        const GAP: f32 = 14.0;
        let widest = p.sizes.iter().map(|s| s[0]).fold(1.0, f32::max);
        let fit = ((ui.available_width() - 40.0) / widest).clamp(0.05, 1.6);
        self.view.width = fit;
        let mut zoom = if self.view.zoom == 0.0 { fit } else { self.view.zoom };
        let pinch = ui.input(|i| i.zoom_delta());
        if pinch != 1.0 {
            zoom = (zoom * pinch).clamp(0.05, 8.0);
            self.view.zoom = zoom;
        }
        let tops = page_tops(&p.sizes, zoom, GAP);
        let y = tops.last().zip(p.sizes.last()).map_or(GAP, |(t, s)| t + s[1] * zoom + GAP);
        let whole = vec2(widest * zoom, y);
        let want = zoom * ui.ctx().pixels_per_point();
        let mut keep = HashSet::new();
        let mut area = ScrollArea::both().auto_shrink(false);
        if self.view.scroll_kind == ScrollKind::Pages
            && self.view.scroll_scale > 0.0
            && (self.view.scroll_scale - zoom).abs() > 0.0001
        {
            let next = zoom_page_offset(self.view.scroll, self.view.scroll_view, &p.sizes, GAP, self.view.scroll_scale, zoom);
            area = area.scroll_offset(next);
        }
        if self.view.scroll_view == Vec2::ZERO {
            (self.view.scroll_view, self.view.scroll_scale) = (ui.available_size(), zoom);
        }
        if let Some((page, points)) = self.jump_to(p) {
            area = area.vertical_scroll_offset((tops[page] + points * zoom - if points == 0.0 { GAP } else { 0.0 }).max(0.0));
        }
        // a finger scrolls, a mouse chooses words
        let touch = ui.input(|i| i.any_touches()) && self.view.marking.is_none();
        let mut places = Vec::new();
        let mut seen_size = self.view.scroll_view;
        let out = area.show_viewport(ui, |ui, seen| {
            seen_size = seen.size();
            scroll_keys(ui);
            let space = vec2(whole.x.max(ui.available_width()), whole.y);
            let sense = if touch || p.words.is_none() { Sense::hover() } else { Sense::click_and_drag() };
            let (all, response) = ui.allocate_exact_size(space, sense);
            let first = tops.partition_point(|t| *t < seen.top()).saturating_sub(1);
            let above = (seen.top() - tops[first]) / (p.sizes[first][1] * zoom).max(1.0);
            self.view.place = first as f64 + above.clamp(0.0, 0.99) as f64;
            self.view.page = tops.partition_point(|t| *t < seen.center().y).saturating_sub(1);
            for (i, top) in tops.iter().enumerate().skip(first) {
                if *top > seen.bottom() {
                    break;
                }
                let size = vec2(p.sizes[i][0], p.sizes[i][1]) * zoom;
                let place = Rect::from_min_size(all.min + vec2((space.x - size.x) / 2.0, *top), size);
                ui.painter().rect_filled(place, 0.0, Color32::WHITE);
                if let Some(t) = self.view.textures.get(&i) {
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter().image(t.id(), place, uv, Color32::WHITE);
                }
                self.marks(ui, i, place, zoom);
                self.show_marks(ui, i, place, zoom);
                places.push((i, place));
                keep.insert(i);
            }
            if self.view.marking.is_none() || self.highlighting() {
                self.choose(ui, &response, &places, zoom);
            } else {
                self.mark_pages(ui, &response, &places, zoom);
            }
            keep.insert(first.saturating_sub(1));
            keep.extend(keep.iter().max().map(|l| (l + 1).min(tops.len() - 1)));
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = zoom;
        self.view.scroll_view = seen_size;
        self.view.scroll_kind = ScrollKind::Pages;
        for i in &keep {
            let drawn = self.view.scales.get(i).is_some_and(|s| (s / want - 1.0).abs() < 0.05);
            if !drawn && !self.view.asked.contains_key(i) {
                self.view.asked.insert(*i, want);
                p.request(*i, want, false, ui.ctx());
            }
            if let Some(words) = p.words.as_ref().filter(|_| self.view.words_asked.insert(*i)) {
                words.request(*i, ui.ctx());
            }
        }
        // far pages give their memory back
        let near = |i: &usize| keep.iter().any(|k| k.abs_diff(*i) < 6);
        self.view.textures.retain(|i, _| near(i));
        self.view.scales.retain(|i, _| near(i));
    }

    fn line(&self, t: &Text, i: usize, numbers: usize) -> LayoutJob {
        let font = FontId::monospace(self.text_size);
        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        if numbers > 0 {
            let number = format!("{:>numbers$}   ", i + 1);
            job.append(&number, 0.0, TextFormat::simple(font.clone(), self.theme.dim.gamma_multiply(0.6)));
        }
        for (colour, words) in &t.lines[i] {
            let c = colour.map_or(self.theme.ink, |(dark, light)| {
                let [r, g, b] = if self.theme.dark { dark } else { light };
                Color32::from_rgb(r, g, b)
            });
            job.append(words, 0.0, TextFormat::simple(font.clone(), c));
        }
        job
    }

    fn text(&mut self, ui: &mut Ui, t: &Text) {
        let row = ui.fonts(|f| f.row_height(&FontId::monospace(self.text_size))) + 3.0;
        let numbers = t.lines.len().to_string().len();
        let mut area = ScrollArea::both().auto_shrink(false);
        if let Some(go) = self.view.go.take() {
            let go = go.min(t.lines.len().saturating_sub(1));
            area = area.vertical_scroll_offset((go as f32 * row - ui.available_height() / 3.0).max(0.0));
        } else if self.view.scroll_kind == ScrollKind::Text
            && self.view.scroll_scale > 0.0
            && (self.view.scroll_scale - row).abs() > 0.01
        {
            let next = zoom_row_offset(self.view.scroll.y, self.view.scroll_view.y, self.view.scroll_scale, row);
            area = area.vertical_scroll_offset(next);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let wide = ui.fonts(|f| f.glyph_width(&FontId::monospace(self.text_size), 'm')) * (t.widest + numbers + 5) as f32;
        let out = area.show_rows(ui, row, t.lines.len(), |ui, range| {
            scroll_keys(ui);
            ui.set_min_width(wide);
            for i in range {
                let (rect, _) = ui.allocate_exact_size(vec2(wide.max(ui.available_width()), row), Sense::hover());
                self.mark(ui, rect, i);
                ui.put(rect, |ui: &mut Ui| {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add_space(12.0);
                        ui.add(Label::new(self.line(t, i, numbers)).extend())
                    })
                    .inner
                });
            }
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = row;
        self.view.scroll_view = out.inner_rect.size();
        self.view.scroll_kind = ScrollKind::Text;
    }

    /// The bar behind a line the search found.
    fn mark(&self, ui: &Ui, rect: Rect, i: usize) {
        if self.view.hits.binary_search(&i).is_ok() {
            let now = self.view.hits.get(self.view.hit) == Some(&i);
            ui.painter().rect_filled(rect, 0.0, self.theme.accent.gamma_multiply(if now { 0.3 } else { 0.12 }));
        }
    }

    fn rich(&mut self, ui: &mut Ui, blocks: &[Block]) {
        let width = (ui.available_width() - 56.0).min(self.text_size * 56.0).max(1.0);
        if self.view.heights.len() != blocks.len() || self.view.width != width {
            // a guess until a block is drawn: only what is on screen is laid out
            let line = self.text_size * 1.6;
            let guess = |b: &Block| match b {
                Block::Image(i) => i.size[1] as f32,
                Block::Code(t) => t.lines.len() as f32 * line,
                Block::Table(t) => t.len() as f32 * line * 1.4,
                other => (words_of(other).len() as f32 * self.text_size * 0.5 / width).ceil() * line,
            };
            self.view.heights = blocks.iter().map(guess).collect();
            self.view.width = width;
        }
        let mut area = ScrollArea::vertical().auto_shrink(false);
        let mut adjusting = false;
        if let Some(go) = self.view.go.take() {
            area = area.vertical_scroll_offset(rich_offset(&self.view.heights, go, RICH_GAP));
            self.view.rich_fix = 0;
        } else if self.view.scroll_kind == ScrollKind::Rich && (self.view.scroll_scale - self.text_size).abs() > 0.01 {
            if let Some(anchor) = self.view.rich_anchor {
                let next = rich_anchor_offset(&self.view.heights, anchor, self.view.scroll_view.y, RICH_TOP, RICH_GAP);
                area = area.vertical_scroll_offset(next);
                // heights are guesses until drawn, so refine for the next frame or two
                self.view.rich_fix = 2;
                adjusting = true;
                ui.ctx().request_repaint();
            }
        } else if self.view.scroll_kind == ScrollKind::Rich && self.view.rich_fix > 0 {
            self.view.rich_fix -= 1;
            if let Some(anchor) = self.view.rich_anchor {
                let next = rich_anchor_offset(&self.view.heights, anchor, self.view.scroll_view.y, RICH_TOP, RICH_GAP);
                if (next - self.view.scroll.y).abs() >= 1.0 {
                    area = area.vertical_scroll_offset(next);
                    adjusting = self.view.rich_fix > 0;
                    if adjusting {
                        ui.ctx().request_repaint();
                    }
                } else {
                    self.view.rich_fix = 0;
                }
            }
        }
        let out = area.show(ui, |ui| {
            scroll_keys(ui);
            let seen = ui.clip_rect().expand(300.0);
            let left = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(RICH_TOP);
            for (i, block) in blocks.iter().enumerate() {
                let top = ui.cursor().top();
                let height = self.view.heights[i];
                if top + height < seen.top() || top > seen.bottom() {
                    ui.add_space(height + RICH_GAP);
                    continue;
                }
                let room = Rect::from_min_size(pos2(ui.max_rect().left() + left, top), vec2(width, height));
                self.mark(ui, room.expand(4.0), i);
                let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(room.min, vec2(width, f32::INFINITY))).id_salt(i));
                self.block(&mut inner, block, i, width);
                let drawn = inner.min_rect().height();
                self.view.heights[i] = drawn;
                ui.add_space(drawn + RICH_GAP);
            }
            ui.add_space(40.0);
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = self.text_size;
        self.view.scroll_view = out.inner_rect.size();
        self.view.scroll_kind = ScrollKind::Rich;
        if !adjusting {
            self.view.rich_anchor = rich_anchor(&self.view.heights, out.state.offset.y, out.inner_rect.height(), RICH_TOP, RICH_GAP);
        }
    }

    fn spans(&self, spans: &Spans, size: f32, colour: Color32, bold: bool, width: f32) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        for (words, s) in spans {
            let family = match (s.code, s.bold || bold) {
                (true, _) => egui::FontFamily::Monospace,
                (_, true) => theme::strong(),
                _ => egui::FontFamily::Proportional,
            };
            let ink = if s.link { self.theme.accent } else { colour };
            job.append(words, 0.0, TextFormat {
                font_id: FontId::new(if s.code { size * 0.92 } else { size }, family),
                color: ink,
                italics: s.italic,
                background: if s.code { self.theme.raised } else { Color32::TRANSPARENT },
                strikethrough: if s.strike { Stroke::new(1.0_f32, ink) } else { Stroke::NONE },
                underline: if s.link { Stroke::new(1.0_f32, ink.gamma_multiply(0.5)) } else { Stroke::NONE },
                line_height: Some(size * 1.55),
                ..Default::default()
            });
        }
        job
    }

    fn block(&mut self, ui: &mut Ui, block: &Block, i: usize, width: f32) {
        let size = self.text_size + 1.0;
        let ink = self.theme.ink;
        match block {
            Block::Heading(level, s) => {
                let by = [1.9, 1.5, 1.25, 1.1, 1.0, 1.0][(*level as usize).clamp(1, 6) - 1];
                ui.add_space(size * 0.7);
                ui.add(Label::new(self.spans(s, size * by, ink, true, width)));
            }
            Block::Para(s) => {
                ui.add(Label::new(self.spans(s, size, ink, false, width)));
            }
            Block::Item { depth, mark, spans } => {
                let indent = 22.0 * (*depth as f32 + 1.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(indent, size * 1.55), Sense::hover());
                    let at = pos2(rect.right() - 8.0, rect.center().y);
                    ui.painter().text(at, Align2::RIGHT_CENTER, mark, FontId::proportional(size), self.theme.accent);
                    ui.add(Label::new(self.spans(spans, size, ink, false, width - indent)));
                });
            }
            Block::Quote(s) => {
                let top = ui.cursor().min;
                ui.horizontal_top(|ui| {
                    ui.add_space(16.0);
                    ui.add(Label::new(self.spans(s, size, self.theme.dim, false, width - 24.0)));
                });
                let bar = Rect::from_min_max(top, pos2(top.x + 3.0, ui.min_rect().bottom()));
                ui.painter().rect_filled(bar, 2.0, self.theme.accent);
            }
            Block::Code(t) => {
                Frame::new().fill(self.theme.surface).corner_radius(self.round()).inner_margin(Margin::same(12)).show(ui, |ui| {
                    ui.set_min_width(width - 24.0);
                    ScrollArea::horizontal().id_salt(i).show(ui, |ui| {
                        ui.vertical(|ui| {
                            for l in 0..t.lines.len().min(400) {
                                ui.add(Label::new(self.line(t, l, 0)).extend());
                            }
                        });
                    });
                });
            }
            Block::Table(rows) => self.small_table(ui, rows, i, width, size),
            Block::Image(image) => {
                let make = || ui.ctx().load_texture(format!("block{i}"), image.clone(), TextureOptions::LINEAR);
                let texture = self.view.textures.entry(i).or_insert_with(make).id();
                let own = vec2(image.size[0] as f32, image.size[1] as f32);
                let by = (width / own.x).min(1.0);
                ui.image((texture, own * by));
            }
            Block::Rule => {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 21.0), Sense::hover());
                ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, self.theme.line));
            }
        }
    }

    fn small_table(&self, ui: &mut Ui, rows: &[Vec<String>], i: usize, width: f32, size: f32) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, 40);
        let need = |c: usize| rows.iter().filter_map(|r| r.get(c)).map(|s| s.chars().count().clamp(4, 60)).max().unwrap_or(4);
        let total: usize = (0..columns).map(need).sum();
        ScrollArea::horizontal().id_salt(("table", i)).show(ui, |ui| {
            egui::Grid::new(("grid", i)).spacing(vec2(18.0, 8.0)).striped(true).show(ui, |ui| {
                for (r, row) in rows.iter().enumerate().take(500) {
                    for c in 0..columns {
                        let room = ((width - 18.0 * columns as f32) * need(c) as f32 / total as f32).max(60.0);
                        let words = vec![(row.get(c).cloned().unwrap_or_default(), Default::default())];
                        let job = self.spans(&words, size * 0.94, self.theme.ink, r == 0, room);
                        ui.add(Label::new(job));
                    }
                    ui.end_row();
                }
            });
        });
    }

    fn tables(&mut self, ui: &mut Ui, sheets: &[crate::table::Sheet]) {
        if sheets.len() > 1 {
            self.sheet_tabs(ui, sheets);
        }
        let Some(sheet) = sheets.get(self.view.sheet) else {
            ui.centered_and_justified(|ui| ui.label("There is nothing in this file"));
            return;
        };
        let font = FontId::proportional(self.text_size);
        let columns = sheet.rows.iter().take(1000).map(Vec::len).max().unwrap_or(0);
        let unit = self.text_size * 0.64;
        let widths: Vec<f32> = (0..columns)
            .map(|c| {
                let longest = sheet.rows.iter().take(200).filter_map(|r| r.get(c)).map(|s| s.chars().count()).max();
                longest.unwrap_or(0).clamp(5, 42) as f32 * unit + 22.0
            })
            .collect();
        let row = self.text_size * 1.9;
        let gutter = sheet.rows.len().to_string().len() as f32 * unit + 22.0;
        let whole = gutter + widths.iter().sum::<f32>();
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let kind = ScrollKind::Table(self.view.sheet);
        let mut area = ScrollArea::both().id_salt(self.view.sheet).auto_shrink(false);
        if let Some(go) = self.view.go.take() {
            let go = go.min(sheet.rows.len().saturating_sub(1));
            area = area.vertical_scroll_offset((go as f32 * row - ui.available_height() / 3.0).max(0.0));
        } else if self.view.scroll_kind == kind
            && self.view.scroll_scale > 0.0
            && (self.view.scroll_scale - row).abs() > 0.01
        {
            let next = zoom_row_offset(self.view.scroll.y, self.view.scroll_view.y, self.view.scroll_scale, row);
            area = area.vertical_scroll_offset(next);
        }
        let mut picked = None;
        // a sheet without column names gets letters, in a line of their own
        let letters = usize::from(!sheet.head);
        let out = area.show_rows(ui, row, sheet.rows.len() + letters, |ui, range| {
            scroll_keys(ui);
            ui.set_min_width(whole);
            let seen = ui.clip_rect();
            let head = |ui: &Ui, rect: Rect, r: usize, strong: bool| {
                let number = if sheet.head { r } else { r + 1 };
                let at = pos2(rect.left() + gutter - 10.0, rect.center().y);
                if number > 0 {
                    ui.painter().text(at, Align2::RIGHT_CENTER, number, FontId::proportional(self.text_size * 0.85), self.theme.dim);
                }
                let mut x = rect.left() + gutter;
                for (c, w) in widths.iter().enumerate() {
                    let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(*w, row));
                    x += w;
                    if cell.right() < seen.left() || cell.left() > seen.right() {
                        continue;
                    }
                    if self.view.cell == Some((r, c)) {
                        ui.painter().rect_stroke(cell, 0.0, Stroke::new(1.5_f32, self.theme.accent), egui::StrokeKind::Inside);
                    }
                    let words = sheet.rows[r].get(c).map_or("", |s| s.lines().next().unwrap_or(""));
                    let font = if strong { FontId::new(self.text_size, theme::strong()) } else { font.clone() };
                    clipped(ui, cell.shrink2(vec2(10.0, 0.0)), words, font, self.theme.ink);
                }
            };
            for r in range {
                let (rect, response) = ui.allocate_exact_size(vec2(whole.max(ui.available_width()), row), Sense::click());
                let Some(r) = r.checked_sub(letters) else { continue };
                if r % 2 == 1 {
                    ui.painter().rect_filled(rect, 0.0, self.theme.surface);
                }
                self.mark(ui, rect, r);
                head(ui, rect, r, sheet.head && r == 0);
                if let Some(at) = response.clicked().then(|| response.interact_pointer_pos()).flatten() {
                    let mut x = rect.left() + gutter;
                    let column = widths.iter().position(|w| {
                        x += w;
                        at.x < x
                    });
                    picked = Some(column.map(|c| (r, c)));
                }
            }
            // the column names stay while the rows move
            let left = ui.min_rect().left();
            let rect = Rect::from_min_size(pos2(left, seen.top()), vec2(whole.max(seen.width()), row));
            ui.painter().rect_filled(rect, 0.0, self.theme.raised);
            if sheet.head && !sheet.rows.is_empty() {
                head(ui, rect, 0, true);
            } else {
                let mut x = left + gutter;
                for (c, w) in widths.iter().enumerate() {
                    let on = self.view.cell.is_some_and(|cell| cell.1 == c);
                    let colour = if on { self.theme.accent } else { self.theme.dim };
                    let font = FontId::proportional(self.text_size * 0.85);
                    ui.painter().text(pos2(x + 10.0, rect.center().y), Align2::LEFT_CENTER, column_name(c), font, colour);
                    x += w;
                }
            }
            ui.painter().hline(seen.x_range(), rect.bottom(), Stroke::new(1.0_f32, self.theme.line));
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = row;
        self.view.scroll_view = out.inner_rect.size();
        self.view.scroll_kind = kind;
        if let Some(cell) = picked {
            self.view.cell = cell;
        }
    }

    fn show_sheet(&mut self, i: usize) {
        (self.view.sheet, self.view.cell) = (i, None);
        self.view.sheet_moved = true;
        self.search();
    }

    /// One line of names under the toolbar: it slides, fades where more follow,
    /// and a menu lists them all.
    fn sheet_tabs(&mut self, ui: &mut Ui, sheets: &[crate::table::Sheet]) {
        const HIGH: f32 = 38.0;
        let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), HIGH), Sense::hover());
        ui.painter().rect_filled(strip, 0.0, self.theme.surface);
        ui.painter().hline(strip.x_range(), strip.bottom() - 0.5, Stroke::new(1.0_f32, self.theme.line));
        let mut picked = None;

        let menu = Rect::from_min_max(pos2(strip.right() - 104.0, strip.top()), strip.max).shrink2(vec2(8.0, 5.0));
        let mut corner = ui.new_child(egui::UiBuilder::new().max_rect(menu).layout(Layout::right_to_left(Align::Center)));
        let words = RichText::new(format!("{} sheets", sheets.len())).size(12.5).color(self.theme.dim);
        corner.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        corner.menu_button(words, |ui| {
            ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (i, s) in sheets.iter().enumerate() {
                    if ui.selectable_label(i == self.view.sheet, &s.name).clicked() {
                        picked = Some(i);
                        ui.close_menu();
                    }
                }
            });
        });

        let room = Rect::from_min_max(strip.min, pos2(strip.right() - 108.0, strip.bottom()));
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(Layout::left_to_right(Align::Center)));
        inner.set_clip_rect(room.intersect(ui.clip_rect()));
        // a wheel over the names slides them
        let wheel = if inner.rect_contains_pointer(room) { ui.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        let hidden = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
        let out = ScrollArea::horizontal().id_salt("sheets").scroll_bar_visibility(hidden).show(&mut inner, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(8.0);
            for (i, s) in sheets.iter().enumerate() {
                let on = i == self.view.sheet;
                let font = if on { FontId::new(13.5, theme::strong()) } else { FontId::proportional(13.5) };
                let galley = ui.fonts(|f| f.layout_no_wrap(s.name.clone(), font, Color32::PLACEHOLDER));
                let (tab, response) = ui.allocate_exact_size(vec2(galley.size().x + 24.0, HIGH), Sense::click());
                if response.hovered() && !on {
                    ui.painter().rect_filled(tab.shrink2(vec2(2.0, 6.0)), self.round(), self.theme.hover);
                }
                let ink = if on { self.theme.accent } else if response.hovered() { self.theme.ink } else { self.theme.dim };
                ui.painter().galley(tab.center() - galley.size() / 2.0, galley, ink);
                if on {
                    let line = Rect::from_min_max(pos2(tab.left() + 10.0, tab.bottom() - 3.0), pos2(tab.right() - 10.0, tab.bottom()));
                    ui.painter().rect_filled(line, 2.0, self.theme.accent);
                    if self.view.sheet_moved {
                        ui.scroll_to_rect(tab.expand2(vec2(40.0, 0.0)), None);
                    }
                }
                if response.clicked() {
                    picked = Some(i);
                }
            }
            ui.add_space(8.0);
            if wheel != 0.0 {
                ui.scroll_with_delta(vec2(wheel, 0.0));
            }
        });
        self.view.sheet_moved = false;
        let more = out.content_size.x - room.width() - out.state.offset.x;
        for (left, on) in [(true, out.state.offset.x > 1.0), (false, more > 1.0)] {
            if on {
                self.fade(ui, room, left);
            }
        }
        if let Some(i) = picked {
            self.show_sheet(i);
        }
    }

    /// Lets one end of `room` run out into the toolbar's colour.
    fn fade(&self, ui: &Ui, room: Rect, left: bool) {
        const WIDE: f32 = 36.0;
        let (edge, inside) = if left { (room.left(), room.left() + WIDE) } else { (room.right(), room.right() - WIDE) };
        let mut mesh = egui::Mesh::default();
        for (x, colour) in [(edge, self.theme.surface), (inside, Color32::TRANSPARENT)] {
            mesh.colored_vertex(pos2(x, room.top()), colour);
            mesh.colored_vertex(pos2(x, room.bottom() - 1.0), colour);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        ui.painter().add(mesh);
    }

    fn listing(&mut self, ui: &mut Ui, entries: &[crate::archive::Entry], acts: &mut Vec<Act>) {
        let here = self.path.is_dir();
        if entries.is_empty() {
            ui.centered_and_justified(|ui| ui.label(RichText::new("This folder is empty").color(self.theme.dim)));
            return;
        }
        let mut seen = Vec::new();
        let mut under: Option<&str> = None;
        for (i, e) in entries.iter().enumerate() {
            if let Some(closed) = under {
                if e.name.strip_prefix(closed).is_some_and(|r| r.starts_with('/')) {
                    continue;
                }
                under = None;
            }
            if self.view.closed.contains(&i) {
                under = Some(&e.name);
            }
            seen.push(i);
        }
        let row = self.text_size * 2.1;
        let mut area = ScrollArea::vertical().auto_shrink(false);
        if let Some(start) = self.view.start.take() {
            area = area.vertical_scroll_offset(start);
        } else if let Some(go) = self.view.go.take() {
            if let Some(at) = seen.iter().position(|i| *i == go) {
                area = area.vertical_scroll_offset((at as f32 * row - ui.available_height() / 3.0).max(0.0));
            }
        } else if self.view.scroll_kind == ScrollKind::Listing
            && self.view.scroll_scale > 0.0
            && (self.view.scroll_scale - row).abs() > 0.01
        {
            let next = zoom_row_offset(self.view.scroll.y, self.view.scroll_view.y, self.view.scroll_scale, row);
            area = area.vertical_scroll_offset(next);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let out = area.show_rows(ui, row, seen.len(), |ui, range| {
            scroll_keys(ui);
            for i in &seen[range] {
                let e = &entries[*i];
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect.shrink2(vec2(6.0, 0.0)), self.round(), self.theme.hover);
                }
                self.mark(ui, rect, *i);
                let mut x = rect.left() + 18.0 + e.name.matches('/').count() as f32 * 20.0;
                let colour = if e.folder { self.theme.accent } else { self.theme.dim };
                if self.icons {
                    if e.folder && !here {
                        let arrow = if self.view.closed.contains(i) { ico::NEXT } else { ico::DOWN };
                        ui.painter().text(pos2(x - 16.0, rect.center().y), Align2::LEFT_CENTER, arrow, theme::icon(15.0), self.theme.dim);
                    }
                    let icon = if e.folder { ico::FOLDER } else { icon_for(Path::new(&e.name)) };
                    ui.painter().text(pos2(x + 2.0, rect.center().y), Align2::LEFT_CENTER, icon, theme::icon(18.0), colour);
                    x += 30.0;
                }
                let font = FontId::proportional(self.text_size);
                let end = rect.right() - 110.0;
                let name = e.name.rsplit('/').next().unwrap_or(&e.name);
                clipped(ui, Rect::from_min_max(pos2(x, rect.top()), pos2(end, rect.bottom())), name, font.clone(), self.theme.ink);
                if let Some(size) = e.size.filter(|_| !e.folder) {
                    ui.painter().text(pos2(rect.right() - 18.0, rect.center().y), Align2::RIGHT_CENTER, human(size), font, self.theme.dim);
                }
                if response.clicked() {
                    if here {
                        acts.push(Act::Open(self.path.join(&e.name)));
                    } else if !e.folder {
                        acts.push(Act::Member(*i));
                    } else if !self.view.closed.remove(i) {
                        self.view.closed.insert(*i);
                    }
                }
            }
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = row;
        self.view.scroll_view = out.inner_rect.size();
        self.view.scroll_kind = ScrollKind::Listing;
    }

    fn media(&mut self, ui: &mut Ui, m: &media::Media, facts: &[(String, String)], acts: &mut Vec<Act>) {
        let ctx = ui.ctx().clone();
        if let Some(wave) = m.wave.as_ref().filter(|_| self.view.wave.is_empty()) {
            match wave.try_recv() {
                Ok(w) => self.view.wave = w,
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(_) => {}
            }
        }
        if std::mem::take(&mut self.play) {
            acts.push(Act::Play(None));
        }
        let all = ui.available_rect_before_wrap();
        let still = ctx.input(|i| i.pointer.time_since_last_movement()) > 2.5;
        let on = self.player.as_ref().is_some_and(|p| p.on);
        let moving = self.player.as_ref().is_some_and(Player::moving);
        // over a full-screen video the controls and the pointer go away
        let hide = self.full && m.video && moving && still;
        const BAR: f32 = 58.0;
        let bar = Rect::from_min_max(pos2(all.left(), all.bottom() - BAR), all.max);
        let room = if self.full && m.video { all } else { Rect::from_min_max(all.min, pos2(all.right(), bar.top())) };
        if m.video {
            self.film(ui, m, room, on, acts);
        } else {
            self.sound(ui, m, room, facts, acts);
        }
        if hide {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else {
            ui.painter().rect_filled(bar, 0.0, self.theme.surface.gamma_multiply(if self.full { 0.9 } else { 1.0 }));
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(14.0, 10.0))).layout(Layout::left_to_right(Align::Center)));
            self.controls(&mut inner, m, acts);
        }
        if moving {
            ctx.request_repaint_after(Duration::from_millis(if m.video { 250 } else { 16 }));
        }
    }

    fn play_button(&self, ui: &Ui, centre: Pos2, size: f32) {
        ui.painter().circle_filled(centre, size, self.theme.accent);
        let s = size * 0.42;
        let triangle = vec![centre + vec2(-s * 0.7, -s), centre + vec2(s * 1.1, 0.0), centre + vec2(-s * 0.7, s)];
        ui.painter().add(egui::Shape::convex_polygon(triangle, self.theme.on_accent, Stroke::NONE));
    }

    fn poster(&mut self, ui: &Ui, m: &media::Media, room: Rect) -> Option<Rect> {
        let poster = m.poster.as_ref()?;
        let t = self.view.textures.entry(0).or_insert_with(|| ui.ctx().load_texture("poster", poster.clone(), TextureOptions::LINEAR));
        let own = t.size_vec2();
        let place = Rect::from_center_size(room.center(), own * (room.width() / own.x).min(room.height() / own.y));
        ui.painter().image(t.id(), place, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        Some(place)
    }

    fn film(&mut self, ui: &mut Ui, m: &media::Media, room: Rect, on: bool, acts: &mut Vec<Act>) {
        let response = ui.interact(room, ui.id().with("film"), Sense::click());
        ui.painter().rect_filled(room, 0.0, Color32::BLACK);
        let size = self.player.as_ref().map_or([0.0; 2], |p| p.size);
        if !on || size[0] < 1.0 || size[1] < 1.0 {
            self.poster(ui, m, room);
        }
        match self.player.as_ref().filter(|p| p.on) {
            Some(p) if size[0] >= 1.0 && size[1] >= 1.0 => {
                let own = vec2(size[0] as f32, size[1] as f32);
                let fit = own * (room.width() / own.x).min(room.height() / own.y);
                ui.painter().add(p.picture(Rect::from_center_size(room.center(), fit)));
            }
            // out of sight, but painted: this is where mpv meets the graphics driver
            Some(p) => {
                ui.painter().add(p.picture(Rect::from_min_size(room.min, vec2(1.0, 1.0))));
                ui.ctx().request_repaint_after(Duration::from_millis(30));
            }
            None => self.play_button(ui, room.center(), if response.hovered() { 40.0 } else { 36.0 }),
        }
        if response.double_clicked() {
            acts.push(Act::Full);
        }
        // the second click of a double click undoes the pause of the first
        if response.clicked() {
            acts.push(Act::Play(None));
        }
    }

    fn sound(&mut self, ui: &mut Ui, m: &media::Media, room: Rect, facts: &[(String, String)], acts: &mut Vec<Act>) {
        let fact = |name: &str| facts.iter().find(|f| f.0 == name).map(|f| f.1.clone());
        let inside = room.shrink2(vec2(40.0, 24.0));
        let wide = inside.width().min(760.0);
        let column = Rect::from_center_size(inside.center(), vec2(wide, inside.height()));
        // from the bottom: waveform, bars, names, and the cover in what is left
        let wave = Rect::from_min_max(pos2(column.left(), column.bottom() - 70.0), column.max);
        let tall = (column.height() * 0.3).clamp(60.0, 190.0);
        let bars = Rect::from_min_max(pos2(column.left(), wave.top() - 22.0 - tall), pos2(column.right(), wave.top() - 22.0));
        let names = pos2(column.center().x, bars.top() - 40.0);
        let above = Rect::from_min_max(column.min, pos2(column.right(), names.y - 34.0));
        let side = above.height().min(300.0);
        if side > 50.0 {
            let square = Rect::from_center_size(above.center(), vec2(side, side));
            if self.poster(ui, m, square).is_none() {
                let disc = (side / 2.0).min(64.0);
                ui.painter().circle_filled(square.center(), disc, self.theme.raised);
                if self.icons {
                    ui.painter().text(square.center(), Align2::CENTER_CENTER, ico::NOTE, theme::icon(disc), self.theme.accent);
                }
            }
        }
        let title = fact("Title").unwrap_or_else(|| self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let by = [fact("Artist"), fact("Album")].into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
        let short = |s: &str| if s.chars().count() > 60 { s.chars().take(59).chain(['…']).collect() } else { s.to_string() };
        ui.painter().text(names, Align2::CENTER_CENTER, short(&title), FontId::new(20.0, theme::strong()), self.theme.ink);
        ui.painter().text(names + vec2(0.0, 24.0), Align2::CENTER_CENTER, short(&by), FontId::proportional(13.5), self.theme.dim);

        let (now, length, moving) = match self.player.as_ref().filter(|p| p.on) {
            Some(p) => (p.now(), p.length, p.moving()),
            None => (0.0, m.seconds, false),
        };
        let goal = if moving {
            self.view.spectrum.get_or_insert_with(|| Spectrum::new(&self.path)).bars(now, BARS)
        } else {
            vec![0.0; BARS]
        };
        // quick to rise and slow to fall, as the eye expects
        let past = ui.input(|i| i.stable_dt).min(0.1);
        let step = bars.width() / BARS as f32;
        for (i, (bar, goal)) in self.view.bars.iter_mut().zip(goal).enumerate() {
            let speed = if goal > *bar { 28.0 } else { 7.0 };
            *bar += (goal - *bar) * (1.0 - (-speed * past).exp());
            let high = (*bar * bars.height()).max(3.0);
            let x = bars.left() + step * i as f32;
            let shape = Rect::from_min_max(pos2(x + step * 0.16, bars.bottom() - high), pos2(x + step * 0.84, bars.bottom()));
            ui.painter().rect_filled(shape, step * 0.3, self.theme.accent.gamma_multiply(0.45 + 0.55 * *bar));
        }
        if self.view.bars.iter().any(|b| *b > 0.005) {
            ui.ctx().request_repaint();
        }

        let response = ui.interact(wave.expand2(vec2(0.0, 6.0)), ui.id().with("wave"), Sense::click_and_drag());
        let part = if length > 0.0 { (now / length) as f32 } else { 0.0 };
        let count = self.view.wave.len().max(1);
        let step = wave.width() / count as f32;
        for (i, peak) in self.view.wave.iter().enumerate() {
            let high = (peak * wave.height()).max(2.0);
            let x = wave.left() + step * i as f32;
            let shape = Rect::from_center_size(pos2(x + step / 2.0, wave.center().y), vec2(step * 0.6, high));
            let played = (i as f32 + 0.5) / count as f32 <= part;
            let colour = if played { self.theme.accent } else { self.theme.dim.gamma_multiply(0.45) };
            ui.painter().rect_filled(shape, step * 0.3, colour);
        }
        if let Some(at) = response.hover_pos().filter(|_| length > 0.0) {
            let to = ((at.x - wave.left()) / wave.width()).clamp(0.0, 1.0) as f64 * length;
            ui.painter().vline(at.x.clamp(wave.left(), wave.right()), wave.y_range(), Stroke::new(1.0_f32, self.theme.ink));
            ui.painter().text(pos2(at.x, wave.top() - 4.0), Align2::CENTER_BOTTOM, media::clock(to), FontId::proportional(12.0), self.theme.ink);
            if response.clicked() || response.drag_stopped() {
                acts.push(Act::Play(Some(to)));
            }
        }
    }

    fn controls(&mut self, ui: &mut Ui, m: &media::Media, acts: &mut Vec<Act>) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let on = self.player.as_ref().is_some_and(|p| p.on);
        let moving = self.player.as_ref().is_some_and(Player::moving);
        let (icon, word) = if moving { (ico::PAUSE, "Pause") } else { (ico::PLAY, "Play") };
        if self.button(ui, icon, word, "Play or pause  (Space)", true) {
            acts.push(Act::Play(None));
        }
        let (now, length) = self.player.as_ref().filter(|p| p.on).map_or((0.0, m.seconds), |p| (p.now(), p.length));
        let dim = self.theme.dim;
        let small = |s: String| RichText::new(s).size(12.5).color(dim);
        ui.add(Label::new(small(media::clock(now))).selectable(false));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if m.video && self.button(ui, ico::FULL, "Full", "Full screen  (F, or double click)", self.full) {
                acts.push(Act::Full);
            }
            let (muted, volume, speed) = self.player.as_ref().map_or((false, 100.0, 1.0), |p| (p.muted, p.volume, p.speed));
            if on {
                let mut to = volume as f32;
                ui.spacing_mut().slider_width = 80.0;
                let slider = egui::Slider::new(&mut to, 0.0..=100.0).show_value(false).trailing_fill(true);
                let changed = ui.add(slider).on_hover_text(format!("Volume {volume:.0}%  (↑ ↓)")).changed();
                let mute = self.button(ui, if muted { ico::MUTE } else { ico::LOUD }, "Sound", "Mute  (M)", muted);
                let next = [1.0, 1.25, 1.5, 2.0, 0.5, 0.75].into_iter().cycle().skip_while(|s| *s != speed).nth(1);
                let faster = ui.add(egui::Button::new(small(format!("{speed}×"))).fill(Color32::TRANSPARENT)).on_hover_text("Speed").clicked();
                let words = m.video && self.button(ui, ico::WORDS, "Subs", "Next subtitles", false);
                if let Some(p) = &mut self.player {
                    if changed {
                        p.set_volume(to as f64);
                    }
                    if mute {
                        p.set_muted(!muted);
                    }
                    if faster {
                        p.set_speed(next.unwrap_or(1.0));
                    }
                    if words {
                        p.next_subtitles();
                    }
                }
            }
            ui.add(Label::new(small(media::clock(length))).selectable(false));
            // the place in the file, in all the room between
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click_and_drag());
            let line = Rect::from_center_size(rect.center(), vec2(rect.width() - 12.0, if response.hovered() { 6.0 } else { 4.0 }));
            let mut part = if length > 0.0 { (now / length).clamp(0.0, 1.0) as f32 } else { 0.0 };
            if let Some(at) = response.interact_pointer_pos().filter(|_| length > 0.0) {
                part = ((at.x - line.left()) / line.width()).clamp(0.0, 1.0);
                if response.clicked() || response.dragged() {
                    let to = part as f64 * length;
                    if (to - now).abs() > 0.2 || response.clicked() {
                        acts.push(Act::Play(Some(to)));
                    }
                }
            }
            let knob = pos2(line.left() + line.width() * part, line.center().y);
            ui.painter().rect_filled(line, 3.0, self.theme.hover);
            ui.painter().rect_filled(Rect::from_min_max(line.min, pos2(knob.x, line.bottom())), 3.0, self.theme.accent);
            ui.painter().circle_filled(knob, if response.hovered() { 7.0 } else { 5.0 }, self.theme.accent);
        });
    }

    fn mesh(&mut self, ui: &mut Ui, m: &crate::mesh::Mesh) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.view.width = 1.0;
        let now = if self.view.zoom == 0.0 { 1.0 } else { self.view.zoom };
        let turned = response.drag_delta();
        self.view.look.0 += turned.x * 0.01;
        self.view.look.1 = (self.view.look.1 + turned.y * 0.01).clamp(-1.57, 1.57);
        self.hold(ui, &response, rect.center(), now);
        self.view.pan = Vec2::ZERO;
        let zoom = if self.view.zoom == 0.0 { 1.0 } else { self.view.zoom };
        // big models are drawn coarser while they turn
        let fine = if turned != Vec2::ZERO && m.faces() > 100_000 { 0.4 } else { 1.0 };
        let size = rect.size() * ui.ctx().pixels_per_point() * fine;
        let want = (self.view.look.0, self.view.look.1, zoom, size.x as usize, size.y as usize);
        if self.view.drawn != want && want.3 > 0 && want.4 > 0 {
            let image = m.draw(want.3, want.4, want.0, want.1, zoom, self.theme.accent);
            self.view.textures.insert(0, ui.ctx().load_texture("mesh", image, TextureOptions::LINEAR));
            self.view.drawn = want;
            if fine < 1.0 {
                ui.ctx().request_repaint();
            }
        }
        if let Some(t) = self.view.textures.get(&0) {
            ui.painter().image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn bytes(&mut self, ui: &mut Ui, b: &[u8]) {
        let font = FontId::monospace(self.text_size);
        let row = ui.fonts(|f| f.row_height(&font)) + 3.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::both().auto_shrink(false);
        if self.view.scroll_kind == ScrollKind::Bytes
            && self.view.scroll_scale > 0.0
            && (self.view.scroll_scale - row).abs() > 0.01
        {
            let next = zoom_row_offset(self.view.scroll.y, self.view.scroll_view.y, self.view.scroll_scale, row);
            area = area.vertical_scroll_offset(next);
        }
        let out = area.show_rows(ui, row, b.len().div_ceil(16), |ui, range| {
            scroll_keys(ui);
            for r in range {
                let part = &b[r * 16..(r * 16 + 16).min(b.len())];
                let hex: String = (0..16).map(|i| part.get(i).map_or("   ".into(), |c| format!("{c:02x} ")) + if i == 7 { " " } else { "" }).collect();
                let plain: String = part.iter().map(|c| if (32..127).contains(c) { *c as char } else { '·' }).collect();
                let mut job = LayoutJob::default();
                job.append(&format!("{:08x}", r * 16), 16.0, TextFormat::simple(font.clone(), self.theme.dim));
                job.append(&hex, 20.0, TextFormat::simple(font.clone(), self.theme.ink));
                job.append(&plain, 12.0, TextFormat::simple(font.clone(), self.theme.accent));
                ui.add(Label::new(job).extend());
            }
        });
        self.view.scroll = out.state.offset;
        self.view.scroll_scale = row;
        self.view.scroll_view = out.inner_rect.size();
        self.view.scroll_kind = ScrollKind::Bytes;
    }
}

impl eframe::App for Viewer {
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.remember();
        self.awake.set(false);
        if let (Some(p), Some(gl)) = (self.player.take(), gl) {
            p.close(gl);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        std::thread::sleep(FRAME.saturating_sub(self.last_frame.elapsed()));
        self.last_frame = Instant::now();
        for (generation, path, loaded) in self.receive.try_iter().collect::<Vec<_>>() {
            if generation != self.generation {
                continue;
            }
            if path == self.path {
                self.loaded = Some(loaded);
                self.resume();
                self.search();
                self.look_ahead(ctx);
            } else {
                self.ahead = Some((path, loaded));
            }
        }
        for news in self.notice_receive.try_iter().collect::<Vec<_>>() {
            self.news(ctx, news);
        }
        if let Some(trouble) = self.player.as_mut().and_then(Player::update) {
            self.say(format!("It could not be played: {trouble}"));
        }
        let (dropped, focused) = ctx.input(|i| {
            let file = i.raw.dropped_files.iter().find_map(|f| f.path.clone());
            (file, i.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true))))
        });
        if focused {
            // the wallpaper, and with it the colours, may have changed meanwhile
            self.theme = Theme::read();
            self.theme.apply(ctx);
        }
        if let Some(path) = dropped {
            self.act(ctx, Act::Open(path));
        }
        if !self.view.marks.is_empty() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Leave(None));
        }
        // not while the picture is worked on
        if let Some(since) = self.show.filter(|_| self.view.crop.is_none() && self.dialog.is_none()) {
            let left = Duration::from_secs(4).saturating_sub(since.elapsed());
            if left.is_zero() {
                self.show = Some(Instant::now());
                let at = self.siblings.iter().position(|p| *p == self.path).unwrap_or(0);
                let mut next = self.siblings.iter().cycle().skip(at + 1).take(self.siblings.len());
                let next = next.find(|p| picture::handles(&doc::extension(p))).cloned();
                if let Some(p) = next.filter(|p| *p != self.path) {
                    self.open(ctx, p);
                }
            }
            ctx.request_repaint_after(left.max(Duration::from_millis(50)));
        }
        self.keys(ctx);
        let mut acts = Vec::new();
        if !self.full {
            self.top(ctx, &mut acts);
        }
        self.find_bar(ctx);
        if !self.full {
            self.bottom(ctx);
            if self.list {
                self.side_list(ctx, &mut acts);
            }
        }
        self.crop_bar(ctx, &mut acts);
        self.mark_bar(ctx, &mut acts);
        if self.info {
            self.details(ctx, &mut acts);
        }
        egui::CentralPanel::default().frame(Frame::new().fill(self.theme.paper)).show(ctx, |ui| self.content(ui, &mut acts));
        self.ask(ctx);
        for act in acts {
            self.act(ctx, act);
        }
        let video_playing = matches!(self.loaded.as_ref().map(|l| &l.doc), Some(Doc::Media(m)) if m.video)
            && self.player.as_ref().is_some_and(Player::moving);
        self.awake.set(video_playing);
    }
}

/// The arrow, page, Home and End keys, for the scroll area they are read in.
fn scroll_keys(ui: &Ui) {
    if ui.ctx().wants_keyboard_input() {
        return;
    }
    let page = ui.clip_rect().height() * 0.9;
    let by = ui.input(|i| {
        let mut by = 0.0;
        for (key, step) in [
            (Key::ArrowUp, 60.0),
            (Key::ArrowDown, -60.0),
            (Key::PageUp, page),
            (Key::PageDown, -page),
            (Key::Home, 1e9),
            (Key::End, -1e9),
        ] {
            by += i.num_presses(key) as f32 * step;
        }
        by
    });
    if by != 0.0 {
        ui.scroll_with_delta(vec2(0.0, by));
    }
}

/// One line of text, cut with "…" where its room ends.
fn clipped(ui: &Ui, rect: Rect, words: &str, font: FontId, colour: Color32) {
    let mut job = LayoutJob::simple_singleline(words.chars().take(400).collect(), font, colour);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(0.0));
    let galley = ui.fonts(|f| f.layout_job(job));
    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, colour);
}

fn words_of(block: &Block) -> String {
    match block {
        Block::Heading(_, s) | Block::Para(s) | Block::Quote(s) | Block::Item { spans: s, .. } => s.iter().map(|x| x.0.as_str()).collect(),
        Block::Code(t) => (0..t.lines.len()).map(|i| t.line(i)).collect::<Vec<_>>().join("\n"),
        Block::Table(rows) => rows.iter().map(|r| r.join("\t")).collect::<Vec<_>>().join("\n"),
        Block::Image(_) | Block::Rule => String::new(),
    }
}

fn icon_for(path: &Path) -> &'static str {
    let ext = doc::extension(path);
    match ext.as_str() {
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" => ico::MUSIC,
        e if media::handles(e) => ico::MOVIE,
        e if picture::handles(e) => ico::PICTURE,
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "zst" | "bz2" | "tgz" | "xbps" | "deb" | "rpm" | "iso" => ico::ZIP,
        "csv" | "tsv" | "xlsx" | "xls" | "ods" | "sqlite" | "db" => ico::TABLE,
        "pdf" | "epub" | "cbz" => ico::PAGES,
        "md" | "txt" | "docx" | "odt" | "rtf" | "html" | "pptx" | "log" => ico::TEXT,
        "rs" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "go" | "java" | "sh" | "lua" | "qml" | "css" | "json" | "toml" | "yaml"
        | "yml" => ico::CODE,
        _ if path.is_dir() => ico::FOLDER,
        _ => ico::FILE,
    }
}

fn siblings(path: &Path) -> Vec<PathBuf> {
    let Some(folder) = path.parent() else { return Vec::new() };
    let hidden = |n: &OsStr| n.as_encoded_bytes().starts_with(b".");
    let dir = path.is_dir();
    let mut all: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !hidden(&e.file_name()) || e.path() == path)
        .map(|e| e.path())
        // beside a file, files; beside a folder, folders
        .filter(|p| p.is_dir() == dir)
        .collect();
    all.sort_by_cached_key(|p| office::natural(&p.file_name().unwrap_or_default().to_string_lossy()));
    all
}

/// A, B … Z, AA, AB, as spreadsheets name their columns.
fn column_name(mut c: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            return name;
        }
        c = c / 26 - 1;
    }
}

fn since(ago: Duration) -> String {
    let s = ago.as_secs();
    let (n, unit) = match s {
        0..60 => return "just now".into(),
        60..3600 => (s / 60, "minute"),
        3600..86400 => (s / 3600, "hour"),
        86400..31_536_000 => (s / 86400, "day"),
        _ => (s / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

fn rich_offset(heights: &[f32], go: usize, gap: f32) -> f32 {
    let end = go.min(heights.len());
    (heights[..end].iter().map(|h| h + gap).sum::<f32>() - 60.0).max(0.0)
}

fn step_hit(hits: &[usize], hit: usize, step: isize) -> Option<(usize, usize)> {
    if step == 0 || hits.is_empty() {
        return None;
    }
    let next = (hit.min(hits.len() - 1) as isize + step).rem_euclid(hits.len() as isize) as usize;
    hits.get(next).copied().map(|go| (next, go))
}

fn zoom_row_offset(offset_y: f32, view_h: f32, old_row: f32, new_row: f32) -> f32 {
    if old_row <= 0.0 || new_row <= 0.0 {
        return offset_y.max(0.0);
    }
    let mid_row = (offset_y + view_h * 0.5) / old_row;
    (mid_row * new_row - view_h * 0.5).max(0.0)
}

fn page_tops(sizes: &[[f32; 2]], zoom: f32, gap: f32) -> Vec<f32> {
    let mut tops = Vec::with_capacity(sizes.len());
    let mut y = gap;
    for s in sizes {
        tops.push(y);
        y += s[1] * zoom + gap;
    }
    tops
}

fn zoom_page_offset(offset: Vec2, view: Vec2, sizes: &[[f32; 2]], gap: f32, old_zoom: f32, new_zoom: f32) -> Vec2 {
    if sizes.is_empty() || old_zoom <= 0.0 || new_zoom <= 0.0 {
        return offset;
    }
    let old_tops = page_tops(sizes, old_zoom, gap);
    let new_tops = page_tops(sizes, new_zoom, gap);
    let mid_y = offset.y + view.y * 0.5;
    let i = old_tops.partition_point(|t| *t <= mid_y).saturating_sub(1);
    let in_page = mid_y - old_tops[i];
    let old_h = sizes[i][1] * old_zoom;
    let new_h = sizes[i][1] * new_zoom;
    let new_mid_y = if in_page < 0.0 {
        // top gap does not scale
        new_tops[i] + in_page
    } else if in_page <= old_h {
        let frac = if old_h > 0.0 { in_page / old_h } else { 0.0 };
        new_tops[i] + frac * new_h
    } else {
        // inter-page gap does not scale
        new_tops[i] + new_h + (in_page - old_h)
    };
    let widest = sizes.iter().map(|s| s[0]).fold(1.0, f32::max);
    let old_space_x = (widest * old_zoom).max(view.x);
    let new_space_x = (widest * new_zoom).max(view.x);
    let new_mid_x = new_space_x * 0.5 + (offset.x + view.x * 0.5 - old_space_x * 0.5) * (new_zoom / old_zoom);
    vec2(
        (new_mid_x - view.x * 0.5).clamp(0.0, (new_space_x - view.x).max(0.0)),
        (new_mid_y - view.y * 0.5).max(0.0),
    )
}

fn rich_anchor(heights: &[f32], offset_y: f32, view_h: f32, top_pad: f32, gap: f32) -> Option<(usize, f32)> {
    if heights.is_empty() {
        return None;
    }
    let mid = offset_y + view_h * 0.5;
    let mut y = top_pad;
    for (i, &h) in heights.iter().enumerate() {
        let span = h + gap;
        if mid < y + span || i + 1 == heights.len() {
            let frac = if h > 0.0 { ((mid - y) / h).clamp(0.0, 1.0) } else { 0.0 };
            return Some((i, frac));
        }
        y += span;
    }
    None
}

fn rich_anchor_offset(heights: &[f32], anchor: (usize, f32), view_h: f32, top_pad: f32, gap: f32) -> f32 {
    if heights.is_empty() {
        return 0.0;
    }
    let i = anchor.0.min(heights.len() - 1);
    let y = top_pad + heights[..i].iter().map(|h| h + gap).sum::<f32>();
    let mid = y + heights[i] * anchor.1.clamp(0.0, 1.0);
    (mid - view_h * 0.5).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_named_as_in_a_spreadsheet() {
        let names: Vec<String> = [0, 25, 26, 51, 52, 701, 702].map(column_name).into();
        assert_eq!(names, ["A", "Z", "AA", "AZ", "BA", "ZZ", "AAA"]);
    }

    #[test]
    fn rich_offset_clamps_out_of_range_go() {
        let heights = [40.0, 50.0, 60.0];
        assert_eq!(rich_offset(&heights, 10, 10.0), rich_offset(&heights, 3, 10.0));
        assert_eq!(rich_offset(&[], 5, 10.0), 0.0);
        assert_eq!(rich_offset(&heights, 2, 10.0), 50.0);
    }

    #[test]
    fn step_hit_clamps_and_wraps() {
        assert_eq!(step_hit(&[], 0, 1), None);
        assert_eq!(step_hit(&[3, 8], 5, 1), Some((0, 3)));
        assert_eq!(step_hit(&[3, 8, 12], 0, -1), Some((2, 12)));
        assert_eq!(step_hit(&[3, 8, 12], 2, 1), Some((0, 3)));
        assert_eq!(step_hit(&[3, 8], 0, 0), None);
    }

    #[test]
    fn zoom_row_offset_keeps_middle_row_still() {
        let view_h = 600.0;
        let old_row = 20.0;
        let new_row = 40.0;
        let old_offset = 1000.0;
        let new_offset = zoom_row_offset(old_offset, view_h, old_row, new_row);
        assert_eq!((old_offset + view_h * 0.5) / old_row, (new_offset + view_h * 0.5) / new_row);
        assert_eq!(zoom_row_offset(new_offset, view_h, new_row, old_row), old_offset);
        assert_eq!(zoom_row_offset(120.0, view_h, 0.0, new_row), 120.0);
    }

    #[test]
    fn zoom_page_offset_keeps_page_100_in_place() {
        let gap = 14.0;
        let sizes: Vec<[f32; 2]> = (0..150).map(|i| [600.0, 700.0 + (i % 5) as f32 * 40.0]).collect();
        let view = vec2(1000.0, 700.0);
        let old_zoom = 1.0;
        let new_zoom = 2.0;
        let old_tops = page_tops(&sizes, old_zoom, gap);
        let new_tops = page_tops(&sizes, new_zoom, gap);
        // center page 100 (index 99) at 35% of its height
        let old_mid_y = old_tops[99] + sizes[99][1] * old_zoom * 0.35;
        let old_offset = vec2(0.0, old_mid_y - view.y * 0.5);
        let next = zoom_page_offset(old_offset, view, &sizes, gap, old_zoom, new_zoom);
        let new_mid_y = next.y + view.y * 0.5;
        let expected_mid_y = new_tops[99] + sizes[99][1] * new_zoom * 0.35;
        assert!((new_mid_y - expected_mid_y).abs() < 0.05);
        // horizontal center stays centered when page grows wider than the window
        assert!((next.x - (600.0 * new_zoom - view.x) * 0.5).abs() < 0.05);
        // zooming back restores the original offset
        let back = zoom_page_offset(next, view, &sizes, gap, new_zoom, old_zoom);
        assert!((back.y - old_offset.y).abs() < 0.05);
        assert!((back.x - old_offset.x).abs() < 0.05);
    }

    #[test]
    fn zoom_page_offset_preserves_gaps_and_horizontal_spot() {
        let gap = 14.0;
        let sizes = [[800.0, 1000.0], [800.0, 1000.0]];
        let view = vec2(600.0, 500.0);
        let old_offset = vec2(100.0, 1014.0 + 7.0 - 250.0);
        let next = zoom_page_offset(old_offset, view, &sizes, gap, 1.0, 2.0);
        // middle of gap between page 0 and page 1 stays at the middle of that gap
        assert!((next.y + 250.0 - (2014.0 + 7.0)).abs() < 0.05);
        // horizontal center point was 400px (dead center of 800px page) -> 800px (dead center of 1600px page)
        assert!((next.x + 300.0 - 800.0).abs() < 0.05);
        // off-center horizontal spot (x=300px of 800px page -> 600px of 1600px page)
        let left_offset = vec2(0.0, 500.0);
        let next_left = zoom_page_offset(left_offset, view, &sizes, gap, 1.0, 2.0);
        assert!((next_left.x + 300.0 - 600.0).abs() < 0.05);
    }

    #[test]
    fn rich_anchor_round_trips_and_follows_scaled_heights() {
        let old_h = [100.0, 200.0, 150.0, 80.0];
        let new_h = [200.0, 400.0, 300.0, 160.0];
        let view_h = 300.0;
        let anchor = rich_anchor(&old_h, 250.0, view_h, RICH_TOP, RICH_GAP).unwrap();
        assert_eq!(anchor.0, 2);
        let same = rich_anchor_offset(&old_h, anchor, view_h, RICH_TOP, RICH_GAP);
        assert!((same - 250.0).abs() < 0.01);
        let scaled = rich_anchor_offset(&new_h, anchor, view_h, RICH_TOP, RICH_GAP);
        let expected_mid = RICH_TOP + (200.0 + RICH_GAP) + (400.0 + RICH_GAP) + 300.0 * anchor.1;
        assert!((scaled + view_h * 0.5 - expected_mid).abs() < 0.01);
    }
}
