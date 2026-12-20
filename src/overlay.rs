//! Small messages drawn over the game by pocket-core: the FPS counter, a status badge (fast-forward,
//! rewind) and short notes ("Saved to slot 3"). Each is a dark pill with text, rasterised on the CPU
//! when its text changes and drawn as one textured quad on top of the game's picture.
//! An achievement unlock gets a small card at the top: its badge, "Achievement unlocked · 5 points" and the title.
//! While the game's saves don't reach the card (`save_trouble`), a calm line of two stays at the bottom in the place of
//! the notes (a note, when one comes, has its moment there first).
//! Pixel Path over the game (`pixel_live`) is one more piece, beside the picture. Which of the FPS counter (with or
//! without the sensors) and the strip shows is one setting, Over the game (`over_game`); Off draws neither.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glow::HasContext;

use crate::display::Look;
use crate::gfx::Canvas;
use crate::image::Image;
use crate::osd;
use crate::text::Text;

// The message pill's sizes (`paint_pill_on`): `pause_page`'s, which paints it for Android's player too.
#[cfg(test)]
const FONT: u32 = crate::pause_page::NOTE_FONT;
#[cfg(test)]
const PAD_X: i32 = crate::pause_page::NOTE_PAD_X;
#[cfg(test)]
const PAD_Y: i32 = crate::pause_page::NOTE_PAD_Y;
/// The FPS line and the badge keep this far from the screen's corner.
pub const MARGIN: i32 = 24;
pub(crate) const KEY: u32 = crate::pixel_live::KEY; // transparent
pub(crate) const PILL: u32 = crate::pause_page::NOTE_PILL;
/// The opacity of the messages and the FPS line.
pub const ALPHA: f32 = 0.82;
const TOAST_FOR: Duration = Duration::from_millis(1600);
/// A sentence of pocket-ui's (`note`, "Switched off after 3 h asleep to save the battery."): long enough to be read.
const NOTE_FOR: Duration = Duration::from_secs(6);
/// The widest a message gets before it goes on to a second line (the save warning, a long German note).
#[cfg(test)]
const WRAP_AT: i32 = crate::pause_page::NOTE_WRAP_AT;
const FPS_EVERY: Duration = Duration::from_millis(500);
/// How long the frame around the game takes to fade in at the start (`Overlay::draw_veil`); pocket-ui's launch fade
/// is as long.
pub const VEIL: Duration = Duration::from_millis(250);

/// How dark the veil is `since` the first frame: 1 (black) at the first frame, 0 after `VEIL`, eased out.
pub fn veil_alpha(since: Duration) -> f32 {
    let t = (since.as_secs_f32() / VEIL.as_secs_f32()).clamp(0.0, 1.0);
    (1.0 - t).powi(2)
}

/// The parts of a `view_w` x `view_h` screen outside `hole` (x, y, w, h, top-left origin), as rectangles of the same
/// form; the whole screen without a hole.
pub fn around(view_w: f32, view_h: f32, hole: Option<(f32, f32, f32, f32)>) -> Vec<(f32, f32, f32, f32)> {
    let Some((x, y, w, h)) = hole else { return vec![(0.0, 0.0, view_w, view_h)] };
    let (x0, y0, x1, y1) = (x.max(0.0), y.max(0.0), (x + w).min(view_w), (y + h).min(view_h));
    [(0.0, 0.0, view_w, y0), (0.0, y1, view_w, view_h - y1), (0.0, y0, x0, y1 - y0), (x1, y0, view_w - x1, y1 - y0)]
        .into_iter()
        .filter(|r| r.2 > 0.0 && r.3 > 0.0)
        .collect()
}

/// How long an unlock card stays, and how long it waits for its badge before it shows without one.
const UNLOCK_FOR: Duration = Duration::from_millis(4000);
const BADGE_WAIT: Duration = Duration::from_millis(900);
/// The unlock card: badge size, padding, the text column's widest line.
const CARD_TEXT_MAX: i32 = 760;
const CARD_ALPHA: f32 = 0.94;

/// An achievement unlock waiting for, or on, the screen.
pub struct Unlock {
    pub id: u32,
    pub title: String,
    pub points: u32,
    pub badge_name: String,
    pub badge: Option<Image>,
    /// The badge couldn't be had: show without waiting.
    pub no_badge: bool,
    queued: Instant,
    shown: Option<Instant>,
}

/// What to show; the host updates it, `Overlay::draw` paints it.
pub struct Hud {
    pub show_fps: bool,
    /// Over the game → FPS + sensors: the device's state follows the counter. Switched with `set_sensors`; the readings come from
    /// a thread of their own (`osd_sensors`), the counter only formats the last ones.
    sensors: Option<crate::osd_sensors::Watcher>,
    /// Frames the core emulated since the last update; shown when it differs from the screen's (fast-forward).
    pub emulated: u32,
    fps_text: String,
    frames: u32,
    since: Instant,
    cpu_ticks: u64,
    pub badge: String,
    toast: Option<(String, Instant)>,
    /// How long the toast stays: `TOAST_FOR`, or `NOTE_FOR` for a note.
    toast_for: Duration,
    /// The game's saves don't reach the card: its line stays at the bottom until one gets through (pocket-core sets it
    /// at its 10 s flush, `save_trouble`).
    pub save_trouble: Option<crate::save_trouble::Trouble>,
    /// Brightness, volume or colour look, as `osd::Data` wire text (sent by pocket-ui), and since when.
    osd: Option<(String, Instant)>,
    /// Multiplied over the whole picture (the Soft colour temperature, see `display.rs`).
    pub tint: [f32; 3],
    /// Achievement unlocks, one card at a time (`achievement`).
    unlocks: VecDeque<Unlock>,
    /// A card just came up: the host plays the unlock sound (`take_chime`).
    chime: bool,
    /// The display look last set (`set_look`), for Pixel Path's Look stage.
    pub look: Look,
    /// Pixel Path over the game (`pixel_live`), set twice a second while it is on; `strip_seq` counts the changes so
    /// the overlay paints it again only then.
    strip: Option<crate::pixel_live::Strip>,
    strip_seq: u64,
    /// The album's camera kept a photo (`album_eject`): its stages and when the moment began.
    eject: Option<(Instant, std::sync::Arc<crate::album_eject::Stages>)>,
}

impl Hud {
    /// What the overlay draws now (the FPS line, the badge, the toast, the volume or brightness bar's wire text), for the Brick's bridge,
    /// which draws them over the game there (`pocket_overlay`), and for the CPU copy (`soft_screen`) where pocket-core has no GL.
    pub fn texts(&mut self) -> [String; 4] {
        let fps = if self.show_fps { self.fps_text.clone() } else { String::new() };
        [fps, self.badge.clone(), self.toast_text().to_string(), self.osd_text().to_string()]
    }
}

#[cfg(feature = "brick")]
impl Hud {

    /// The bridge's side of `texts`: shown as they came until the next ones (pocket-core sends them again when they change, an empty
    /// one when a toast or the bar is gone), so no timers run here.
    pub fn show_texts(&mut self, [fps, badge, toast, osd]: [String; 4]) {
        self.show_fps = !fps.is_empty();
        self.fps_text = fps;
        self.badge = badge;
        self.toast_for = Duration::from_secs(24 * 3600);
        self.toast = (!toast.is_empty()).then(|| (toast, Instant::now()));
        self.osd = (!osd.is_empty()).then(|| (osd, Instant::now() + osd::SHOW_FOR * 1000));
    }
}

