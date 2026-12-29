//! Plays video and sound inside the window, with mpv's own engine.
//!
//! libmpv is opened when something is first played, so the viewer starts as
//! fast without it and still opens every other file where it is missing.
//! Every request to it is asynchronous: the window never waits for a video.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::ManuallyDrop;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use eframe::egui::{self, Rect};
use eframe::egui_glow::CallbackFn;
use eframe::glow::{self, HasContext};
use libloading::Library;

// from mpv/client.h and mpv/render_gl.h, version 2 of the interface
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;
const EVENT_NONE: c_int = 0;
const EVENT_START_FILE: c_int = 6;
const EVENT_END_FILE: c_int = 7;
const EVENT_PROPERTY: c_int = 22;
const END_EOF: c_int = 0;
const END_QUIT: c_int = 3;
const END_ERROR: c_int = 4;
const PARAM_API: c_int = 1;
const PARAM_GL_INIT: c_int = 2;
const PARAM_GL_FBO: c_int = 3;
const PARAM_FLIP_Y: c_int = 4;
const PARAM_BLOCK: c_int = 12;

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *mut c_void,
}

#[repr(C)]
struct Property {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct GlInit {
    get: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    ctx: *mut c_void,
}

#[repr(C)]
struct Fbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    format: c_int,
}

type Handle = *mut c_void;
type Wake = unsafe extern "C" fn(*mut c_void);

