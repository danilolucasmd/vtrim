mod config;
mod export;
mod marks;
mod mpv;
mod thumbs;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, FontId, Key, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    TextureId, Vec2, pos2, vec2,
};
use eframe::glow::{self, HasContext};

use marks::{Marks, Range};
use mpv::Mpv;
use thumbs::Thumbs;

fn pad() -> f32 {
    config::get().timeline.padding
}

fn strip_h() -> f32 {
    config::get().timeline.height
}

fn radius() -> u8 {
    config::get().timeline.corner_radius
}

fn accent() -> Color32 {
    config::get().timeline.accent
}

fn zoom_step() -> f64 {
    config::get().timeline.zoom_step
}

/// A key press as the keymap sees it: typed text, or a named key with its modifiers.
#[derive(Clone, Copy)]
enum Press {
    Char(char),
    Key(Key, egui::Modifiers),
}

fn lookup<A: Copy>(bindings: &[(config::KeySpec, A)], press: Press) -> Option<A> {
    bindings.iter().find_map(|(spec, action)| {
        let hit = match (press, spec) {
            (Press::Char(c), config::KeySpec::Char(k)) => c == *k,
            (Press::Key(key, mods), spec) => spec.matches_key(key, mods),
            _ => false,
        };
        hit.then_some(*action)
    })
}
const PANEL: Color32 = Color32::from_rgba_premultiplied(18, 18, 20, 235);