impl Default for Hud {
    fn default() -> Self {
        Hud {
            show_fps: false,
            sensors: None,
            emulated: 0,
            fps_text: String::new(),
            frames: 0,
            since: Instant::now(),
            cpu_ticks: process_ticks(),
            badge: String::new(),
            toast: None,
            toast_for: TOAST_FOR,
            save_trouble: None,
            osd: None,
            tint: [1.0; 3],
            unlocks: VecDeque::new(),
            chime: false,
            look: Look::default(),
            strip: None,
            strip_seq: 0,
            eject: None,
        }
    }
}

// utime + stime of this process in clock ticks, from /proc/self/stat (shared with Android's player).
use crate::fps_line::process_ticks;
#[cfg(test)]
use crate::fps_line::parse_ticks;

impl Hud {
    /// A repeated software picture needs no presentation while nothing is drawn over it.
    pub fn quiet(&mut self) -> bool {
        !self.show_fps && self.badge.is_empty() && self.strip.is_none() && self.unlocks.is_empty() && self.eject.is_none()
            && self.toast_text().is_empty() && self.osd_text().is_empty()
    }

    /// A photo of the moment was kept (`album`): the flash and the photo out of the screen's edge begin now.
    pub fn eject(&mut self, stages: std::sync::Arc<crate::album_eject::Stages>) {
        self.eject = Some((Instant::now(), stages));
    }

    /// The moment, while it lasts: how far in (seconds) and its stages.
    pub fn ejecting(&mut self) -> Option<(f32, std::sync::Arc<crate::album_eject::Stages>)> {
        let (at, stages) = self.eject.as_ref()?;
        let t = at.elapsed().as_secs_f32();
        if t > crate::album_eject::LENGTH.as_secs_f32() {
            self.eject = None;
            return None;
        }
        Some((t, stages.clone()))
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.toast_for = TOAST_FOR;
    }

    /// A toast that stays long enough to read a sentence (pocket-ui's `note`).
    pub fn note(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.toast_for = NOTE_FOR;
    }

    /// Shows the level bar of `osd::Data::to_wire` text for a moment.
    pub fn osd(&mut self, wire: &str) {
        if osd::Data::from_wire(wire).is_some() {
            self.osd = Some((wire.to_string(), Instant::now()));
        }
    }

    fn osd_text(&mut self) -> &str {
        if self.osd.as_ref().is_some_and(|(_, t)| t.elapsed() > osd::SHOW_FOR) {
            self.osd = None;
        }
        self.osd.as_ref().map_or("", |(m, _)| m.as_str())
    }

    /// The colour temperature of the display look; only the Soft backend draws it here.
    pub fn set_look(&mut self, look: &Look) {
        self.tint = if look.soft { look.gains() } else { [1.0; 3] };
        self.look = *look;
    }

    /// Over the game's FPS + sensors on or off (called every frame with the level; only a change does anything): on starts the
    /// reader thread, off ends it.
    pub fn set_sensors(&mut self, on: bool) {
        if on != self.sensors.is_some() {
            self.sensors = on.then(crate::osd_sensors::Watcher::system);
        }
    }

    /// Takes the given watcher instead of the device's own (tests).
    #[cfg(test)]
    fn use_sensors(&mut self, w: crate::osd_sensors::Watcher) {
        self.sensors = Some(w);
    }

    /// Back from a pause: the next half-second starts now, so the pause counts neither as a slow half-second for the
    /// FPS counter nor in Pixel Path's window.
    pub fn restart(&mut self) {
        self.frames = 0;
        self.emulated = 0;
        self.since = Instant::now();
        self.cpu_ticks = process_ticks();
    }

    /// Counts one frame put on the screen; twice a second it recomputes "60 FPS  CPU 23%" and returns that
    /// half-second (Pixel Path keeps the last few, `pixel_path::Window`).
    pub fn frame(&mut self) -> Option<crate::pixel_path::Tick> {
        self.frames += 1;
        let elapsed = self.since.elapsed();
        if elapsed < FPS_EVERY {
            return None;
        }
        // Read even while the counter is hidden, so that switching it on starts from a fresh reading.
        let ticks = process_ticks();
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        let secs = elapsed.as_secs_f64();
        let tick = crate::pixel_path::Tick { secs, frames: self.frames, emulated: self.emulated, cpu_secs: ticks.saturating_sub(self.cpu_ticks) as f64 / hz };
        if self.show_fps {
            let cpu = tick.cpu_secs / secs * 100.0;
            let (fps, emulated) = (self.frames as f64 / secs, self.emulated as f64 / secs);
            // The same words as Android's player (`fps_line`).
            self.fps_text = crate::fps_line::text(fps, emulated, cpu);
            // FPS + sensors: the last readings of the reader thread; what the device lacks isn't there.
            if let Some(w) = self.sensors.as_ref() {
                let more = w.text();
                if !more.is_empty() {
                    self.fps_text.push_str("   ");
                    self.fps_text.push_str(&more);
                }
            }
        }
        self.emulated = 0;
        self.cpu_ticks = ticks;
        self.frames = 0;
        self.since = Instant::now();
        Some(tick)
    }

    /// An achievement was unlocked: its card comes up once its badge is there (or after a short wait without it).
    pub fn achievement(&mut self, id: u32, title: &str, points: u32, badge_name: &str) {
        self.unlocks.push_back(Unlock {
            id,
            title: title.to_string(),
            points,
            badge_name: badge_name.to_string(),
            badge: None,
            no_badge: badge_name.is_empty(),
            queued: Instant::now(),
            shown: None,
        });
    }

    /// The badge `name` arrived (None: it couldn't be had): the cards waiting for it get it.
    pub fn achievement_badge(&mut self, name: &str, image: Option<&Image>) {
        for u in self.unlocks.iter_mut().filter(|u| u.badge_name == name && u.badge.is_none()) {
            match image {
                Some(i) => u.badge = Some(Image { w: i.w, h: i.h, px: i.px.clone() }),
                None => u.no_badge = true,
            }
        }
    }

    /// True once each time an unlock card comes up: the unlock sound's moment.
    pub fn take_chime(&mut self) -> bool {
        std::mem::take(&mut self.chime)
    }

    /// The card on the screen now, if any. Moves the line on: a card that has had its time goes, the next comes up
    /// when its badge is there.
    pub fn current_unlock(&mut self) -> Option<&Unlock> {
        if self.unlocks.front().is_some_and(|u| u.shown.is_some_and(|t| t.elapsed() > UNLOCK_FOR)) {
            self.unlocks.pop_front();
        }
        let u = self.unlocks.front_mut()?;
        if u.shown.is_none() {
            if u.badge.is_none() && !u.no_badge && u.queued.elapsed() < BADGE_WAIT {
                return None;
            }
            u.shown = Some(Instant::now());
            self.chime = true;
        }
        self.unlocks.front()
    }