/// The functions used, with the signatures of mpv's headers.
struct Api {
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    destroy: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set: unsafe extern "C" fn(Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    observe: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *mut Event,
    wakeup: unsafe extern "C" fn(Handle, Option<Wake>, *mut c_void),
    error: unsafe extern "C" fn(c_int) -> *const c_char,
    render_create: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    render_wake: unsafe extern "C" fn(Handle, Option<Wake>, *mut c_void),
    render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    render_free: unsafe extern "C" fn(Handle),
    /// Never unloaded: the functions above live in it, and the driver may still know its threads.
    _library: ManuallyDrop<Library>,
}

macro_rules! find {
    ($library:expr, $name:literal) => {
        *$library.get(concat!($name, "\0").as_bytes())?
    };
}

impl Api {
    fn open() -> Result<(Self, Handle)> {
        // SAFETY: each symbol is mpv's own, taken with the type its header gives
        unsafe {
            let l = Library::new("libmpv.so.2").context("mpv is not installed")?;
            let create: unsafe extern "C" fn() -> Handle = find!(l, "mpv_create");
            let api = Self {
                initialize: find!(l, "mpv_initialize"),
                destroy: find!(l, "mpv_terminate_destroy"),
                option: find!(l, "mpv_set_option_string"),
                set: find!(l, "mpv_set_property_async"),
                command: find!(l, "mpv_command_async"),
                observe: find!(l, "mpv_observe_property"),
                wait: find!(l, "mpv_wait_event"),
                wakeup: find!(l, "mpv_set_wakeup_callback"),
                error: find!(l, "mpv_error_string"),
                render_create: find!(l, "mpv_render_context_create"),
                render_wake: find!(l, "mpv_render_context_set_update_callback"),
                render: find!(l, "mpv_render_context_render"),
                render_free: find!(l, "mpv_render_context_free"),
                _library: ManuallyDrop::new(l),
            };
            let handle = create();
            if handle.is_null() {
                bail!("mpv could not start");
            }
            Ok((api, handle))
        }
    }
}

struct Engine {
    api: Api,
    mpv: Handle,
    render: Handle,
    /// Given to mpv's callbacks; never freed, as they may come from any thread.
    ctx: &'static egui::Context,
    /// Waits for the drawing side: mpv drops the picture of a file loaded before it.
    waiting: Option<CString>,
    target: Option<(glow::Framebuffer, glow::Texture, i32, i32)>,
    trouble: Option<String>,
}

// SAFETY: mpv's handles may be used from any thread, and a mutex guards this struct
unsafe impl Send for Engine {}

unsafe extern "C" fn wake(ctx: *mut c_void) {
    // SAFETY: `ctx` is the leaked egui context the callback was registered with
    unsafe { &*(ctx as *const egui::Context) }.request_repaint();
}

type GetProc = unsafe extern "C" fn(*const c_char) -> *mut c_void;

unsafe extern "C" fn gl_function(get: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `get` is the `GetProc` that `gl_lookup` found
    unsafe { std::mem::transmute::<*mut c_void, GetProc>(get)(name) }
}

/// How the driver behind the current window names its functions: EGL on Wayland, GLX on X11.
fn gl_lookup() -> Option<GetProc> {
    // SAFETY: both symbols have this type; the libraries are already in use by the window
    unsafe {
        if let Ok(egl) = Library::new("libEGL.so.1") {
            let current: Option<unsafe extern "C" fn() -> *mut c_void> = egl.get(b"eglGetCurrentContext\0").ok().map(|s| *s);
            let get: Option<GetProc> = egl.get(b"eglGetProcAddress\0").ok().map(|s| *s);
            if current.is_some_and(|c| !c().is_null()) && get.is_some() {
                std::mem::forget(egl);
                return get;
            }
        }
        let glx = Library::new("libGLX.so.0").or_else(|_| Library::new("libGL.so.1")).ok()?;
        let get: Option<GetProc> = glx.get(b"glXGetProcAddressARB\0").ok().map(|s| *s);
        std::mem::forget(glx);
        get
    }
}

impl Engine {
    fn new(ctx: &egui::Context) -> Result<Self> {
        let (api, mpv) = Api::open()?;
        let ctx: &'static egui::Context = Box::leak(Box::new(ctx.clone()));
        let me = Self { api, mpv, render: null_mut(), ctx, waiting: None, target: None, trouble: None };
        for (name, value) in [
            (c"vo", c"libmpv"),
            (c"hwdec", c"auto-copy-safe"),
            (c"keep-open", c"yes"),
            (c"audio-display", c"no"),
            (c"audio-client-name", c"Toren Viewer"),
            // a file must not make the viewer open other files or run scripts
            (c"access-references", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
        ] {
            // SAFETY: the handle is live and both strings end in NUL
            unsafe { (me.api.option)(me.mpv, name.as_ptr(), value.as_ptr()) };
        }
        // SAFETY: as above; `wake` gets the leaked context
        unsafe {
            if (me.api.initialize)(me.mpv) < 0 {
                bail!("mpv could not start");
            }
            for (name, format) in [
                (c"time-pos", FORMAT_DOUBLE),
                (c"duration", FORMAT_DOUBLE),
                (c"volume", FORMAT_DOUBLE),
                (c"speed", FORMAT_DOUBLE),
                (c"dwidth", FORMAT_DOUBLE),
                (c"dheight", FORMAT_DOUBLE),
                (c"pause", FORMAT_FLAG),
                (c"mute", FORMAT_FLAG),
                (c"eof-reached", FORMAT_FLAG),
            ] {
                (me.api.observe)(me.mpv, 0, name.as_ptr(), format);
            }
            (me.api.wakeup)(me.mpv, Some(wake), ctx as *const _ as *mut c_void);
        }
        Ok(me)
    }

    fn command(&self, words: &[&CStr]) {
        let mut list: Vec<*const c_char> = words.iter().map(|w| w.as_ptr()).collect();
        list.push(null());
        // SAFETY: a NULL-ended list of NUL-ended strings, which mpv copies
        unsafe { (self.api.command)(self.mpv, 0, list.as_ptr()) };
    }

    fn set(&self, name: &CStr, value: &str) {
        let Ok(value) = CString::new(value) else { return };
        let mut value = value.as_ptr();
        // SAFETY: a string property is given as a pointer to the string's pointer; mpv copies it
        unsafe { (self.api.set)(self.mpv, 0, name.as_ptr(), FORMAT_STRING, &mut value as *mut _ as *mut c_void) };
    }

    /// Runs with the window's OpenGL context current, as all of `mpv_render_*` needs.
    fn draw(&mut self, info: &egui::PaintCallbackInfo, painter: &eframe::egui_glow::Painter) {
        let gl = painter.gl();
        if self.render.is_null() {
            let Some(get) = gl_lookup() else {
                self.trouble = Some("the graphics driver could not be reached".into());
                return;
            };
            let mut init = GlInit { get: gl_function, ctx: get as *mut c_void };
            let mut params = [
                Param { kind: PARAM_API, data: c"opengl".as_ptr() as *mut c_void },
                Param { kind: PARAM_GL_INIT, data: &mut init as *mut _ as *mut c_void },
                Param { kind: 0, data: null_mut() },
            ];
            // SAFETY: the parameters outlive the call, and the context is current
            unsafe {
                if (self.api.render_create)(&mut self.render, self.mpv, params.as_mut_ptr()) < 0 {
                    self.render = null_mut();
                    self.trouble = Some("mpv cannot draw with this graphics driver".into());
                    return;
                }
                (self.api.render_wake)(self.render, Some(wake), self.ctx as *const _ as *mut c_void);
            }
        }
        if let Some(path) = self.waiting.take() {
            self.command(&[c"loadfile", &path]);
        }
        let v = info.viewport_in_pixels();
        let (w, h) = (v.width_px, v.height_px);
        if w <= 0 || h <= 0 {
            return;
        }
        // SAFETY: plain OpenGL on the current context; egui sets its own state again afterwards
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            if self.target.is_none_or(|t| (t.2, t.3) != (w, h)) {
                self.drop_target(gl);
                let (Ok(texture), Ok(fbo)) = (gl.create_texture(), gl.create_framebuffer()) else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    w,
                    h,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
                self.target = Some((fbo, texture, w, h));
            }
            let Some((fbo, ..)) = self.target else { return };
            let mut into = Fbo { fbo: fbo.0.get() as c_int, w, h, format: glow::RGBA8 as c_int };
            let (mut flip, mut block): (c_int, c_int) = (1, 0);
            let mut params = [
                Param { kind: PARAM_GL_FBO, data: &mut into as *mut _ as *mut c_void },
                Param { kind: PARAM_FLIP_Y, data: &mut flip as *mut _ as *mut c_void },
                Param { kind: PARAM_BLOCK, data: &mut block as *mut _ as *mut c_void },
                Param { kind: 0, data: null_mut() },
            ];
            (self.api.render)(self.render, params.as_mut_ptr());
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, painter.intermediate_fbo());
            let (x, y) = (v.left_px, v.from_bottom_px);
            gl.blit_framebuffer(0, 0, w, h, x, y, x + w, y + h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.bind_framebuffer(glow::FRAMEBUFFER, painter.intermediate_fbo());
        }
    }