fn main() -> eframe::Result {
    let Some(arg) = std::env::args_os().nth(1) else {
        eprintln!("usage: vtrim <video>");
        std::process::exit(2);
    };
    let path = PathBuf::from(arg);
    if !path.is_file() {
        eprintln!("vtrim: {}: no such file", path.display());
        std::process::exit(1);
    }
    let path = path.canonicalize().unwrap_or(path);
    let config_errors = config::load();
    for e in &config_errors {
        eprintln!("vtrim: config: {e}");
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title(&path))
            .with_app_id("vtrim")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([480.0, 300.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("vtrim", options, Box::new(move |cc| Ok(Box::new(App::new(cc, path, config_errors)?))))
}

fn title(path: &Path) -> String {
    format!("vtrim · {}", path.file_name().unwrap_or_default().to_string_lossy())
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Visual { anchor: f64 },
    Insert { index: usize, start: bool },
}

enum Drag {
    Scrub,
    Edge { index: usize, start_side: bool },
    Create { anchor: f64 },
}

enum ExportMsg {
    Progress(String),
    Done(Result<PathBuf, String>),
}

struct Confirm {
    sibling: PathBuf,
    overwrite: bool,
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

struct Gl {
    fbo: glow::Framebuffer,
    tex: glow::Texture,
    id: TextureId,
    size: [i32; 2],
}

struct App {
    mpv: Mpv,
    gl: Option<Gl>,
    path: PathBuf,
    duration: f64,
    pos: f64,
    paused: bool,
    fps: f64,
    aspect: f64,
    seeking: bool,
    marks: Marks,
    mode: Mode,
    /// Set on load until the duration is known and the whole video becomes the first selection.
    fresh: bool,
    zoom: f64,
    view_start: f64,
    followed_pos: f64,
    thumbs: Thumbs,
    thumb_key: (u64, u64),
    confirm: Option<Confirm>,
    help: bool,
    /// While h/l is held: whether playback resumes on release, and when the playhead last moved.
    slide: Option<(bool, Instant)>,
    export: Option<(Receiver<ExportMsg>, String)>,
    toast: Option<Toast>,
    drag: Option<Drag>,
    drag_preview: Option<Range>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, path: PathBuf, config_errors: Vec<String>) -> Result<Self, String> {
        let get_proc = cc.get_proc_address.clone().ok_or("no OpenGL context")?;
        let ctx = cc.egui_ctx.clone();
        let mpv = Mpv::new(&*get_proc, move || ctx.request_repaint())?;
        mpv.command(&["loadfile", &path.to_string_lossy()]);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Ok(App {
            mpv,
            gl: None,
            path,
            duration: 0.0,
            pos: 0.0,
            paused: true,
            fps: 30.0,
            aspect: 16.0 / 9.0,
            seeking: false,
            marks: Marks::default(),
            mode: Mode::Normal,
            fresh: true,
            zoom: 1.0,
            view_start: 0.0,
            followed_pos: 0.0,
            thumbs: Thumbs::new(&cc.egui_ctx),
            thumb_key: (0, 0),
            confirm: None,
            help: false,
            slide: None,
            export: None,
            toast: config_errors.first().map(|e| Toast {
                text: format!("Config error, using defaults: {e}"),
                error: true,
                at: Instant::now(),
            }),
            drag: None,
            drag_preview: None,
        })
    }

    fn poll_mpv(&mut self, ctx: &egui::Context) {
        while let Some(ev) = self.mpv.poll_event() {
            match ev {
                mpv::Event::FileLoaded => {
                    self.duration = self.mpv.get_double("duration").unwrap_or(0.0);
                    self.pos = 0.0;
                    self.marks.reset(Vec::new());
                    self.mode = Mode::Normal;
                    self.fresh = true;
                    self.zoom = 1.0;
                    self.view_start = 0.0;
                    self.thumb_key = (0, 0);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(title(&self.path)));
                }
                mpv::Event::PlaybackRestart => self.seeking = false,
                mpv::Event::Double(name, v) => match name.as_str() {
                    // While paused the playhead keeps the exact time it was moved to: mpv reports
                    // the shown frame's time, which can sit just before a selection's start.
                    "time-pos" if !self.seeking && self.slide.is_none() && !self.paused => self.pos = v,
                    "duration" => self.duration = v,
                    "container-fps" if v > 0.0 => self.fps = v,
                    "video-params/aspect" if v > 0.0 => self.aspect = v,
                    _ => {}
                },
                mpv::Event::Flag(name, v) if name == "pause" => self.paused = v,
                mpv::Event::Shutdown => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                _ => {}
            }
        }
        if self.fresh && self.duration > 0.0 {
            self.fresh = false;
            self.marks.reset(vec![Range::new(0.0, self.duration)]);
        }
    }

    fn seek(&mut self, t: f64) {
        let t = t.clamp(0.0, self.duration.max(0.0));
        self.pos = t;
        self.seeking = true;
        self.mpv.command(&["seek", &format!("{t:.6}"), "absolute+exact"]);
    }

    fn view_len(&self) -> f64 {
        (self.duration / self.zoom).max(1e-6)
    }

    fn max_zoom(&self) -> f64 {
        (self.duration / (20.0 / self.fps)).max(1.0)
    }

    fn set_zoom(&mut self, zoom: f64) {
        self.zoom = zoom.clamp(1.0, self.max_zoom());
        self.center_view();
    }

    fn center_view(&mut self) {
        let len = self.view_len();
        self.view_start = (self.pos - len / 2.0).clamp(0.0, (self.duration - len).max(0.0));
    }

    fn pan(&mut self, seconds: f64) {
        let len = self.view_len();
        self.view_start = (self.view_start + seconds).clamp(0.0, (self.duration - len).max(0.0));
    }

    fn frame_dur(&self) -> f64 {
        1.0 / self.fps
    }

    fn end_visual(&mut self) {
        if let Mode::Visual { anchor } = self.mode {
            self.mode = Mode::Normal;
            self.marks.add(Range::new(anchor, self.pos));
        }
    }

    /// Where the playhead sits while editing an edge: the first kept frame, or the last one.
    fn edge_view(&self, index: usize, start: bool) -> f64 {
        let r = self.marks.ranges()[index];
        if start { r.start } else { (r.end - self.frame_dur()).max(r.start) }
    }

    /// The selection under the playhead, allowing half a frame of slack on either side.
    fn selection_at_playhead(&self) -> Option<usize> {
        let slack = self.frame_dur() / 2.0;
        self.marks.index_at(self.pos).or_else(|| {
            self.marks.index_at(self.pos + slack).or_else(|| self.marks.index_at(self.pos - slack))
        })
    }

    fn enter_insert(&mut self) {
        let Some(index) = self.selection_at_playhead() else {
            self.toast("No selection under the playhead", true);
            return;
        };
        self.mpv.set_pause(true);
        self.marks.begin_edit();
        self.edit_edge(index, true);
    }

    fn edit_edge(&mut self, index: usize, start: bool) {
        self.mode = Mode::Insert { index, start };
        self.seek(self.edge_view(index, start));
    }

    fn exit_insert(&mut self) {
        if let Mode::Insert { .. } = self.mode {
            self.marks.end_edit();
            self.mode = Mode::Normal;
        }
    }

    /// End of the kept run containing `t` (touching selections count as one), if `t` is kept.
    fn kept_until(&self, t: f64) -> Option<f64> {
        let ranges = self.marks.ranges();
        let i = self.marks.index_at(t)?;
        let mut end = ranges[i].end;
        for r in &ranges[i + 1..] {
            if r.start > end + 1e-6 {
                break;
            }
            end = r.end;
        }
        Some(end)
    }

    /// Where playback should continue from `t`: `t` itself if kept, else the next selection.
    fn playable_from(&self, t: f64) -> Option<f64> {
        let fd = self.frame_dur();
        // The frame mpv lands on can start just before the selection it was sent to.
        match self.kept_until(t).or_else(|| self.kept_until(t + fd / 2.0)) {
            Some(end) if t + 1.5 * fd < end => Some(t),
            _ => self.marks.ranges().iter().map(|r| r.start).find(|&s| s > t + fd / 2.0),
        }
    }

    fn play_pause(&mut self) {
        let skip = config::get().playback.skip_cut_parts;
        if skip && self.paused && !self.marks.is_empty() && !matches!(self.mode, Mode::Visual { .. }) {
            let first = self.marks.ranges()[0].start;
            let target = self.playable_from(self.pos).unwrap_or(first);
            if target != self.pos {
                self.seek(target);
            }
        }
        self.mpv.command(&["cycle", "pause"]);
    }

    /// While playing, cut parts are skipped; after the last selection playback stops.
    fn skip_cut_parts(&mut self) {
        if !config::get().playback.skip_cut_parts {
            return;
        }
        let busy = self.paused || self.seeking || self.slide.is_some() || self.drag.is_some();
        if busy || self.marks.is_empty() || matches!(self.mode, Mode::Visual { .. }) {
            return;
        }
        match self.playable_from(self.pos) {
            Some(t) if t == self.pos => {}
            Some(t) => self.seek(t),
            None => self.mpv.set_pause(true),
        }
    }

    fn jump_selection(&mut self, forward: bool) {
        let eps = self.frame_dur() / 2.0;
        let pos = self.pos;
        let mut starts = self.marks.ranges().iter().map(|r| r.start);
        let target = if forward { starts.find(|&s| s > pos + eps) } else { starts.rev().find(|&s| s < pos - eps) };
        if let Some(t) = target {
            self.seek(t);
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast { text: text.into(), error, at: Instant::now() });
    }

    fn ask_save(&mut self) {
        let eps = self.frame_dur() / 2.0;
        match self.marks.ranges() {
            [] => return self.toast("Nothing selected: press v to select what to keep", true),
            [r] if r.start <= eps && r.end >= self.duration - eps => {
                return self.toast("Nothing trimmed yet", true);
            }
            _ => {}
        }
        self.confirm = Some(Confirm { sibling: export::sibling_path(&self.path), overwrite: config::get().save.default == config::SaveChoice::Override });
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(confirm) = self.confirm.take() else { return };
        let target = if confirm.overwrite { self.path.clone() } else { confirm.sibling };
        let input = self.path.clone();
        let ranges = self.marks.ranges().to_vec();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        self.mpv.set_pause(true);
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let progress = move |s: String| {
                let _ = progress_tx.send(ExportMsg::Progress(s));
                progress_ctx.request_repaint();
            };
            let tmp = export::temp_output(&target);
            let result = export::export(&input, &tmp, &ranges, &progress)
                .and_then(|()| std::fs::rename(&tmp, &target).map_err(|e| e.to_string()))
                .map(|()| target);
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            let _ = tx.send(ExportMsg::Done(result));
            ctx.request_repaint();
        });
        self.export = Some((rx, "Starting".into()));
    }

    fn poll_export(&mut self) {
        let Some((rx, status)) = &mut self.export else { return };
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ExportMsg::Progress(s) => *status = s,
                ExportMsg::Done(result) => {
                    self.export = None;
                    match result {
                        Ok(path) => {
                            self.toast(format!("Saved {}", path.file_name().unwrap_or_default().to_string_lossy()), false);
                            self.mpv.command(&["loadfile", &path.to_string_lossy()]);
                            self.path = path;
                        }
                        Err(e) => self.toast(format!("Save failed: {e}"), true),
                    }
                    return;
                }
            }
        }
    }

    fn copy_to_clipboard(&mut self) {
        let uri = file_uri(&self.path);
        let result = std::process::Command::new("wl-copy")
            .args(["--type", "text/uri-list"])
            .arg(&uri)
            .status()
            .or_else(|_| {
                use std::io::Write;
                let mut child = std::process::Command::new("xclip")
                    .args(["-selection", "clipboard", "-t", "text/uri-list"])
                    .stdin(std::process::Stdio::piped())
                    .spawn()?;
                child.stdin.take().unwrap().write_all(uri.as_bytes())?;
                child.wait()
            });
        match result {
            Ok(s) if s.success() => self.toast("Copied video to clipboard", false),
            _ => self.toast("Copy failed: install wl-clipboard", true),
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            if self.export.is_some() {
                continue;
            }
            match ev {
                Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
                    self.on_press(ctx, Press::Key(key, modifiers));
                }
                Event::Text(text) => {
                    if ctx.input(|i| i.modifiers.ctrl || i.modifiers.alt) {
                        continue;
                    }
                    for c in text.chars() {
                        self.on_press(ctx, Press::Char(c));
                    }
                }
                _ => {}
            }
        }
    }

    fn on_press(&mut self, ctx: &egui::Context, press: Press) {
        use config::{Insert, Normal, Prompt, Visual};
        let keys = config::bindings();
        if self.help {
            let close = matches!(lookup(&keys.normal, press), Some(Normal::Help))
                || matches!(press, Press::Char('q') | Press::Key(Key::Escape, _));
            self.help &= !close;
            return;
        }
        if let Some(confirm) = &mut self.confirm {
            match lookup(&keys.prompt, press) {
                Some(Prompt::Up) => confirm.overwrite = true,
                Some(Prompt::Down) => confirm.overwrite = false,
                Some(Prompt::Confirm) => self.start_export(ctx),
                Some(Prompt::Cancel) => self.confirm = None,
                None => {}
            }
            return;
        }
        match lookup(&keys.normal, press) {
            Some(Normal::ZoomIn) => return self.set_zoom(self.zoom * zoom_step()),
            Some(Normal::ZoomOut) => return self.set_zoom(self.zoom / zoom_step()),
            _ => {}
        }
        match self.mode {
            Mode::Visual { .. } => match lookup(&keys.visual, press) {
                Some(Visual::PlayPause) => self.play_pause(),
                Some(Visual::Keep) => self.end_visual(),
                Some(Visual::Cancel) => self.mode = Mode::Normal,
                None => {}
            },
            Mode::Insert { index, .. } => match lookup(&keys.insert, press) {
                Some(Insert::StartEdge) => self.edit_edge(index, true),
                Some(Insert::EndEdge) => self.edit_edge(index, false),
                Some(Insert::Exit) => self.exit_insert(),
                None => {}
            },
            Mode::Normal => match lookup(&keys.normal, press) {
                Some(Normal::PlayPause) => self.play_pause(),
                Some(Normal::Visual) => self.mode = Mode::Visual { anchor: self.pos },
                Some(Normal::Insert) => self.enter_insert(),
                Some(Normal::Split) => {
                    if !self.marks.split(self.pos, self.frame_dur()) {
                        self.toast("Move the playhead inside a selection to split it", true);
                    }
                }
                Some(Normal::NextSelection) => self.jump_selection(true),
                Some(Normal::PrevSelection) => self.jump_selection(false),
                Some(Normal::VideoStart) => self.seek(0.0),
                Some(Normal::VideoEnd) => self.seek(self.duration),
                Some(Normal::Delete) => {
                    let at = self.selection_at_playhead().map(|i| self.marks.ranges()[i].start);
                    if !at.is_some_and(|t| self.marks.remove_at(t)) {
                        self.toast("No selection under the playhead", true);
                    }
                }
                Some(Normal::Undo) => {
                    if !self.marks.undo() {
                        self.toast("Already at oldest change", true);
                    }
                }
                Some(Normal::Redo) => {
                    if !self.marks.redo() {
                        self.toast("Already at newest change", true);
                    }
                }
                Some(Normal::Save) => self.ask_save(),
                Some(Normal::Copy) => self.copy_to_clipboard(),
                Some(Normal::Help) => self.help = true,
                Some(Normal::SlideLeft | Normal::SlideRight | Normal::ZoomIn | Normal::ZoomOut) | None => {}
            },
        }
    }

    fn render_video(&mut self, frame: &mut eframe::Frame, size: [i32; 2]) {
        let Some(gl) = frame.gl().cloned() else { return };
        let mut force = false;
        if self.gl.is_none() {
            unsafe {
                let tex = gl.create_texture().expect("texture");
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
                let fbo = gl.create_framebuffer().expect("framebuffer");
                let id = frame.register_native_glow_texture(tex);
                self.gl = Some(Gl { fbo, tex, id, size: [0, 0] });
            }
        }
        let g = self.gl.as_mut().unwrap();
        if g.size != size {
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(g.tex));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    size[0],
                    size[1],
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(g.fbo));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(g.tex), 0);
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            g.size = size;
            force = true;
        }
        if self.mpv.needs_render() || force {
            self.mpv.render(g.fbo.0.get(), size[0], size[1]);
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.use_program(None);
                gl.bind_vertex_array(None);
                gl.active_texture(glow::TEXTURE0);
            }
        }
    }

    /// Holding h/l slides the playhead (in insert mode: the active edge, or with shift the whole
    /// selection) across a third of the visible timeline per second.
    fn slide(&mut self, ctx: &egui::Context) {
        let (dir, shift) = ctx.input(|i| {
            let dir = if i.modifiers.ctrl || i.modifiers.alt {
                0.0
            } else {
                let keys = config::bindings();
                let held = |ks: &[Key]| f64::from(ks.iter().any(|k| i.key_down(*k)) as u8);
                held(&keys.slide_right) - held(&keys.slide_left)
            };
            (dir, i.modifiers.shift)
        });
        let blocked = self.confirm.is_some() || self.export.is_some() || self.duration <= 0.0;
        if dir != 0.0 && !blocked {
            let now = Instant::now();
            let (resume, last) = match self.slide {
                Some(state) => state,
                None => {
                    self.mpv.set_pause(true);
                    (!self.paused, now - Duration::from_millis(16))
                }
            };
            let dt = now.duration_since(last).as_secs_f64().min(0.1);
            self.slide = Some((resume, now));
            let delta = dir * self.view_len() / config::get().playback.slide_seconds.max(0.1) * dt;
            if let Mode::Insert { index, start } = self.mode
                && shift
            {
                self.marks.shift(index, delta, self.duration);
                self.seek(self.edge_view(index, start));
            } else if let Mode::Insert { index, start } = self.mode {
                let r = self.marks.ranges()[index];
                let edge = if start { r.start } else { r.end };
                self.marks.set_edge(index, start, edge + delta, self.frame_dur(), self.duration);
                self.seek(self.edge_view(index, start));
            } else {
                self.seek(self.pos + delta);
            }
            ctx.request_repaint();
        } else if let Some((resume, _)) = self.slide.take() {
            self.seek(self.pos);
            if resume {
                self.mpv.set_pause(false);
            }
        }
    }

    fn follow_playhead(&mut self) {
        let len = self.view_len();
        if self.slide.is_some() {
            let max_start = (self.duration - len).max(0.0);
            if self.pos > self.view_start + 0.9 * len {
                self.view_start = (self.pos - 0.9 * len).clamp(0.0, max_start);
            } else if self.pos < self.view_start + 0.1 * len {
                self.view_start = (self.pos - 0.1 * len).clamp(0.0, max_start);
            }
        } else if self.pos != self.followed_pos && self.drag.is_none() {
            if self.pos < self.view_start || self.pos > self.view_start + len {
                self.center_view();
            }
        }
        self.followed_pos = self.pos;
    }

    fn time_at(&self, rect: Rect, x: f32) -> f64 {
        let f = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
        (self.view_start + f * self.view_len()).clamp(0.0, self.duration)
    }

    fn x_at(&self, rect: Rect, t: f64) -> f32 {
        rect.left() + ((t - self.view_start) / self.view_len()) as f32 * rect.width()
    }

    fn timeline_input(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let resp = ui.interact(rect.expand2(vec2(0.0, 8.0)), ui.scope_id().with("timeline"), Sense::click_and_drag());
        let edge_hit = |app: &App, x: f32| -> Option<(usize, bool)> {
            app.marks.ranges().iter().enumerate().find_map(|(i, r)| {
                if (app.x_at(rect, r.start) - x).abs() < 6.0 {
                    Some((i, true))
                } else if (app.x_at(rect, r.end) - x).abs() < 6.0 {
                    Some((i, false))
                } else {
                    None
                }
            })
        };
        if let Some(p) = resp.hover_pos()
            && (edge_hit(self, p.x).is_some() || matches!(self.drag, Some(Drag::Edge { .. })))
        {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        if resp.drag_started()
            && let Some(origin) = ui.ctx().input(|i| i.pointer.press_origin())
        {
            let shift = ui.ctx().input(|i| i.modifiers.shift);
            let drag = match edge_hit(self, origin.x) {
                Some((index, start_side)) if !shift => Drag::Edge { index, start_side },
                _ if shift => Drag::Create { anchor: self.time_at(rect, origin.x) },
                _ => Drag::Scrub,
            };
            if !matches!(drag, Drag::Scrub) {
                self.exit_insert();
            }
            if matches!(drag, Drag::Edge { .. }) {
                self.marks.begin_edit();
            }
            self.drag = Some(drag);
        }
        if let Some(p) = resp.interact_pointer_pos() {
            let t = self.time_at(rect, p.x);
            match self.drag {
                Some(Drag::Scrub) => {
                    if (t - self.pos).abs() > 1e-4 {
                        self.seek(t);
                    }
                }
                Some(Drag::Edge { index, start_side }) => {
                    self.marks.set_edge(index, start_side, t, self.frame_dur(), self.duration);
                }
                Some(Drag::Create { anchor }) => self.drag_preview = Some(Range::new(anchor, t)),
                None => {}
            }
        }
        if resp.drag_stopped() {
            match (self.drag.take(), self.drag_preview.take()) {
                (Some(Drag::Edge { .. }), _) => self.marks.end_edit(),
                (Some(Drag::Create { .. }), Some(r)) => self.marks.add(r),
                _ => {}
            }
        }
        if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.seek(self.time_at(rect, p.x));
        }
        if resp.hovered() {
            let (scroll, shift) = ui.ctx().input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
            if shift || scroll.x.abs() > scroll.y.abs() {
                let d = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                self.pan(-(d / rect.width()) as f64 * self.view_len());
            } else if scroll.y != 0.0 {
                self.set_zoom(self.zoom * zoom_step().powf((scroll.y / 50.0).clamp(-1.0, 1.0) as f64));
            }
        }
    }

    /// Ranges to show as kept, including the in-progress selection.
    fn shown_ranges(&self) -> (Vec<Range>, Option<Range>) {
        let selection = match (self.mode, &self.drag) {
            (Mode::Visual { anchor }, _) => Some(Range::new(anchor, self.pos)),
            (_, Some(Drag::Create { .. })) => self.drag_preview,
            _ => None,
        };
        match selection {
            Some(s) if s.len() > 0.0 => (self.marks.preview(s), Some(s)),
            _ => (self.marks.ranges().to_vec(), selection),
        }
    }

    fn paint_timeline(&mut self, painter: &egui::Painter, rect: Rect, ppp: f32) {
        let radius = CornerRadius::same(radius());
        painter.rect_filled(rect, radius, Color32::from_gray(28));
        if self.duration <= 0.0 {
            return;
        }
        self.paint_thumbs(painter, rect, ppp);

        let (kept, selection) = self.shown_ranges();
        let view_end = self.view_start + self.view_len();
        if !kept.is_empty() {
            let mut gaps = Vec::new();
            let mut cursor = self.view_start;
            for r in &kept {
                if r.start > cursor {
                    gaps.push((cursor, r.start.min(view_end)));
                }
                cursor = cursor.max(r.end);
            }
            if cursor < view_end {
                gaps.push((cursor, view_end));
            }
            for (a, b) in gaps {
                if b > a {
                    let x0 = self.x_at(rect, a).max(rect.left());
                    let x1 = self.x_at(rect, b).min(rect.right());
                    let r = Rect::from_x_y_ranges(x0..=x1, rect.y_range());
                    painter.rect_filled(r, edge_radius(r, rect), Color32::from_black_alpha(170));
                }
            }
            for r in &kept {
                let x0 = self.x_at(rect, r.start);
                let x1 = self.x_at(rect, r.end);
                if x1 < rect.left() || x0 > rect.right() {
                    continue;
                }
                let r = Rect::from_x_y_ranges(x0.max(rect.left())..=x1.min(rect.right()), rect.y_range());
                let inset = |edge: f32, outer: f32| if (edge - outer).abs() < 0.5 { 0.0 } else { 1.5 };
                let r = Rect::from_x_y_ranges(
                    r.left() + inset(r.left(), rect.left())..=r.right() - inset(r.right(), rect.right()),
                    rect.y_range(),
                );
                painter.rect_stroke(r, edge_radius(r, rect), Stroke::new(2.5, accent()), StrokeKind::Inside);
            }
        }
        if let Some(s) = selection {
            let r = Rect::from_x_y_ranges(
                self.x_at(rect, s.start).max(rect.left())..=self.x_at(rect, s.end).min(rect.right()),
                rect.y_range(),
            );
            if r.width() > 0.0 {
                painter.rect_filled(r, edge_radius(r, rect), accent().gamma_multiply(0.25));
            }
        }

        let x = self.x_at(rect, self.pos);
        if x >= rect.left() - 1.0 && x <= rect.right() + 1.0 {
            let top = rect.top() - 6.0;
            painter.line_segment([pos2(x, top), pos2(x, rect.bottom() + 6.0)], Stroke::new(3.0, Color32::from_black_alpha(120)));
            painter.line_segment([pos2(x, top), pos2(x, rect.bottom() + 6.0)], Stroke::new(2.0, Color32::WHITE));
            painter.circle_filled(pos2(x, top), 5.0, Color32::WHITE);
        }

        if let Mode::Insert { index, start } = self.mode
            && let Some(r) = self.marks.ranges().get(index)
        {
            let x = self.x_at(rect, if start { r.start } else { r.end });
            let bar = Rect::from_x_y_ranges(x - 2.5..=x + 2.5, rect.top() - 8.0..=rect.bottom() + 8.0);
            painter.rect_filled(bar.expand(1.5), CornerRadius::same(3), Color32::from_black_alpha(160));
            painter.rect_filled(bar, CornerRadius::same(2), accent());
        }
    }

    fn paint_thumbs(&mut self, painter: &egui::Painter, rect: Rect, ppp: f32) {
        let h = (strip_h() * ppp).round() as usize;
        let w = ((h as f64 * self.aspect).round() as usize).max(2) & !1;
        let key = (self.aspect.to_bits(), (h as u64) << 32 | self.duration.to_bits() >> 32);
        if self.thumb_key != key {
            self.thumb_key = key;
            self.thumbs.reset(Some(self.path.clone()), [w, h]);
        }
        let tile_w = self.thumbs.size()[0] as f32 / ppp;
        let pps = rect.width() as f64 / self.view_len();
        let base_dt = self.duration / 8.0;
        let ideal_dt = tile_w as f64 / pps;
        let level = (base_dt / ideal_dt).log2().ceil().clamp(0.0, 24.0) as u32;
        let dt = base_dt / f64::from(1u32 << level);
        let view_end = self.view_start + self.view_len();
        let first = (self.view_start / dt).floor() as u64;
        let last = ((view_end.min(self.duration) / dt).ceil() as u64).max(first + 1);

        let mut wanted = Vec::new();
        for i in first..last {
            let a = i as f64 * dt;
            let b = ((i + 1) as f64 * dt).min(self.duration);
            let center = (a + b) / 2.0;
            wanted.push(((level, i), center));
            let x0 = self.x_at(rect, a).max(rect.left());
            let x1 = self.x_at(rect, b).min(rect.right());
            if x1 <= x0 {
                continue;
            }
            let cell = Rect::from_x_y_ranges(x0..=x1, rect.y_range());
            let found = (0..=level).rev().find_map(|l| self.thumbs.get((l, i >> (level - l))));
            let Some(tex) = found else { continue };
            let img_left = self.x_at(rect, center) - tile_w / 2.0;
            let uv = Rect::from_min_max(
                pos2(((x0 - img_left) / tile_w).clamp(0.0, 1.0), 0.0),
                pos2(((x1 - img_left) / tile_w).clamp(0.0, 1.0), 1.0),
            );
            let shape = egui::epaint::RectShape::filled(cell, edge_radius(cell, rect), Color32::WHITE).with_texture(tex.id(), uv);
            painter.add(Shape::Rect(shape));
        }
        let center_x = self.pos;
        wanted.sort_by(|a, b| (a.1 - center_x).abs().total_cmp(&(b.1 - center_x).abs()));
        for i in 0..8u64 {
            wanted.push(((0, i), (i as f64 + 0.5) * base_dt));
        }
        self.thumbs.request(&wanted);
    }

    fn paint_hud(&self, painter: &egui::Painter, rect: Rect) {
        let y = rect.top() - 14.0;
        let mono = FontId::monospace(14.0);
        let mut right = format!("{} / {}", fmt_time(self.pos), fmt_time(self.duration));
        if self.zoom > 1.001 {
            right = format!("{:.1}x   {right}", self.zoom);
        }
        shadow_text(painter, pos2(rect.right(), y), Align2::RIGHT_BOTTOM, &right, mono.clone(), Color32::WHITE);
        let left = if let Mode::Visual { .. } = self.mode {
            Some(("-- VISUAL --".to_string(), accent()))
        } else if let Mode::Insert { .. } = self.mode {
            Some(("-- INSERT --".to_string(), accent()))
        } else if !self.marks.is_empty() {
            let n = self.marks.ranges().len();
            Some((
                format!("{n} {} · {}", if n == 1 { "clip" } else { "clips" }, fmt_time(self.marks.total())),
                Color32::from_gray(220),
            ))
        } else {
            None
        };
        if let Some((text, color)) = left {
            shadow_text(painter, pos2(rect.left(), y), Align2::LEFT_BOTTOM, &text, mono, color);
        }
    }

    fn paint_dialogs(&mut self, ui: &mut egui::Ui, screen: Rect) {
        let painter = ui.painter().clone();
        if let Some((_, status)) = &self.export {
            painter.rect_filled(screen, 0, Color32::from_black_alpha(140));
            let r = Rect::from_center_size(screen.center(), vec2(320.0, 90.0));
            painter.rect_filled(r, CornerRadius::same(radius()), PANEL);
            let t = ui.ctx().input(|i| i.time);
            let dots = ".".repeat((t * 3.0) as usize % 4);
            painter.text(r.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, format!("Saving{dots}"), FontId::proportional(18.0), Color32::WHITE);
            painter.text(r.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, status, FontId::proportional(14.0), Color32::from_gray(170));
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            return;
        }
        let Some(confirm) = &self.confirm else { return };
        painter.rect_filled(screen, 0, Color32::from_black_alpha(140));
        let n = self.marks.ranges().len();
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let options = [
            (true, format!("Override {}", name(&self.path))),
            (false, format!("Save as {}", name(&confirm.sibling))),
        ];
        let selected = confirm.overwrite;
        let row_h = 36.0;
        let width = 440.0f32.min(screen.width() - 2.0 * pad());
        let r = Rect::from_center_size(screen.center(), vec2(width, 64.0 + row_h * options.len() as f32 + 8.0));
        painter.rect_filled(r, CornerRadius::same(radius()), PANEL);
        painter.text(
            r.left_top() + vec2(20.0, 24.0),
            Align2::LEFT_CENTER,
            format!("Save {n} {} · {}", if n == 1 { "clip" } else { "clips" }, fmt_time(self.marks.total())),
            FontId::proportional(18.0),
            Color32::WHITE,
        );
        let mut hovered = None;
        let mut clicked = None;
        for (i, (overwrite, label)) in options.into_iter().enumerate() {
            let row = Rect::from_min_size(r.left_top() + vec2(10.0, 52.0 + i as f32 * row_h), vec2(width - 20.0, row_h - 4.0));
            let resp = ui.interact(row, ui.scope_id().with(("save-option", i)), Sense::click());
            if resp.hovered() && ui.ctx().input(|i| i.pointer.delta() != Vec2::ZERO) {
                hovered = Some(overwrite);
            }
            if resp.clicked() {
                clicked = Some(overwrite);
            }
            let active = overwrite == selected;
            if active {
                painter.rect_filled(row, CornerRadius::same(6), Color32::from_white_alpha(18));
                let bar = Rect::from_min_size(row.left_top() + vec2(0.0, 6.0), vec2(3.0, row.height() - 12.0));
                painter.rect_filled(bar, CornerRadius::same(2), accent());
            }
            let color = if active { Color32::WHITE } else { Color32::from_gray(150) };
            painter.text(pos2(row.left() + 16.0, row.center().y), Align2::LEFT_CENTER, label, FontId::proportional(15.0), color);
        }
        if let (Some(overwrite), Some(confirm)) = (clicked.or(hovered), &mut self.confirm) {
            confirm.overwrite = overwrite;
        }
        if clicked.is_some() {
            self.start_export(ui.ctx());
        }
    }

    fn paint_help(&self, ui: &egui::Ui, screen: Rect) {
        use config::{Insert, Normal, Prompt, Visual};
        if !self.help {
            return;
        }
        fn rows<A: Copy + PartialEq>(bindings: &[(config::KeySpec, A)], all: &[A], describe: fn(A) -> &'static str) -> Vec<(Vec<String>, String)> {
            all.iter()
                .map(|&a| {
                    let keys = bindings.iter().filter(|(_, b)| *b == a).map(|(k, _)| k.label()).collect();
                    (keys, describe(a).to_string())
                })
                .filter(|(keys, _): &(Vec<String>, String)| !keys.is_empty())
                .collect()
        }
        let keys = config::bindings();
        let mut insert = rows(&keys.insert, Insert::ALL, Insert::describe);
        let slide: Vec<String> = keys
            .normal
            .iter()
            .filter(|(_, a)| matches!(a, Normal::SlideLeft | Normal::SlideRight))
            .map(|(k, _)| k.label())
            .collect();
        insert.insert(0, (slide.clone(), "Move the edge (hold)".into()));
        insert.insert(1, (slide.iter().map(|k| format!("shift+{k}")).collect(), "Move the whole selection (hold)".into()));
        let sections = [
            ("Normal", rows(&keys.normal, Normal::ALL, Normal::describe)),
            ("Visual", rows(&keys.visual, Visual::ALL, Visual::describe)),
            ("Insert", insert),
            ("Save prompt", rows(&keys.prompt, Prompt::ALL, Prompt::describe)),
        ];

        let painter = ui.painter();
        let (row_h, head_h, col_w, gap) = (24.0, 34.0, 380.0, 28.0);
        let two_columns = screen.width() >= 2.0 * col_w + gap + 4.0 * pad();
        let height = |list: &[(&str, Vec<(Vec<String>, String)>)]| -> f32 {
            list.iter().map(|(_, r)| head_h + r.len() as f32 * row_h + 10.0).sum()
        };
        let columns: Vec<&[(&str, Vec<(Vec<String>, String)>)]> =
            if two_columns { vec![&sections[..1], &sections[1..]] } else { vec![&sections[..]] };
        let content_h = columns.iter().map(|c| height(c)).fold(0.0, f32::max);
        let width = columns.len() as f32 * col_w + (columns.len() - 1) as f32 * gap + 48.0;
        let panel = Rect::from_center_size(screen.center(), vec2(width, content_h + 70.0));
        painter.rect_filled(screen, 0, Color32::from_black_alpha(150));
        painter.rect_filled(panel, CornerRadius::same(radius()), PANEL);
        painter.text(panel.left_top() + vec2(24.0, 28.0), Align2::LEFT_CENTER, "Keys", FontId::proportional(20.0), Color32::WHITE);
        painter.text(
            panel.right_top() + vec2(-24.0, 28.0),
            Align2::RIGHT_CENTER,
            "? or esc to close",
            FontId::proportional(13.0),
            Color32::from_gray(140),
        );
        let mono = FontId::monospace(13.0);
        for (c, column) in columns.iter().enumerate() {
            let mut y = panel.top() + 58.0;
            let x0 = panel.left() + 24.0 + c as f32 * (col_w + gap);
            for (title, list) in column.iter() {
                painter.text(pos2(x0, y + 14.0), Align2::LEFT_CENTER, *title, FontId::proportional(15.0), accent());
                y += head_h;
                for (labels, desc) in list {
                    let mut x = x0;
                    for label in labels {
                        let galley = painter.layout_no_wrap(label.clone(), mono.clone(), Color32::WHITE);
                        let chip = Rect::from_min_size(pos2(x, y + 1.0), vec2(galley.size().x + 12.0, row_h - 4.0));
                        painter.rect_filled(chip, CornerRadius::same(5), Color32::from_white_alpha(22));
                        painter.galley(chip.center() - galley.size() / 2.0, galley, Color32::WHITE);
                        x = chip.right() + 5.0;
                    }
                    let text_x = (x0 + 150.0).max(x + 6.0);
                    painter.text(pos2(text_x, y + row_h / 2.0 - 1.0), Align2::LEFT_CENTER, desc, FontId::proportional(14.0), Color32::from_gray(205));
                    y += row_h;
                }
                y += 10.0;
            }
        }
    }

    fn paint_toast(&mut self, ui: &egui::Ui, timeline: Rect) {
        let Some(toast) = &self.toast else { return };
        let age = toast.at.elapsed().as_secs_f32();
        let lifetime = if toast.error && toast.text.len() > 60 { 8.0 } else { 3.0 };
        if age > lifetime {
            self.toast = None;
            return;
        }
        let alpha = (lifetime - age).clamp(0.0, 0.4) / 0.4;
        let painter = ui.painter();
        let font = FontId::proportional(15.0);
        let wrap = (timeline.width() - 28.0).min(720.0);
        let galley = painter.layout(toast.text.clone(), font, Color32::WHITE, wrap);
        let size = galley.size() + vec2(28.0, 16.0);
        let r = Rect::from_center_size(pos2(timeline.center().x, timeline.top() - 40.0 - size.y / 2.0), size);
        let bg = if toast.error { Color32::from_rgb(120, 30, 30) } else { Color32::from_gray(30) };
        painter.rect_filled(r, CornerRadius::same(8), bg.gamma_multiply(0.92 * alpha));
        painter.galley(r.min + vec2(14.0, 8.0), galley, Color32::WHITE.gamma_multiply(alpha));
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_mpv(&ctx);
        self.skip_cut_parts();
        self.poll_export();
        self.thumbs.poll(&ctx);
        self.handle_keys(&ctx);
        self.slide(&ctx);

        let screen = ctx.content_rect();
        let ppp = ctx.pixels_per_point();
        let size = [(screen.width() * ppp).round() as i32, (screen.height() * ppp).round() as i32];
        self.render_video(frame, size);

        let timeline = Rect::from_min_max(
            pos2(screen.left() + pad(), screen.bottom() - pad() - strip_h()),
            pos2(screen.right() - pad(), screen.bottom() - pad()),
        );
        let video_resp = ui.interact(screen, ui.scope_id().with("video"), Sense::click());
        if self.export.is_none() && self.confirm.is_none() && !self.help {
            self.timeline_input(ui, timeline);
            if video_resp.clicked() {
                self.play_pause();
            }
        }
        self.follow_playhead();

        let painter = ui.painter().clone();
        painter.rect_filled(screen, 0, Color32::BLACK);
        if let Some(g) = &self.gl {
            painter.image(g.id, screen, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        }
        self.paint_timeline(&painter, timeline, ppp);
        self.paint_hud(&painter, timeline);
        self.paint_toast(ui, timeline);
        self.paint_dialogs(ui, screen);
        self.paint_help(ui, screen);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        self.mpv.destroy();
        if let (Some(gl), Some(g)) = (gl, self.gl.take()) {
            unsafe {
                gl.delete_framebuffer(g.fbo);
            }
        }
    }
}

fn edge_radius(r: Rect, outer: Rect) -> CornerRadius {
    let left = if r.left() <= outer.left() + 0.5 { radius() } else { 0 };
    let right = if r.right() >= outer.right() - 0.5 { radius() } else { 0 };
    CornerRadius { nw: left, sw: left, ne: right, se: right }
}

fn shadow_text(painter: &egui::Painter, pos: Pos2, align: Align2, text: &str, font: FontId, color: Color32) {
    painter.text(pos + Vec2::splat(1.0), align, text, font.clone(), Color32::from_black_alpha(200));
    painter.text(pos, align, text, font, color);
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0);
    let total_cs = (t * 100.0).round() as u64;
    let (h, m, s, cs) = (total_cs / 360_000, total_cs / 6000 % 60, total_cs / 100 % 60, total_cs % 100);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{cs:02}") } else { format!("{m:02}:{s:02}.{cs:02}") }
}

fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