    /// Shows Pixel Path's strip (None hides it). Only a different strip is painted again.
    pub fn set_strip(&mut self, strip: Option<crate::pixel_live::Strip>) {
        if self.strip != strip {
            self.strip = strip;
            self.strip_seq += 1;
        }
    }

    /// Pixel Path's strip is on the screen (the FPS counter steps aside).
    pub fn strip_shown(&self) -> bool {
        self.strip.is_some()
    }

    /// The note at the bottom: a toast while it has its time, else the save warning while saves fail.
    fn toast_text(&mut self) -> &str {
        if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() > self.toast_for) {
            self.toast = None;
        }
        match (&self.toast, self.save_trouble) {
            (Some((m, _)), _) => m.as_str(),
            (None, Some(t)) => t.line(),
            (None, None) => "",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Anchor {
    TopLeft,
    TopRight,
    BottomCenter,
    TopCenter,
}

impl Anchor {
    /// The anchors of `Hud::texts`' four pieces, in that order (FPS, badge, toast, level bar).
    pub(crate) const ALL: [Anchor; 4] = [Anchor::TopLeft, Anchor::TopRight, Anchor::BottomCenter, Anchor::TopCenter];
}

/// Where a piece `size` big goes on a `view` screen; `top` is the level bar's distance from the top (TopCenter).
/// The GL overlay and the CPU one (`soft_hud`) both place their pieces here.
pub(crate) fn anchor_at(anchor: Anchor, (w, h): (i32, i32), view: (u32, u32), top: i32) -> (i32, i32) {
    let (vw, vh) = (view.0 as i32, view.1 as i32);
    match anchor {
        Anchor::TopLeft => (MARGIN, MARGIN),
        Anchor::TopRight => (vw - MARGIN - w, MARGIN),
        Anchor::BottomCenter => ((vw - w) / 2, vh - MARGIN - h),
        Anchor::TopCenter => ((vw - w) / 2, top),
    }
}

struct Piece {
    texture: glow::Texture,
    text: String,
    wrap_width: u32,
    size: (i32, i32),
}

pub struct Overlay {
    /// The screen's width, as `draw` last had it: what a message is laid out for (`paint_pill_on`).
    view_w: u32,
    program: glow::Program,
    rect: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha: Option<glow::UniformLocation>,
    pieces: [Piece; 4],
    /// The achievement card, and which unlock (and whether with its badge) it holds.
    unlock: Piece,
    /// Pixel Path's strip: the `Hud::strip_seq` it was painted for, where it goes and how opaque it is.
    strip: Piece,
    strip_drawn: u64,
    strip_at: (i32, i32, f32),
    text: Text,
    /// 1x1 texture holding the tint colour, drawn with a multiply blend over the picture.
    tint_tex: glow::Texture,
    tint_set: [f32; 3],
    /// 1x1 black, for the veil over the frame at the start; made with the first veil.
    veil_tex: Option<glow::Texture>,
    /// 1x1 white, for the power-on effect's line and glow (`draw_solid`); made with the first one.
    white_tex: Option<glow::Texture>,
    /// The photo's three stages (`album_eject::Stages`) and which photo they hold.
    eject_tex: Option<[glow::Texture; 3]>,
    eject_of: usize,
}

pub(crate) const VS: &str = "#version 300 es
uniform vec4 rect;
out vec2 v;
void main() {
    vec2 p = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
    v = vec2(p.x, 1.0 - p.y);
    gl_Position = vec4(mix(rect.xy, rect.zw, p), 0.0, 1.0);
}";

pub(crate) const FS: &str = "#version 300 es
precision mediump float;
uniform sampler2D tex;
uniform float alpha;
in vec2 v;
out vec4 o;
void main() {
    vec4 c = texture(tex, v);
    o = vec4(c.rgb, c.a * alpha);
}";

impl Overlay {
    pub fn new(gl: &glow::Context) -> Result<Overlay, String> {
        let program = crate::video_program::ProgramCache::for_context(gl).compile_or_load(gl, VS, FS)?;
        unsafe {
            let piece = || -> Result<Piece, String> {
                let texture = gl.create_texture()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                for (p, v) in [
                    (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                    (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                }
                Ok(Piece { texture, text: String::new(), wrap_width: 0, size: (0, 0) })
            };
            let tint_tex = piece()?.texture;
            let pieces = [piece()?, piece()?, piece()?, piece()?];
            let unlock = piece()?;
            let strip = piece()?;
            Ok(Overlay {
                view_w: 1240,
                rect: gl.get_uniform_location(program, "rect"),
                tex: gl.get_uniform_location(program, "tex"),
                alpha: gl.get_uniform_location(program, "alpha"),
                program,
                pieces,
                unlock,
                strip,
                strip_drawn: 0,
                strip_at: (0, 0, 0.0),
                text: Text::new(),
                tint_tex,
                tint_set: [0.0; 3],
                veil_tex: None,
                white_tex: None,
                eject_tex: None,
                eject_of: 0,
            })
        }
    }

    /// Draws whatever the HUD currently shows (including the fullscreen tint pass if `hud.tint != [1.0; 3]`).
    pub fn draw(&mut self, gl: &glow::Context, hud: &mut Hud, view_w: u32, view_h: u32) {
        self.draw_inner(gl, hud, view_w, view_h, true);
    }

    /// Draws whatever the HUD currently shows when the scene shaders (`video.frag`, `bezel.frag`, `ambient_blit.frag`)
    /// have already applied `hud.tint` via `u_tint`, skipping the fullscreen multiply pass completely.
    pub fn draw_without_tint(&mut self, gl: &glow::Context, hud: &mut Hud, view_w: u32, view_h: u32) {
        self.draw_inner(gl, hud, view_w, view_h, false);
    }

    fn draw_inner(&mut self, gl: &glow::Context, hud: &mut Hud, view_w: u32, view_h: u32, apply_tint: bool) {
        self.view_w = view_w;
        let toast = hud.toast_text().to_string();
        let fps = if hud.show_fps { hud.fps_text.clone() } else { String::new() };
        let osd_text = hud.osd_text().to_string();
        let texts = [fps, hud.badge.clone(), toast, osd_text];
        let tinted = apply_tint && hud.tint != [1.0; 3];
        // The unlock card: which one, and whether its badge is in (a badge arriving later redraws it).
        let unlock_key = hud.current_unlock().map(|u| format!("{}:{}", u.id, u.badge.is_some()));
        let eject = hud.ejecting();
        if texts.iter().all(String::is_empty) && !tinted && unlock_key.is_none() && hud.strip.is_none() && eject.is_none() {
            return;
        }
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
        }
        if tinted {
            self.draw_tint(gl, hud.tint);
        }
        // The album's moment: under the messages, over the game.
        if let Some((t, stages)) = eject {
            self.draw_eject(gl, t, &stages, view_w, view_h);
        }
        // Under the messages: a toast or the volume bar that lands on it stays readable.
        if let Some(s) = hud.strip.as_ref() {
            self.draw_strip(gl, s, hud.strip_seq, view_w, view_h);
        }
        for (i, text) in texts.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            self.render(gl, i, text);
            let piece = &self.pieces[i];
            let (w, h) = piece.size;
            let (x, y) = piece_at(i, (w, h), (view_w, view_h));
            let (vw, vh) = (view_w as f32, view_h as f32);
            let ndc = |px: i32, total: f32| px as f32 / total * 2.0 - 1.0;
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(piece.texture));
                gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
        if let Some(key) = unlock_key {
            if self.unlock.text != key {
                if let Some(u) = hud.current_unlock() {
                    let (w, h, buf) = unlock_raster(&mut self.text, u, view_w);
                    upload(gl, &mut self.unlock, w, h, &buf);
                }
                self.unlock.text = key;
            }
            let (w, h) = self.unlock.size;
            let (x, y) = unlock_at((w, h), view_w, !texts[3].is_empty());
            let (vw, vh) = (view_w as f32, view_h as f32);
            let ndc = |px: i32, total: f32| px as f32 / total * 2.0 - 1.0;
            unsafe {
                gl.uniform_1_f32(self.alpha.as_ref(), CARD_ALPHA);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.unlock.texture));
                gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
        }
        unsafe { gl.disable(glow::BLEND) };
    }

    /// The album's moment (`album_eject`) `t` seconds in: the flash, then the photo out of the bottom edge, its stages
    /// blended on the GPU as it develops (uploaded once per photo), a soft dark copy under it for its shadow.
    fn draw_eject(&mut self, gl: &glow::Context, t: f32, st: &crate::album_eject::Stages, view_w: u32, view_h: u32) {
        let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
        let ndc = |px: i32, total: f32| px as f32 / total * 2.0 - 1.0;
        let quad = |gl: &glow::Context, rect: Option<&glow::UniformLocation>, (x, y, w, h): (i32, i32, i32, i32)| unsafe {
            gl.uniform_4_f32(rect, ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        };
        unsafe {
            let solid = |gl: &glow::Context, rgba: [u8; 4]| -> Option<glow::Texture> {
                let t = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
                Some(t)
            };
            if self.white_tex.is_none() {
                self.white_tex = solid(gl, [255, 255, 255, 255]);
            }
            if self.veil_tex.is_none() {
                self.veil_tex = solid(gl, [0, 0, 0, 255]);
            }
            let flash = crate::album_eject::flash(t);
            if flash > 0.0 {
                gl.uniform_1_f32(self.alpha.as_ref(), flash);
                gl.bind_texture(glow::TEXTURE_2D, self.white_tex);
                quad(gl, self.rect.as_ref(), (0, 0, view_w as i32, view_h as i32));
            }
            let Some((x, y)) = crate::album_eject::place(t, (0, 0, view_w as i32, view_h as i32), (st.w, st.h)) else {
                gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
                return;
            };
            let of = st as *const _ as usize;
            if self.eject_tex.is_none() || self.eject_of != of {
                if self.eject_tex.is_none() {
                    let mut tex = Vec::new();
                    for _ in 0..3 {
                        let Ok(t) = gl.create_texture() else { return };
                        gl.bind_texture(glow::TEXTURE_2D, Some(t));
                        for (p, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                            gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                        }
                        tex.push(t);
                    }
                    self.eject_tex = Some([tex[0], tex[1], tex[2]]);
                }
                if let Some(tex) = self.eject_tex {
                    for (t, px) in tex.iter().zip([&st.milky, &st.shapes, &st.colour]) {
                        let rgba: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
                        gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, st.w, st.h, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
                    }
                }
                self.eject_of = of;
            }
            let Some(tex) = self.eject_tex else { return };
            let s = crate::album_eject::scale(view_h as i32);
            // Its shadow on the game: a soft dark copy, down and right (two passes, the outer one fainter).
            gl.bind_texture(glow::TEXTURE_2D, self.veil_tex);
            for (grow, a) in [(s * 3, 0.12), (s, 0.22)] {
                gl.uniform_1_f32(self.alpha.as_ref(), a);
                quad(gl, self.rect.as_ref(), (x + s * 3 - grow, y + s * 4 - grow, st.w + 2 * grow, st.h + 2 * grow));
            }
            let (shapes, colour) = crate::album_eject::stage_alphas(t);
            for (i, a) in [(0usize, 1.0f32), (1, shapes), (2, colour)] {
                if a <= 0.0 {
                    continue;
                }
                gl.uniform_1_f32(self.alpha.as_ref(), a);
                gl.bind_texture(glow::TEXTURE_2D, Some(tex[i]));
                quad(gl, self.rect.as_ref(), (x, y, st.w, st.h));
            }
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
        }
    }

    /// Pixel Path's strip where `pixel_live::place` puts it; painted again only when the strip changed (twice a second
    /// at most), drawn as one quad otherwise.
    fn draw_strip(&mut self, gl: &glow::Context, s: &crate::pixel_live::Strip, seq: u64, view_w: u32, view_h: u32) {
        use crate::pixel_live as live;
        if self.strip_drawn != seq {
            let text = &mut self.text;
            let at = live::place(s, |style| live::measure(text, s, style));
            let (w, h, buf) = live::paint(text, s, at.style);
            upload(gl, &mut self.strip, w, h, &with_coverage(&buf));
            self.strip_at = (at.x, at.y, at.style.alpha());
            self.strip_drawn = seq;
        }
        let ((x, y, alpha), (w, h)) = (self.strip_at, self.strip.size);
        let (vw, vh) = (view_w as f32, view_h as f32);
        let ndc = |px: i32, total: f32| px as f32 / total * 2.0 - 1.0;
        unsafe {
            gl.uniform_1_f32(self.alpha.as_ref(), alpha);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.strip.texture));
            gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
        }
    }