    fn drop_target(&mut self, gl: &glow::Context) {
        if let Some((fbo, texture, ..)) = self.target.take() {
            // SAFETY: both were made on this context and are used nowhere else
            unsafe {
                gl.delete_framebuffer(fbo);
                gl.delete_texture(texture);
            }
        }
    }
}

pub struct Player {
    engine: Arc<Mutex<Engine>>,
    /// A file is loaded, playing or paused.
    pub on: bool,
    pub paused: bool,
    pub ended: bool,
    pub muted: bool,
    pub volume: f64,
    pub speed: f64,
    pub length: f64,
    /// The video's size as it is shown; zero until its first frame.
    pub size: [f64; 2],
    time: f64,
    at: Instant,
}

impl Player {
    pub fn new(ctx: &egui::Context) -> Result<Self> {
        Ok(Self {
            engine: Arc::new(Mutex::new(Engine::new(ctx)?)),
            on: false,
            paused: false,
            ended: false,
            muted: false,
            volume: 100.0,
            speed: 1.0,
            length: 0.0,
            size: [0.0; 2],
            time: 0.0,
            at: Instant::now(),
        })
    }

    fn engine(&self) -> std::sync::MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn play(&mut self, path: &Path, from: f64, video: bool) {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return };
        let mut e = self.engine();
        e.set(c"start", &format!("{from:.2}"));
        e.set(c"vid", if video { "auto" } else { "no" });
        e.set(c"pause", "no");
        if video {
            e.waiting = Some(path);
        } else {
            e.command(&[c"loadfile", &path]);
        }
        drop(e);
        (self.on, self.paused, self.ended) = (true, false, false);
        (self.time, self.at, self.size) = (from, Instant::now(), [0.0; 2]);
    }

    pub fn stop(&mut self) {
        if std::mem::take(&mut self.on) {
            let mut e = self.engine();
            e.waiting = None;
            e.command(&[c"stop"]);
        }
    }

    pub fn toggle(&mut self) {
        if self.ended {
            self.seek(0.0);
            self.engine().set(c"pause", "no");
        } else {
            self.engine().set(c"pause", if self.paused { "no" } else { "yes" });
        }
    }

    pub fn seek(&mut self, to: f64) {
        let to = to.clamp(0.0, self.length.max(0.0));
        (self.time, self.at) = (to, Instant::now());
        if let Ok(to) = CString::new(format!("{to:.2}")) {
            self.engine().command(&[c"seek", &to, c"absolute+exact"]);
        }
    }