    /// Black at `alpha` (0..=1) over the screen outside `hole` (the game's picture, x, y, w, h in pixels from the top
    /// left): the frame around the game fades in during its first moments, out of the black around the picture that
    /// pocket-ui showed while the game started (`launch_picture`). Without a hole (a turned picture), over everything.
    pub fn draw_veil(&mut self, gl: &glow::Context, view_w: u32, view_h: u32, hole: Option<(f32, f32, f32, f32)>, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
        unsafe {
            let tex = match self.veil_tex {
                Some(t) => t,
                None => {
                    let Ok(t) = gl.create_texture() else { return };
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                    }
                    gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[0, 0, 0, 255]));
                    self.veil_tex = Some(t);
                    t
                }
            };
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_1_f32(self.alpha.as_ref(), alpha.min(1.0));
            let ndc = |px: f32, total: f32| px / total * 2.0 - 1.0;
            for (x, y, w, h) in around(vw, vh, hole) {
                gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            gl.disable(glow::BLEND);
        }
    }

    /// Solid black or white rectangles over the screen (`crt_on::plan`): the old-TV power-on over a game's first
    /// moments. Plain quads through the overlay's own program, nothing else is touched.
    pub fn draw_solid(&mut self, gl: &glow::Context, view_w: u32, view_h: u32, quads: &[crate::crt_on::Quad]) {
        if quads.is_empty() {
            return;
        }
        let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
        unsafe {
            if self.white_tex.is_none() {
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[255, 255, 255, 255]));
                self.white_tex = Some(t);
            }
            if self.veil_tex.is_none() {
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[0, 0, 0, 255]));
                self.veil_tex = Some(t);
            }
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            let ndc = |px: f32, total: f32| px / total * 2.0 - 1.0;
            for q in quads {
                let rgb = if let Some(c) = q.color {
                    let [r, g, b] = [((c >> 16) & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, (c & 0xff) as f32 / 255.0];
                    Some([r, g, b])
                } else {
                    None
                };
                self.bind_solid_quad(gl, rgb, q.white, [1.0; 3]);
                gl.uniform_1_f32(self.alpha.as_ref(), q.alpha.clamp(0.0, 1.0));
                let (x, y, w, h) = q.rect;
                gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
            gl.disable(glow::BLEND);
        }
    }

    /// Like `draw_solid`, multiplying each quad's colour by `tint` so power-on animations match `u_tint`.
    pub fn draw_solid_tinted(&mut self, gl: &glow::Context, view_w: u32, view_h: u32, quads: &[crate::crt_on::Quad], tint: [f32; 3]) {
        if tint == [1.0; 3] {
            self.draw_solid(gl, view_w, view_h, quads);
            return;
        }
        if quads.is_empty() {
            return;
        }
        let (vw, vh) = (view_w.max(1) as f32, view_h.max(1) as f32);
        unsafe {
            if self.veil_tex.is_none() {
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&[0, 0, 0, 255]));
                self.veil_tex = Some(t);
            }
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            let ndc = |px: f32, total: f32| px / total * 2.0 - 1.0;
            for q in quads {
                let rgb = q.color.map(|_| q.rgb_f32());
                self.bind_solid_quad(gl, rgb, q.white, tint);
                gl.uniform_1_f32(self.alpha.as_ref(), q.alpha.clamp(0.0, 1.0));
                let (x, y, w, h) = q.rect;
                gl.uniform_4_f32(self.rect.as_ref(), ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
            gl.disable(glow::BLEND);
        }
    }

    unsafe fn bind_solid_quad(&mut self, gl: &glow::Context, rgb: Option<[f32; 3]>, white: bool, tint: [f32; 3]) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        if let Some(c) = rgb {
            let tinted = [c[0] * tint[0], c[1] * tint[1], c[2] * tint[2]];
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tint_tex));
            if self.tint_set != tinted {
                let px = [byte(tinted[0]), byte(tinted[1]), byte(tinted[2]), 255];
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&px));
                self.tint_set = tinted;
            }
        } else if white && tint != [1.0; 3] {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tint_tex));
            if self.tint_set != tint {
                let px = [byte(tint[0]), byte(tint[1]), byte(tint[2]), 255];
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&px));
                self.tint_set = tint;
            }
        } else {
            gl.bind_texture(glow::TEXTURE_2D, if white { self.white_tex } else { self.veil_tex });
        }
    }

    /// Multiplies the whole picture with the colour `tint` (all channels 0..=1): the Soft colour temperature.
    pub fn draw_tint(&mut self, gl: &glow::Context, tint: [f32; 3]) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        unsafe {
            gl.enable(glow::BLEND);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_1_f32(self.alpha.as_ref(), ALPHA);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tint_tex));
            if self.tint_set != tint {
                let px = [byte(tint[0]), byte(tint[1]), byte(tint[2]), 255];
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 1, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&px));
                self.tint_set = tint;
            }
            // destination * texture colour, over the whole viewport
            gl.blend_func(glow::DST_COLOR, glow::ZERO);
            gl.uniform_4_f32(self.rect.as_ref(), -1.0, -1.0, 1.0, 1.0);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        }
    }

    /// Rasterises `text` (`piece_raster`) and uploads it as the texture of piece `i`, again only when the text or the
    /// screen's width changed.
    fn render(&mut self, gl: &glow::Context, i: usize, text: &str) {
        let piece = &mut self.pieces[i];
        if piece.text == text && piece.wrap_width == self.view_w {
            return;
        }
        let Some((w, h, buf)) = piece_raster(&mut self.text, i, text, self.view_w) else { return };
        piece.text = text.to_string();
        piece.wrap_width = self.view_w;
        upload(gl, piece, w, h, &buf);
    }
}

/// The cache rule of `Overlay::render`: reuse the raster only while its words and layout width still match. The first
/// fullscreen configure can shrink the initial window after the startup note was painted. Height only changes the
/// anchor, not the raster's wrapping.
#[cfg(test)]
fn changed_pill(text: &mut Text, cached: &mut String, width: &mut u32, msg: &str, view_w: u32) -> Option<(i32, i32, Vec<u32>)> {
    if *cached == msg && *width == view_w {
        return None;
    }
    let pill = paint_pill_on(text, msg, view_w);
    *cached = msg.to_string();
    *width = view_w;
    Some(pill)
}

/// A message in its dark pill: one line, or a rounded box of several when it is wider than `WRAP_AT` (the save
/// warning). Returns width, height and pixels (`KEY` is transparent).
pub fn paint_pill(text: &mut Text, msg: &str) -> (i32, i32, Vec<u32>) {
    paint_pill_on(text, msg, 1240)
}

/// [`paint_pill`] for a screen `view_w` wide: pocket-core draws in the panel's own pixels, so a small panel gets a smaller
/// type and lines that stay on it.
pub fn paint_pill_on(text: &mut Text, msg: &str, view_w: u32) -> (i32, i32, Vec<u32>) {
    crate::pause_page::note_pill(text, msg, view_w)
}

/// Puts a CPU-drawn picture (coverage in the top byte, `with_coverage`) into a piece's texture.
fn upload(gl: &glow::Context, piece: &mut Piece, w: i32, h: i32, buf: &[u32]) {
    let rgba: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(piece.texture));
        // The video renderer leaves its own row length and alignment set.
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
    }
    piece.size = (w, h);
}


/// Whether the level bar is drawn at half size on a screen `view_w` wide: narrower than the bar and its margins (640x480,
/// 720x480, 720x720). Half is the size pocket-ui's shelf shows it there (`scaled_layout`'s 2:1 canvas).
pub fn halves_bar(view_w: u32) -> bool {
    (view_w as i32) < osd::W + 2 * MARGIN
}

/// What piece `i` of `Hud::texts` (FPS, badge, toast or note, level bar) looks like on a screen `view_w` wide: width,
/// height and pixels with their coverage in the top byte (`with_coverage`). The GL overlay uploads it, the CPU copy
/// (`soft_hud`) blends it. On a small panel the level bar is halved (`halves_bar`): drawn at its full 680 pixels the GL
/// path cut both its ends off a 640x480 panel (RK3566 and RK3326 under ROCKNIX, until 0.5.1).
pub(crate) fn piece_raster(text: &mut Text, i: usize, msg: &str, view_w: u32) -> Option<(i32, i32, Vec<u32>)> {
    if i == 3 {
        let data = osd::Data::from_wire(msg)?;
        let mut buf = vec![KEY; (osd::W * osd::H) as usize];
        let mut c = Canvas::new(&mut buf, osd::W as u32, osd::H as u32);
        osd::paint(&mut c, text, 0, 0, &data, PILL);
        let full = with_coverage(&buf);
        Some(if halves_bar(view_w) { reduce2(&full, osd::W, osd::H) } else { (osd::W, osd::H, full) })
    } else {
        let (w, h, buf) = paint_pill_on(text, msg, view_w);
        Some((w, h, with_coverage(&buf)))
    }
}