    pub fn set_volume(&mut self, to: f64) {
        self.volume = to.clamp(0.0, 100.0);
        self.engine().set(c"volume", &format!("{:.0}", self.volume));
    }

    pub fn set_muted(&mut self, on: bool) {
        self.muted = on;
        self.engine().set(c"mute", if on { "yes" } else { "no" });
    }

    pub fn set_speed(&mut self, to: f64) {
        self.speed = to;
        self.engine().set(c"speed", &format!("{to}"));
    }

    pub fn next_subtitles(&self) {
        self.engine().command(&[c"cycle", c"sub"]);
    }

    pub fn moving(&self) -> bool {
        self.on && !self.paused && !self.ended
    }

    /// Where it plays now, between the moments mpv reports.
    pub fn now(&self) -> f64 {
        let past = if self.moving() { self.at.elapsed().as_secs_f64().min(0.5) * self.speed } else { 0.0 };
        (self.time + past).min(self.length.max(self.time))
    }

    /// Takes in what mpv reported since the last frame. An error ends the playback.
    pub fn update(&mut self) -> Option<String> {
        let shared = self.engine.clone();
        let mut e = shared.lock().unwrap_or_else(|e| e.into_inner());
        let mut trouble = e.trouble.take();
        loop {
            // SAFETY: the event, and what it points to, lives until the next call
            let event = unsafe { &*(e.api.wait)(e.mpv, 0.0) };
            match event.id {
                EVENT_NONE => break,
                EVENT_START_FILE => self.ended = false,
                EVENT_END_FILE if !event.data.is_null() => {
                    // SAFETY: this event carries an `mpv_event_end_file`
                    let end = unsafe { &*(event.data as *const EndFile) };
                    match end.reason {
                        END_EOF => self.ended = true,
                        END_QUIT => self.on = false,
                        END_ERROR => {
                            // SAFETY: mpv returns a string that is never freed
                            let why = unsafe { CStr::from_ptr((e.api.error)(end.error)) };
                            trouble = Some(why.to_string_lossy().into_owned());
                        }
                        _ => {}
                    }
                }
                EVENT_PROPERTY if !event.data.is_null() => {
                    // SAFETY: this event carries an `mpv_event_property`, its data in the format asked for
                    unsafe {
                        let p = &*(event.data as *const Property);
                        if p.data.is_null() {
                            continue;
                        }
                        let name = CStr::from_ptr(p.name);
                        match p.format {
                            FORMAT_DOUBLE => self.number(name, *(p.data as *const f64)),
                            FORMAT_FLAG => self.flag(name, *(p.data as *const c_int) != 0),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if trouble.is_some() {
            self.on = false;
        }
        trouble
    }

    fn number(&mut self, name: &CStr, v: f64) {
        match name.to_bytes() {
            b"time-pos" => (self.time, self.at) = (v, Instant::now()),
            b"duration" => self.length = v,
            b"volume" => self.volume = v,
            b"speed" => self.speed = v,
            b"dwidth" => self.size[0] = v,
            b"dheight" => self.size[1] = v,
            _ => {}
        }
    }

    fn flag(&mut self, name: &CStr, v: bool) {
        match name.to_bytes() {
            b"pause" => self.paused = v,
            b"mute" => self.muted = v,
            b"eof-reached" => self.ended = v,
            _ => {}
        }
    }

    /// The video, drawn into `rect` when the window is painted.
    pub fn picture(&self, rect: Rect) -> egui::PaintCallback {
        let engine = self.engine.clone();
        let draw = move |info: egui::PaintCallbackInfo, painter: &eframe::egui_glow::Painter| {
            engine.lock().unwrap_or_else(|e| e.into_inner()).draw(&info, painter);
        };
        egui::PaintCallback { rect, callback: Arc::new(CallbackFn::new(draw)) }
    }

    /// Must run while the window's OpenGL context still exists.
    pub fn close(self, gl: &glow::Context) {
        let mut e = self.engine();
        e.drop_target(gl);
        // SAFETY: the drawing side goes first, as mpv demands; neither handle is used after this
        unsafe {
            if !e.render.is_null() {
                (e.api.render_free)(e.render);
            }
            (e.api.destroy)(e.mpv);
        }
    }
}