/// Where piece `i` of `size` goes on a `view` screen (the level bar's top halved with the bar).
pub(crate) fn piece_at(i: usize, size: (i32, i32), view: (u32, u32)) -> (i32, i32) {
    let top = if halves_bar(view.0) { osd::TOP / 2 } else { osd::TOP };
    anchor_at(Anchor::ALL[i], size, view, top)
}

/// The unlock card for a screen `view_w` wide, in coverage pixels: its text column narrows to the screen
/// (`unlock_card::text_max`; with `CARD_TEXT_MAX` a long title made it 893 pixels wide on a 640 or 720 panel).
pub(crate) fn unlock_raster(text: &mut Text, u: &Unlock, view_w: u32) -> (i32, i32, Vec<u32>) {
    let max = crate::unlock_card::text_max(view_w as i32).min(CARD_TEXT_MAX);
    let (w, h) = crate::unlock_card::size(text, &u.title, u.points, max);
    let mut buf = vec![KEY; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w as u32, h as u32);
    crate::unlock_card::paint(&mut c, text, (0, 0), &u.title, u.points, u.badge.as_ref(), max);
    (w, h, with_coverage(&buf))
}

/// Where the unlock card goes: centred at the top, under the level bar when that is up too.
pub(crate) fn unlock_at((w, _): (i32, i32), view_w: u32, bar_up: bool) -> (i32, i32) {
    let bar_bottom = if halves_bar(view_w) { (osd::TOP + osd::H) / 2 + 6 } else { osd::TOP + osd::H + 12 };
    ((view_w as i32 - w) / 2, if bar_up { bar_bottom } else { MARGIN })
}

/// `KEY` (transparent) to coverage 0, every other pixel fully covered: 0xAARRGGBB with A the coverage.
pub(crate) fn with_coverage(buf: &[u32]) -> Vec<u32> {
    buf.iter().map(|&p| if p == KEY { 0 } else { 0xff00_0000 | (p & 0x00ff_ffff) }).collect()
}

/// Half size: each 2x2 block averaged over its covered pixels, its coverage the share covered (round edges stay soft).
pub(crate) fn reduce2(src: &[u32], w: i32, h: i32) -> (i32, i32, Vec<u32>) {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = vec![0u32; (hw * hh) as usize];
    for y in 0..hh {
        for x in 0..hw {
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = src[((2 * y + dy) * w + 2 * x + dx) as usize];
                if p >> 24 != 0 {
                    r += p >> 16 & 0xff;
                    g += p >> 8 & 0xff;
                    b += p & 0xff;
                    n += 1;
                }
            }
            if n > 0 {
                out[(y * hw + x) as usize] = (255 * n / 4) << 24 | (r / n) << 16 | (g / n) << 8 | b / n;
            }
        }
    }
    (hw, hh, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// pocket-core's notes over the game (`paint_pill_on`, the GL overlay's pieces): a Korean line is hangul from the
    /// shipped fonts in every style, its syllables wrapped inside the screen as any note's words.
    #[test]
    fn a_korean_note_over_the_game_is_hangul_in_every_style() {
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for w in [640, 1024, 1240] {
                let mut text = Text::new();
                let korean = paint_pill_on(&mut text, "저장했습니다. 게임을 계속하려면 A를 누르세요", w);
                let latin = paint_pill_on(&mut text, "Jeojanghaetseumnida. Geimeul gyesokharyeomyeon Areul nureuseyo", w);
                assert!(korean.2 != latin.2, "{style:?} {letters:?} {w}: hangul, not its Latin letters");
                assert!(korean.0 > 0 && korean.0 <= w as i32 - 2 * MARGIN, "{style:?} {w}: inside the screen, {}", korean.0);
            }
        }
    }

    #[test]
    fn the_start_note_reflows_when_fullscreen_replaces_the_initial_window() {
        let msg = "Zurück in den Moment ging nicht: neu gestartet. Der Moment liegt in Slot 2";
        for (w, h) in [(640, 480), (1024, 768)] {
            let mut text = Text::builtin();
            let (mut cached, mut width) = (String::new(), 0);
            let mut pill = changed_pill(&mut text, &mut cached, &mut width, msg, 1240).unwrap();
            assert!(pill.0 > 640, "the initial wide-window note really needs to reflow");
            if let Some(next) = changed_pill(&mut text, &mut cached, &mut width, msg, w) {
                pill = next;
            }
            assert!(pill.0 <= w as i32 - 2 * MARGIN && pill.1 < h, "startup note must stay on {w}x{h}, got {}x{}", pill.0, pill.1);
            let fresh = paint_pill_on(&mut Text::builtin(), msg, w);
            assert_eq!(pill, fresh, "every word must look exactly as a fresh layout for {w}x{h}");
            if let Some(out) = std::env::var_os("POCKETUI_TEXT_FIT_OUTPUT") {
                let out = std::path::PathBuf::from(out);
                std::fs::create_dir_all(&out).unwrap();
                let mut pixels = vec![0u32; (w * h as u32) as usize];
                let (x, y) = ((w as i32 - pill.0) / 2, h - MARGIN - pill.1);
                for py in 0..pill.1 {
                    for px in 0..pill.0 {
                        let colour = pill.2[(py * pill.0 + px) as usize];
                        if colour != KEY {
                            pixels[((y + py) as u32 * w + (x + px) as u32) as usize] = colour;
                        }
                    }
                }
                let rgb: Vec<u8> = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let png = crate::screenshot::encode_rgb(w, h as u32, &rgb).unwrap();
                std::fs::write(out.join(format!("start-note-{w}x{h}.png")), png).unwrap();
            }
        }
    }

    #[test]
    fn repeated_picture_is_quiet_only_after_every_overlay_has_gone() {
        let mut hud = Hud::default();
        assert!(hud.quiet());
        hud.toast("Stylus mode");
        assert!(!hud.quiet());
        hud.toast.as_mut().unwrap().1 = Instant::now() - TOAST_FOR - Duration::from_millis(1);
        assert!(hud.quiet(), "an expired toast must still get one clearing presentation from its host");
        hud.badge = "A held".into();
        assert!(!hud.quiet());
        hud.badge.clear();
        hud.show_fps = true;
        assert!(!hud.quiet());
        hud.show_fps = false;
        hud.achievement(1, "A first step", 5, "");
        assert!(!hud.quiet(), "a card waiting for its badge also needs presentation");
    }

    #[test]
    fn the_veil_covers_what_is_around_the_picture_and_fades_in_its_time() {
        let parts = around(1240.0, 1080.0, Some((60.0, 36.0, 1120.0, 1008.0)));
        assert_eq!(parts.len(), 4);
        let area: f32 = parts.iter().map(|r| r.2 * r.3).sum();
        assert_eq!(area, 1240.0 * 1080.0 - 1120.0 * 1008.0);
        // A picture as wide as the screen leaves bands above and below only; none leaves the whole screen.
        assert_eq!(around(1240.0, 1080.0, Some((0.0, 75.0, 1240.0, 930.0))).len(), 2);
        assert_eq!(around(1240.0, 1080.0, None), vec![(0.0, 0.0, 1240.0, 1080.0)]);
        assert_eq!(around(1240.0, 1080.0, Some((0.0, 0.0, 1240.0, 1080.0))), vec![]);
        assert_eq!(veil_alpha(Duration::ZERO), 1.0);
        assert!(veil_alpha(VEIL / 2) > 0.0 && veil_alpha(VEIL / 2) < 0.5, "eased out: most of it gone halfway");
        assert_eq!(veil_alpha(VEIL), 0.0);
        assert_eq!(veil_alpha(VEIL * 3), 0.0);
    }

    #[test]
    fn the_strip_is_painted_again_only_when_it_changed() {
        let mut hud = Hud::default();
        assert!(!hud.strip_shown());
        let strip = crate::pixel_live::demo("gba").unwrap();
        hud.set_strip(Some(strip.clone()));
        assert!(hud.strip_shown());
        let seq = hud.strip_seq;
        hud.set_strip(Some(strip.clone()));
        assert_eq!(hud.strip_seq, seq, "the same strip twice a second: nothing to paint");
        hud.set_strip(crate::pixel_live::demo("compromised"));
        assert_eq!(hud.strip_seq, seq + 1);
        hud.set_strip(None);
        assert!(!hud.strip_shown());
    }

    #[test]
    fn a_note_of_pocket_ui_stays_long_enough_to_be_read() {
        let mut hud = Hud::default();
        let text = "Switched off after 3 h asleep to save the battery.";
        hud.note(text);
        hud.toast = Some((text.into(), Instant::now() - TOAST_FOR - Duration::from_millis(1)));
        assert_eq!(hud.toast_text(), text, "still there when a toast would be gone");
        hud.toast = Some((text.into(), Instant::now() - NOTE_FOR - Duration::from_millis(1)));
        assert_eq!(hud.toast_text(), "");
        // A toast after it has a toast's time again.
        hud.toast("Saved to slot 2");
        hud.toast = Some(("Saved to slot 2".into(), Instant::now() - TOAST_FOR - Duration::from_millis(1)));
        assert_eq!(hud.toast_text(), "");
    }

    #[test]
    fn the_save_warning_stays_until_saves_get_through_and_a_note_has_its_moment_first() {
        use crate::save_trouble::Trouble;
        let mut hud = Hud::default();
        assert_eq!(hud.toast_text(), "");
        hud.save_trouble = Some(Trouble::Full);
        assert_eq!(hud.toast_text(), Trouble::Full.line());
        hud.toast("Saved to slot 2");
        assert_eq!(hud.toast_text(), "Saved to slot 2");
        hud.toast = Some(("Saved to slot 2".into(), Instant::now() - TOAST_FOR - Duration::from_millis(1)));
        assert_eq!(hud.toast_text(), Trouble::Full.line(), "back after the note, not gone with it");
        hud.save_trouble = None;
        assert_eq!(hud.toast_text(), "");
        // The warning stays inside the screen; a longer line wraps instead of running off it.
        let mut text = Text::new();
        for t in [Trouble::Full, Trouble::Unwritable] {
            let (w, _, _) = paint_pill(&mut text, t.line());
            assert!(w <= WRAP_AT + 2 * PAD_X, "{w}");
        }
        let (w, h, _) = paint_pill(&mut text, Trouble::Unwritable.risk());
        assert!(w <= WRAP_AT + 2 * PAD_X && h > FONT as i32 * 2, "{w}x{h}");
        let (_, h1, _) = paint_pill(&mut text, "Saved to slot 2");
        assert_eq!(h1, FONT as i32 + 2 * PAD_Y, "a short note keeps its one line");
    }

    #[test]
    fn process_ticks_come_from_fields_14_and_15_even_with_odd_names() {
        let line = "123 (pocket (core) x) S 1 123 123 0 -1 4194560 100 0 0 0 250 30 0 0 20 0 5 0 1000 1000 1 18446744073709551615";
        assert_eq!(parse_ticks(line), Some(280));
        assert_eq!(parse_ticks("garbage"), None);
        assert_eq!(parse_ticks("1 (x) S 1"), None);
    }

    #[test]
    fn unlock_cards_wait_for_their_badge_then_come_one_at_a_time() {
        let mut hud = Hud::default();
        assert!(hud.current_unlock().is_none());
        hud.achievement(5501, "First steps", 5, "00234");
        hud.achievement(5502, "Second", 10, "00235");
        assert!(hud.current_unlock().is_none(), "waits for the badge");
        assert!(!hud.take_chime());
        let badge = Image { w: 64, h: 64, px: vec![0x336699; 64 * 64] };
        hud.achievement_badge("00234", Some(&badge));
        assert_eq!(hud.current_unlock().map(|u| (u.id, u.badge.is_some())), Some((5501, true)));
        assert!(hud.take_chime(), "the sound comes with the card");
        assert!(!hud.take_chime(), "once");
        assert_eq!(hud.current_unlock().map(|u| u.id), Some(5501), "stays while it has its time");
        hud.unlocks[0].shown = Some(Instant::now() - UNLOCK_FOR - Duration::from_millis(1));
        // The next one has no badge yet: after the short wait it comes without.
        hud.unlocks[1].queued = Instant::now() - BADGE_WAIT - Duration::from_millis(1);
        assert_eq!(hud.current_unlock().map(|u| (u.id, u.badge.is_some())), Some((5502, false)));
        assert!(hud.take_chime());
        hud.unlocks[0].shown = Some(Instant::now() - UNLOCK_FOR - Duration::from_millis(1));
        assert!(hud.current_unlock().is_none());
        // A badge that can't be had doesn't hold the card up.
        hud.achievement(5503, "Third", 1, "00236");
        hud.achievement_badge("00236", None);
        assert_eq!(hud.current_unlock().map(|u| u.id), Some(5503));
    }

    /// Every panel pocket-core draws on, landscape: ROCKNIX's H700, RK3566 and RK3326 rows (640x480, 720x480, 720x720,
    /// 960x544; the dArkOS port runs the 640x480 ones), the RG DS Plus and Brick's 1024x768, the Smart Pro's 1280x720, the
    /// Mini V1's 1280x960, the Mini V2's 1240x1080 and the 1080p Snapdragons.
    fn shipped_panels() -> Vec<(u32, u32)> {
        use crate::device_model::{H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};
        let mut v: Vec<(u32, u32)> = H700_BOARDS.iter().chain(RK3566_BOARDS).chain(RK3326_BOARDS).map(|b| b.screen).collect();
        v.extend([(1024, 768), (1280, 720), (1280, 960), crate::device::MINI_V2_SCREEN, (1920, 1080)]);
        v.sort();
        v.dedup();
        v
    }

    /// The class of the RK3566 bug (0.5.1): the GL overlay drew the 680-pixel level bar unchanged on a 640x480 panel, both
    /// ends cut off. Every piece over a game, at its longest, on every panel we ship, on the GL path and on the CPU copy
    /// (`soft_hud`), stays whole on the screen.
    #[test]
    fn every_overlay_piece_fits_every_shipped_panel_on_both_paths() {
        let mut text = Text::new();
        let fps = "120 FPS   EMU 240   CPU 100%   62 °C   Fan 45%   4.8 W";
        let badge = "Fast-forward 4x · Rewind";
        let toasts = [
            crate::first_game::NOTE,
            "Die Spielstände kommen nicht auf die Karte. Spiel speichern und beenden, dann die Karte prüfen.",
            "Zurück in den Moment ging nicht: neu gestartet. Der Moment liegt in Slot 2",
        ];
        let bars = [
            osd::Data::percent("Volume", 100).to_wire(),
            osd::Data::new("Helligkeit", "Extra dunkel 3", 0.0, false).to_wire(),
            osd::Data::new("Farbtemperatur", "Wärmer 10", 1.0, true).to_wire(),
            osd::Data::new("Battery low", "5%", 0.05, false).to_wire(),
        ];
        let mut hud = Hud::default();
        hud.achievement(1, "A very long achievement title that goes on and on and on and would never fit on one line of the card", 100, "");
        let mut misses = Vec::new();
        for (vw, vh) in shipped_panels() {
            // One set of functions for both: `Overlay::render`/`draw` (GL) and `SoftHud::piece`/`paint` (CPU copy, which
            // leaves the unlock card out) take raster and place from them; soft_hud's own test checks it draws them unclipped.
            {
                let path = "GL and CPU copy";
                let mut check = |what: &str, (x, y): (i32, i32), (w, h): (i32, i32)| {
                    if x < 0 || y < 0 || x + w > vw as i32 || y + h > vh as i32 {
                        misses.push(format!("{vw}x{vh} {path}: {what} at {x},{y} {w}x{h}"));
                    }
                };
                let mut pieces: Vec<(usize, &str)> = vec![(0, fps), (1, badge)];
                pieces.extend(toasts.iter().map(|t| (2, *t)));
                pieces.extend(bars.iter().map(|b| (3, b.as_str())));
                for (i, msg) in pieces {
                    let (w, h, _) = piece_raster(&mut text, i, msg, vw).unwrap();
                    check(&format!("piece {i} {msg:?}"), piece_at(i, (w, h), (vw, vh)), (w, h));
                }
                {
                    let u = hud.current_unlock().unwrap();
                    let (w, h, _) = unlock_raster(&mut text, u, vw);
                    for bar_up in [false, true] {
                        check(&format!("unlock card (bar up {bar_up})"), unlock_at((w, h), vw, bar_up), (w, h));
                    }
                }
            }
        }
        assert!(misses.is_empty(), "pieces cut off by the screen's edge:\n{}", misses.join("\n"));
    }

    #[test]
    fn a_halved_bar_keeps_the_unlock_card_below_it() {
        let mut text = Text::new();
        let (bw, bh, _) = piece_raster(&mut text, 3, &osd::Data::percent("Volume", 40).to_wire(), 640).unwrap();
        let (_, by) = piece_at(3, (bw, bh), (640, 480));
        let (_, cy) = unlock_at((300, 108), 640, true);
        assert!(cy >= by + bh, "card at {cy}, bar ends at {}", by + bh);
    }

    #[test]
    fn the_unlock_card_fits_long_titles_and_has_its_badge() {
        let mut text = Text::new();
        let mut hud = Hud::default();
        hud.achievement(1, "A very long achievement title that goes on and on and on and would never fit on one line of the card", 25, "");
        let u = hud.current_unlock().unwrap();
        let (w, h, buf) = unlock_raster(&mut text, u, 1240);
        assert!(w <= crate::unlock_card::PAD + crate::unlock_card::BADGE + 20 + CARD_TEXT_MAX + crate::unlock_card::PAD + 8 && h == crate::unlock_card::BADGE + 2 * crate::unlock_card::PAD, "{w}x{h}");
        assert_eq!(buf[0] >> 24, 0, "rounded corner is see-through");
        assert!(buf.contains(&0xffd3_9a2c), "the drawn mark stands in for a missing badge");
    }

    #[test]
    fn toasts_expire_and_fps_text_waits_for_its_first_interval() {
        let mut hud = Hud::default();
        assert_eq!(hud.toast_text(), "");
        hud.toast("Saved to slot 2");
        assert_eq!(hud.toast_text(), "Saved to slot 2");
        hud.toast = Some(("old".into(), Instant::now() - TOAST_FOR - Duration::from_millis(1)));
        assert_eq!(hud.toast_text(), "");
        hud.show_fps = true;
        hud.frame();
        assert!(hud.fps_text.is_empty(), "less than half a second has passed");
        hud.since = Instant::now() - Duration::from_secs(1);
        let tick = hud.frame().expect("a second has passed");
        assert_eq!((tick.frames, tick.emulated), (2, 0));
        assert!(tick.secs >= 1.0);
        assert!(hud.fps_text.contains("FPS") && hud.fps_text.contains("CPU"), "{}", hud.fps_text);
        assert!(hud.frame().is_none(), "the next half-second has only begun");
        // Back from a pause: the pause's time doesn't count.
        hud.since = Instant::now() - Duration::from_secs(30);
        hud.restart();
        assert!(hud.frame().is_none());
    }

    #[test]
    fn off_formats_nothing_and_starts_no_reader() {
        // Over the game on Off, as pocket-core sets it every frame (`over_game::Level`).
        let off = crate::over_game::Level::Off;
        let mut hud = Hud { show_fps: off.counter(), ..Hud::default() };
        hud.set_sensors(off.sensors());
        for _ in 0..3 {
            hud.since = Instant::now() - Duration::from_secs(1);
            assert!(hud.frame().is_some(), "Pixel Path's window still gets its half-seconds");
        }
        assert!(hud.fps_text.is_empty(), "no line formatted: {}", hud.fps_text);
        assert!(hud.sensors.is_none() && !hud.strip_shown(), "no reader thread, no strip");
        // What `Overlay::draw` checks before it touches GL: nothing to draw.
        assert!(hud.toast_text().is_empty() && hud.badge.is_empty() && hud.osd_text().is_empty() && hud.tint == [1.0; 3]);
        assert!(hud.current_unlock().is_none());
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_counter_takes_the_sensors_from_the_cache_and_leaves_out_what_is_missing() {
        use crate::osd_sensors::Watcher;
        let root = TestDir::new("hud-sensors");
        std::fs::create_dir_all(root.join("sys/class/thermal/thermal_zone0")).unwrap();
        std::fs::write(root.join("sys/class/thermal/thermal_zone0/temp"), "62400\n").unwrap();
        let tick = |hud: &mut Hud| {
            hud.since = Instant::now() - Duration::from_secs(1);
            hud.frame().expect("a second has passed");
        };
        let mut hud = Hud { show_fps: true, ..Hud::default() };
        tick(&mut hud);
        assert!(!hud.fps_text.contains("°C"), "plain On: no sensors, no reader thread: {}", hud.fps_text);
        let w = Watcher::start(root.to_path_buf(), root.join("battery"), Duration::from_millis(5), crate::i18n::Lang::En);
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while w.reads() == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        hud.use_sensors(w);
        tick(&mut hud);
        assert!(hud.fps_text.contains("CPU") && hud.fps_text.ends_with("   62 °C"), "{}", hud.fps_text);
        assert!(!hud.fps_text.contains("Fan") && !hud.fps_text.contains(" W") && !hud.fps_text.contains('?'), "no fan, no gauge: left out: {}", hud.fps_text);
        hud.set_sensors(false);
        tick(&mut hud);
        assert!(!hud.fps_text.contains("°C"), "{}", hud.fps_text);
    }
}
