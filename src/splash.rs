//! pocket-splash, the boot screen (docs/BOOT-SPLASH.md): its picture, its timing and the way a frame reaches the
//! screen, all without a screen, so the host tests run every part of it. `src/bin/pocket_splash.rs` is the program
//! around it: `/dev/fb0`, the console and the signals.
//!
//! The picture is pocket-ui's mark on black: the cartridge (`ui_art::Art::Logo`, whole pixels, two to four times its
//! size by the screen's height) over the "pocket-ui" wordmark (Barlow Condensed, Title, Chalk; sizes in `Metrics`),
//! and under the wordmark a short bar that crossfades through the consoles' colours, nothing else moving. It fades in
//! (400 ms),
//! and out (250 ms) when sway starts or the program is told to stop. Two states say something in words, never a blank:
//! the first start after setting up a card ("Getting ready for the first start…") and a start that takes longer than
//! a minute ("Still starting…"). A start that takes longer than 10 s for a reason pocket-ui knows says what it is doing
//! instead (`start_stage`: the card check after an unexpected power-off, with a thin bar and the time left).
//!
//! Under the bar a quiet line names the handheld ("for Anbernic RG35XX Plus", `device_label`), in Dust, when the device
//! is known; without one the picture is as before. The ROCKNIX cards show the same picture earlier, from the initramfs
//! (deploy/image/early-splash/, docs/BOOT-SPLASH.md "The early picture"): its art is this module's first frame
//! (`early_art`), and when it was shown (`EARLY_MARKER`) this program starts at full strength instead of fading in, so
//! the hand-over has no blink.
//!
//! Frames are painted in the screen's landscape size (`Scene`), only when something changes (`Timeline::next_change`:
//! nothing during the 1.2 s each colour holds), at most 30 a second, and only the part that changed is turned into the
//! frame buffer's pixel format and quarter turn (`convert`) and written.

use std::time::Duration;

use crate::gfx::{mix, Canvas};
use crate::settings::Motion;
use crate::start_stage::{Left, Stage, Status, SAY_AFTER};
use crate::text::{Face, Text};

pub const VOID: u32 = 0x000000;
pub const CHALK: u32 = 0xD9D6CE;
pub const DUST: u32 = 0x8A877F;
/// A stage bar's empty part: a shade over black, so the filled part (Dust) reads at a glance.
pub const STAGE_TRACK: u32 = 0x3A3833;
/// The colour bar's colours in turn: NES, GB, GBC, GBA, SNES, N64 (docs/DESIGN.md, system stripes).
pub const STRIPES: [u32; 6] = [0xC8102E, 0x8A9A3B, 0x2E8C9A, 0x5B4AA6, 0x7A6CB0, 0x2E7D32];

/// The picture comes up from black.
pub const FADE_IN: Duration = Duration::from_millis(400);
/// Each stripe colour holds this long, then crossfades to the next in `CROSS`.
pub const HOLD: Duration = Duration::from_millis(1200);
pub const CROSS: Duration = Duration::from_millis(400);
/// From the picture to black when sway starts or the program is told to stop.
pub const FADE_OUT: Duration = Duration::from_millis(250);
/// After this, a line says the start is taking longer.
pub const LATE: Duration = Duration::from_secs(60);
/// After this (120 colours, about three minutes) the bar holds still: nothing is drawn any more until the end.
pub const STILL_AFTER: Duration = Duration::from_millis(120 * 1600);
/// At most 30 frames a second.
pub const FRAME: Duration = Duration::from_millis(33);
/// A stage's bar and time left are drawn again this often (and the stage file read).
pub const STAGE_STEP: Duration = Duration::from_secs(1);

/// The picture's sizes at one screen height (`Metrics::for_height`): the cartridge takes whole pixels (two at 480 lines,
/// three from 720, four from 960), and the wordmark, the bar, the gaps and both lines grow with the height from the 480-line
/// design (the RG35XX Plus, the reference) by `h / 480` (at most 2), so the picture takes the same share of every screen
/// (before, only the cartridge grew and the Brick's picture was 38 % of its height, the Plus's 49 %).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Metrics {
    pub wordmark_px: u32,
    pub bar_h: i32,
    /// Between the cartridge's bottom and the wordmark's capitals, and from the wordmark's baseline to the bar.
    pub mark_gap: i32,
    pub bar_gap: i32,
    /// The device line: its size and its gap below the bar.
    pub sub_px: u32,
    pub sub_gap: i32,
    /// The first start's and the late line: centred, its baseline this far above the bottom edge.
    pub note_px: u32,
    pub note_from_bottom: i32,
}

/// The 480-line design: wordmark, bar, gaps, device line, note (px).
const BASE: (f32, f32, f32, f32, f32, f32, f32) = (50.0, 6.0, 28.0, 18.0, 24.0, 22.0, 22.0);

impl Metrics {
    pub fn for_height(h: u32) -> Metrics {
        let s = (h as f32 / 480.0).clamp(0.5, 2.0);
        let r = |v: f32| (v * s).round();
        let (wm, bar, mg, bg, sub, sg, note) = BASE;
        Metrics {
            wordmark_px: r(wm) as u32,
            bar_h: r(bar) as i32,
            mark_gap: r(mg) as i32,
            bar_gap: r(bg) as i32,
            sub_px: r(sub) as u32,
            sub_gap: r(sg) as i32,
            note_px: r(note) as u32,
            note_from_bottom: (h as f32 * 0.10).round() as i32,
        }
    }

    /// The sizes before 02.12.2026 (wordmark 50, 67 from 960 lines; bar 6): the Android app's start icon keeps them
    /// (`android_icon`, the APK's file).
    fn android(h: u32) -> Metrics {
        Metrics { wordmark_px: if mark_scale(h as i32) >= 4 { 67 } else { 50 }, bar_h: 6, mark_gap: 28, bar_gap: 18, ..Metrics::for_height(h) }
    }
}

const WORDMARK: &str = "pocket-ui";
/// Written by the early picture (deploy/image/post-flash.sh, in the initramfs; /run moves into the system with it):
/// the screen already shows this module's first frame, so the program starts at full strength.
pub const EARLY_MARKER: &str = "/run/pocket-splash-early";

pub const FIRST_START: &str = "Getting ready for the first start…";
pub const STILL_STARTING: &str = "Still starting…";

/// The line under the picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Note {
    None,
    FirstStart,
    Late,
    /// What a long start is doing (`start_stage`), from `start_stage::SAY_AFTER` on.
    Stage(Stage),
}

impl Note {
    /// Its English text.
    pub fn text(self) -> &'static str {
        match self {
            Note::None => "",
            Note::FirstStart => FIRST_START,
            Note::Late => STILL_STARTING,
            Note::Stage(s) => s.line().english(),
        }
    }

    /// In the current language (the boot screen's own small table, `i18n::splash_line`).
    pub fn shown_text(self) -> std::borrow::Cow<'static, str> {
        let lang = crate::i18n::current();
        match self {
            Note::None => std::borrow::Cow::Borrowed(""),
            Note::FirstStart => crate::i18n::splash_note(lang, true),
            Note::Late => crate::i18n::splash_note(lang, false),
            Note::Stage(s) => crate::i18n::splash_line(lang, s.line()),
        }
    }
}

/// A stage the program was told of (`Watch::stage`), as the timeline keeps it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StageSeen {
    pub status: Status,
    /// How long it had run when it was read, and when (the timeline's time).
    pub elapsed: Duration,
    pub read_at: Duration,
    /// When this stage was first seen (its line fades in from then, or from `SAY_AFTER`).
    pub first_at: Duration,
}

impl StageSeen {
    /// How long it has run at `t`, in whole seconds: the bar and the time left move once a second, so the picture is drawn
    /// once a second for them, not at every look the loop takes.
    fn elapsed_at(&self, t: Duration) -> Duration {
        Duration::from_secs((self.elapsed + t.saturating_sub(self.read_at)).as_secs())
    }
}

/// What one frame shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Look {
    /// How strongly the picture shows: 0 black, 255 full (the fades in and out).
    pub shown: u8,
    /// The colour bar's colour at full strength.
    pub stripe: u32,
    pub note: Note,
    /// How strongly the note shows.
    pub note_a: u8,
    /// A stage's thin bar under its line (0..=`start_stage::BAR_WAITS_AT`), None: no bar.
    pub bar: Option<u8>,
    /// A stage's time left, under the bar.
    pub left: Left,
}

/// `p` (0..1) eased in and out (half a sine wave): fades start and end softly.
fn ease(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    (1.0 - (p * std::f32::consts::PI).cos()) / 2.0
}

fn strength(p: f32) -> u8 {
    (ease(p) * 255.0).round() as u8
}

fn ratio(t: Duration, d: Duration) -> f32 {
    t.as_secs_f32() / d.as_secs_f32()
}

/// When what is on screen changes, from the program's start (t = 0).
#[derive(Clone, Debug)]
pub struct Timeline {
    pub motion: Motion,
    pub first_start: bool,
    /// When the fade to black began.
    pub stop_at: Option<Duration>,
    /// The early picture is on the screen already (`EARLY_MARKER`): no fade in, the first frame is the full picture
    /// (and the first start's note), exactly what the early picture shows.
    pub after_early: bool,
    /// What the start is doing, as last read (`set_stage`).
    pub stage: Option<StageSeen>,
    /// A stage's line comes this long after the start (`start_stage::SAY_AFTER`; at once in pocket-ui's own wait).
    pub say_after: Duration,
}

impl Timeline {
    pub fn new(motion: Motion, first_start: bool) -> Self {
        Self { motion, first_start, stop_at: None, after_early: false, stage: None, say_after: SAY_AFTER }
    }

    /// A stage's line from the first frame on (pocket-ui's own wait, `app_start_wait`: the start has been long already).
    pub fn saying_at_once(mut self) -> Self {
        self.say_after = Duration::ZERO;
        self
    }

    /// What the start is doing at `t`, read just now (None: nothing it knows of). The same stage keeps when its line
    /// first came; another one starts its own.
    pub fn set_stage(&mut self, now: Option<(Status, Duration)>, t: Duration) {
        self.stage = now.map(|(status, elapsed)| {
            let first_at = self.stage.filter(|s| s.status.stage == status.stage).map_or(t, |s| s.first_at);
            StageSeen { status, elapsed, read_at: t, first_at }
        });
    }

    /// The stage whose line shows at `t` (from `SAY_AFTER` on).
    fn stage_at(&self, t: Duration) -> Option<StageSeen> {
        self.stage.filter(|_| t >= self.say_after)
    }

    /// Takes over from the early picture: starts at full strength.
    pub fn after_early(mut self) -> Self {
        self.after_early = true;
        self
    }

    /// The fade in from black is skipped: Motion Off, or the early picture already shows it.
    fn starts_full(&self) -> bool {
        self.still() || self.after_early
    }

    /// Fade to black from `t` on (only the first call counts).
    pub fn stop(&mut self, t: Duration) {
        self.stop_at.get_or_insert(t);
    }

    fn still(&self) -> bool {
        self.motion == Motion::Off
    }

    /// How much is left of the picture as it fades out: 255 before the stop, 0 at its end.
    fn remaining(&self, t: Duration) -> u8 {
        match self.stop_at {
            None => 255,
            Some(s) if t < s => 255,
            Some(_) if self.still() => 0,
            Some(s) => 255 - strength(ratio(t - s, FADE_OUT)),
        }
    }

    pub fn look(&self, t: Duration) -> Look {
        let up = if self.starts_full() { 255 } else { strength(ratio(t, FADE_IN)) };
        let left = self.remaining(t) as u32;
        let stage = self.stage_at(t);
        let (note, since) = if let Some(s) = stage {
            (Note::Stage(s.status.stage), s.first_at.max(self.say_after))
        } else if t >= LATE {
            (Note::Late, LATE)
        } else if self.first_start {
            (Note::FirstStart, Duration::ZERO)
        } else {
            (Note::None, Duration::ZERO)
        };
        let progress = stage.map(|s| s.status.progress(s.elapsed_at(t)));
        let note_up = if self.still() || note == Note::None || (self.after_early && note == Note::FirstStart) {
            255
        } else {
            strength(ratio(t - since, FADE_IN))
        };
        Look {
            shown: (up as u32 * left / 255) as u8,
            stripe: self.stripe(t),
            note,
            note_a: if note == Note::None { 0 } else { (note_up as u32 * left / 255) as u8 },
            bar: progress.and_then(|p| p.fill),
            left: progress.map_or(Left::Unknown, |p| p.left),
        }
    }

    /// The stripe's colour at `t`: each colour holds, then crossfades to the next; still from `STILL_AFTER` on and
    /// with Motion Off.
    fn stripe(&self, t: Duration) -> u32 {
        if self.still() {
            return STRIPES[0];
        }
        let t = t.min(STILL_AFTER);
        let seg = HOLD + CROSS;
        let k = (t.as_millis() / seg.as_millis()) as usize;
        let within = t - seg * k as u32;
        let (a, b) = (STRIPES[k % STRIPES.len()], STRIPES[(k + 1) % STRIPES.len()]);
        if within < HOLD {
            a
        } else {
            mix(a, b, strength(ratio(within - HOLD, CROSS)) as u32)
        }
    }

    /// The fade to black is over: the program can end.
    pub fn finished(&self, t: Duration) -> bool {
        self.stop_at.is_some() && self.remaining(t) == 0
    }

    /// When the picture next changes after `t`: the next frame during a fade or a crossfade, the end of a hold, the
    /// minute the late note comes; None when nothing changes any more until the program is told to stop.
    pub fn next_change(&self, t: Duration) -> Option<Duration> {
        if self.finished(t) {
            return None;
        }
        let frame = t + FRAME;
        let fading = |from: Duration, d: Duration| !self.still() && t >= from && t < from + d;
        let stage_from = self.stage.map(|s| s.first_at.max(self.say_after));
        if (!self.after_early && fading(Duration::ZERO, FADE_IN))
            || self.stop_at.is_some_and(|s| t >= s)
            || fading(LATE, FADE_IN)
            || stage_from.is_some_and(|f| fading(f, FADE_IN))
        {
            return Some(frame);
        }
        let mut next: Option<Duration> = (t < LATE).then_some(LATE);
        // A stage: its line comes at `SAY_AFTER`; then its bar and time left move, looked at once a second.
        if let Some(f) = stage_from {
            let at = if t < f { f } else { t + STAGE_STEP };
            next = Some(next.map_or(at, |n| n.min(at)));
        }
        if !self.still() && t < STILL_AFTER {
            let seg = HOLD + CROSS;
            let k = (t.as_millis() / seg.as_millis()) as u32;
            let within = t - seg * k;
            let at = if within < HOLD { seg * k + HOLD } else { frame };
            next = Some(next.map_or(at, |n| n.min(at)));
        }
        if let Some(s) = self.stop_at.filter(|s| *s > t) {
            next = Some(next.map_or(s, |n| n.min(s)));
        }
        next
    }
}

/// A rectangle in the picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn union(self, o: Rect) -> Rect {
        let (x0, y0) = (self.x.min(o.x), self.y.min(o.y));
        let (x1, y1) = ((self.x + self.w).max(o.x + o.w), (self.y + self.h).max(o.y + o.h));
        Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    /// Cut to a `w` x `h` picture.
    pub fn clip(self, w: i32, h: i32) -> Rect {
        let (x0, y0) = (self.x.clamp(0, w), self.y.clamp(0, h));
        let (x1, y1) = ((self.x + self.w).clamp(0, w), (self.y + self.h).clamp(0, h));
        Rect { x: x0, y: y0, w: (x1 - x0).max(0), h: (y1 - y0).max(0) }
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// The picture at one screen size (landscape as the player holds the Pocket).
pub struct Scene {
    pub w: i32,
    pub h: i32,
    text: Text,
    /// Its sizes at this height (`Metrics`), and the wordmark's width.
    pub m: Metrics,
    wordmark_w: i32,
    /// The device line under the bar (`device_label`), and its width; None: no line.
    subtitle: Option<String>,
    sub_w: i32,
}

/// How many screen pixels a pixel of the cartridge takes: 2 at 480 lines, 3 at 720, 4 from 960 (whole numbers keep
/// pixel art crisp).
pub fn mark_scale(h: i32) -> i32 {
    (h / 240).clamp(1, 4)
}

impl Scene {
    /// The embedded Barlow only: no theme fonts and no system font are opened during the boot.
    pub fn new(w: u32, h: u32) -> Self {
        Self::with_subtitle(w, h, None)
    }

    /// The picture with the device line under the bar (an empty text is no line).
    pub fn with_subtitle(w: u32, h: u32, subtitle: Option<&str>) -> Self {
        Self::with_metrics(w, h, subtitle, Metrics::for_height(h))
    }

    /// The picture drawn with `text` (pocket-ui's own window: the embedded Barlow with the system's CJK font behind it,
    /// `Text::builtin_with_cjk`, so a Chinese, Japanese or Korean line shows).
    pub fn with_text(w: u32, h: u32, subtitle: Option<&str>, text: Text) -> Self {
        Self::with_metrics_text(w, h, subtitle, Metrics::for_height(h), text)
    }

    fn with_metrics(w: u32, h: u32, subtitle: Option<&str>, m: Metrics) -> Self {
        Self::with_metrics_text(w, h, subtitle, m, Text::builtin())
    }

    fn with_metrics_text(w: u32, h: u32, subtitle: Option<&str>, m: Metrics, mut text: Text) -> Self {
        let wordmark_w = text.width_drawable(Face::Title, m.wordmark_px, WORDMARK);
        let subtitle = subtitle.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let sub_w = subtitle.as_deref().map_or(0, |s| text.width_drawable(Face::Body, m.sub_px, s));
        Self { w: w as i32, h: h as i32, text, m, wordmark_w, subtitle, sub_w }
    }

    pub fn subtitle(&self) -> Option<&str> {
        self.subtitle.as_deref()
    }

    fn mark_size(&self) -> (i32, i32) {
        crate::ui_art::size(crate::ui_art::Art::Logo, mark_scale(self.h))
    }

    /// The wordmark's capitals, about three quarters of its size.
    fn caps(&self) -> i32 {
        self.m.wordmark_px as i32 * 3 / 4
    }

    /// The device line's height in the picture: its capitals (three quarters of its size) and the gap above them; 0
    /// without one. Descenders (the "y" of Powkiddy) hang below like the wordmark's.
    fn sub_h(&self) -> i32 {
        if self.subtitle.is_some() { self.m.sub_gap + self.m.sub_px as i32 * 3 / 4 } else { 0 }
    }

    /// The whole picture: the cartridge, the wordmark, the bar and the device line, in the middle of the screen.
    pub fn picture_rect(&self) -> Rect {
        let (mw, mh) = self.mark_size();
        let h = mh + self.m.mark_gap + self.caps() + self.m.bar_gap + self.m.bar_h + self.sub_h();
        let w = mw.max(self.wordmark_w).max(self.sub_w);
        Rect { x: (self.w - w) / 2, y: (self.h - h) / 2, w, h }
    }

    fn baseline(&self) -> i32 {
        let r = self.picture_rect();
        r.y + self.mark_size().1 + self.m.mark_gap + self.caps()
    }

    /// The colour bar under the wordmark, as wide as it.
    pub fn bar_rect(&self) -> Rect {
        Rect { x: (self.w - self.wordmark_w) / 2, y: self.baseline() + self.m.bar_gap, w: self.wordmark_w, h: self.m.bar_h }
    }

    /// The device line's box (its baseline at the bottom, room for descenders below), None without one.
    pub fn subtitle_rect(&self) -> Option<Rect> {
        self.subtitle.as_ref()?;
        let base = self.bar_rect().y + self.m.bar_h + self.sub_h();
        let caps = self.m.sub_px as i32 * 3 / 4;
        Some(Rect { x: (self.w - self.sub_w) / 2, y: base - caps, w: self.sub_w, h: caps + self.m.sub_px as i32 / 3 })
    }

    /// The note's band near the bottom, the whole width (the note itself is centred in it), down far enough for a stage's
    /// bar and time left under its line.
    pub fn note_rect(&self) -> Rect {
        let base = self.h - self.m.note_from_bottom;
        let top = self.stage_base(true);
        let px = self.m.note_px as i32;
        let (_, _, _, left_px) = self.stage_block();
        let bottom = (top + self.stage_drop() + left_px as i32 / 3).max(base + px / 2);
        Rect { x: 0, y: top - px - 8, w: self.w, h: bottom - (top - px - 8) }
    }

    /// The line's baseline: the note's, or with a bar and time left under it (`block`) raised just enough that the time
    /// left keeps 5.5 % of the height clear of the bottom edge (rounded corners, bezels).
    fn stage_base(&self, block: bool) -> i32 {
        let base = self.h - self.m.note_from_bottom;
        if !block {
            return base;
        }
        let (_, _, _, left_px) = self.stage_block();
        let floor = self.h - (self.h as f32 * 0.055).round() as i32;
        base - (base + self.stage_drop() + left_px as i32 / 4 - floor).max(0)
    }

    /// A stage's block under its line, from the note's sizes: the gap to the bar, the bar's thickness, the gap from the bar
    /// to the time left's baseline, and the time left's size. Compact enough for the tenth of the height under the line.
    fn stage_block(&self) -> (i32, i32, i32, u32) {
        let px = self.m.note_px as i32;
        let left_px = (self.m.note_px * 4 / 5).max(10);
        ((px * 3 / 4).max(7), (self.m.bar_h * 2 / 3).max(3), (px * 3 / 10).max(4) + left_px as i32 * 3 / 4, left_px)
    }

    /// How far under the line's baseline the time left's baseline sits (the line keeps its place; its bar and time left
    /// take the margin under it).
    fn stage_drop(&self) -> i32 {
        let (g1, bar, g2, _) = self.stage_block();
        g1 + bar + g2
    }

    /// The thin bar of a stage, as wide as the wordmark (and its colour bar), under the line at `note_base`.
    pub fn stage_bar_rect(&self, note_base: i32) -> Rect {
        let (g1, bar, _, _) = self.stage_block();
        let w = self.wordmark_w.min(self.w - 2 * (self.m.note_px as i32).max(16));
        Rect { x: (self.w - w) / 2, y: note_base + g1, w, h: bar }
    }

    /// One centred line at `base`, made smaller where it would not fit the width (a portrait frame buffer shown unturned:
    /// 544 wide; a long German line). Returns the size it took.
    fn centred_line(&mut self, c: &mut Canvas, t: &str, px: u32, base: i32, colour: u32) -> u32 {
        let room = self.w - 2 * (self.m.note_px as i32).max(16);
        let mut px = px;
        let mut nw = self.text.width_drawable(Face::Body, px, t);
        while nw > room && px > 12 {
            px -= 1;
            nw = self.text.width_drawable(Face::Body, px, t);
        }
        self.text.draw_drawable(c, Face::Body, px, (self.w - nw) / 2, base, colour, t);
        px
    }

    /// The whole frame.
    pub fn paint(&mut self, c: &mut Canvas, look: &Look) {
        c.clear(VOID);
        if look.shown > 0 {
            let a = look.shown as u32;
            let (mw, _) = self.mark_size();
            let r = self.picture_rect();
            paint_mark(c, (self.w - mw) / 2, r.y, mark_scale(self.h), a);
            let x = (self.w - self.wordmark_w) / 2;
            self.text.draw_drawable(c, Face::Title, self.m.wordmark_px, x, self.baseline(), mix(VOID, CHALK, a), WORDMARK);
            self.paint_bar(c, look);
            if let (Some(sub), Some(sr)) = (self.subtitle.clone(), self.subtitle_rect()) {
                let base = self.bar_rect().y + self.m.bar_h + self.sub_h();
                self.text.draw_drawable(c, Face::Body, self.m.sub_px, sr.x, base, mix(VOID, DUST, a), &sub);
            }
        }
        if look.note_a > 0 {
            let a = look.note_a as u32;
            let t = look.note.shown_text();
            let left = look.left.text();
            let base = self.stage_base(look.bar.is_some() || left.is_some());
            let line_px = self.centred_line(c, &t, self.m.note_px, base, mix(VOID, DUST, a));
            // A stage with an estimate: its bar and the time left under the line.
            if let Some(fill) = look.bar {
                let r = self.stage_bar_rect(base);
                c.rect(r.x, r.y, r.w, r.h, mix(VOID, STAGE_TRACK, a));
                c.rect(r.x, r.y, r.w * fill as i32 / 255, r.h, mix(VOID, DUST, a));
            }
            if let Some(left) = left {
                // Never larger than four fifths of the line above it (which a narrow screen makes smaller).
                let (_, _, _, px) = self.stage_block();
                self.centred_line(c, &left, px.min((line_px * 4 / 5).max(8)), base + self.stage_drop(), mix(VOID, DUST, a));
            }
        }
    }

    fn paint_bar(&self, c: &mut Canvas, look: &Look) {
        let r = self.bar_rect();
        c.rect(r.x, r.y, r.w, r.h, mix(VOID, look.stripe, look.shown as u32));
    }

    /// Brings `c`, which shows `prev`, to `look`, and returns the part that changed: only the bar while just its
    /// colour moves, the whole frame the first time, None when nothing changed.
    pub fn update(&mut self, c: &mut Canvas, prev: Option<&Look>, look: &Look) -> Option<Rect> {
        let changed = match prev {
            None => Rect { x: 0, y: 0, w: self.w, h: self.h },
            Some(p) if p == look => return None,
            Some(p) if (p.shown, p.note, p.note_a, p.bar, p.left) == (look.shown, look.note, look.note_a, look.bar, look.left) => {
                self.paint_bar(c, look);
                return Some(self.bar_rect().clip(self.w, self.h));
            }
            Some(_) => {
                let r = self.picture_rect().union(self.note_rect());
                self.subtitle_rect().map_or(r, |s| r.union(s))
            }
        };
        self.paint(c, look);
        Some(changed.clip(self.w, self.h))
    }
}

/// The Android app's start picture (`android/res/drawable-nodpi/splash_mark.png`, the system splash's icon and the
/// window's background before Android 12; docs/BOOT-SPLASH.md "On Android"): the boot screen's picture as the Mini V2's
/// 1240x1080 shows it (cartridge four times its pixels, wordmark 67, the bar in its first colour), on black, cut to a
/// square. Android draws the icon in a 240 dp square and shows only the circle two thirds as wide in its middle, so the
/// square is half again the picture's diagonal: the whole picture stays in that circle, and at the Mini V2's 2.0 the
/// 240 dp are about the square's own size. Returns the side and the pixels (0xRRGGBB, rows top down).
pub fn android_icon() -> (u32, Vec<u32>) {
    let (w, h) = ANDROID_ICON_FROM;
    // Its own sizes, as before 02.12.2026 (the picture on Android did not change with the boot screen's).
    let mut scene = Scene::with_metrics(w, h, None, Metrics::android(h));
    let mut buf = vec![VOID; (w * h) as usize];
    scene.paint(&mut Canvas::new(&mut buf, w, h), &Timeline::new(Motion::Off, false).look(Duration::ZERO));
    let r = scene.picture_rect();
    let diagonal = ((r.w * r.w + r.h * r.h) as f32).sqrt();
    let side = ((diagonal * 1.5).ceil() as i32).min(h as i32);
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    let (x0, y0) = (cx - side / 2, cy - side / 2);
    let mut out = vec![VOID; (side * side) as usize];
    for y in 0..side {
        for x in 0..side {
            let (sx, sy) = (x0 + x, y0 + y);
            if (0..w as i32).contains(&sx) && (0..h as i32).contains(&sy) {
                out[(y * side + x) as usize] = buf[(sy * w as i32 + sx) as usize];
            }
        }
    }
    (side as u32, out)
}

/// The screen the Android start picture is cut from: the Mini V2's.
pub const ANDROID_ICON_FROM: (u32, u32) = (1240, 1080);

/// The device line under the bar: "for " and the name people know the handheld by (`Model::name`), with the one
/// names that are not the ones players use shortened (ROCKNIX's "Game Console R36S" is the R36S, its "Generic EE clone" an EE
/// clone). Stays English in every language, as the name does on the About page.
pub fn device_label(model: crate::device::Model) -> String {
    let name = match model.name() {
        "Game Console R36S" => "R36S",
        "Generic EE clone" => "EE clone",
        n => n,
    };
    format!("for {name}")
}

/// The device line for a `POCKETUI_DEVICE` short name (`Model::key`, the image kit's art list), None for an unknown one.
pub fn device_label_for_key(key: &str) -> Option<String> {
    crate::device::from_override(key).model.filter(|m| m.key() == key.trim()).map(device_label)
}

/// One piece of the early picture (deploy/image/early-splash/): a part of the first frame at one screen size, kept
/// as runs of one colour. The program in the initramfs draws it where it was on a screen of exactly that size (in
/// the middle of any other), turned by fbcon's rotate as `convert` turns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlyArt {
    pub ref_w: u32,
    pub ref_h: u32,
    pub rect: Rect,
    /// (count 1..=255, r, g, b) runs, rows top down.
    pub rle: Vec<u8>,
}

/// The early art file's first 8 bytes (then ref_w, ref_h, x, y, w, h as u16 and the runs' length as u32, little endian).
pub const EARLY_ART_MAGIC: &[u8; 8] = b"PUSPLSH1";

impl EarlyArt {
    pub fn to_file(&self) -> Vec<u8> {
        let mut out = EARLY_ART_MAGIC.to_vec();
        for v in [self.ref_w, self.ref_h, self.rect.x as u32, self.rect.y as u32, self.rect.w as u32, self.rect.h as u32] {
            out.extend_from_slice(&(v as u16).to_le_bytes());
        }
        out.extend_from_slice(&(self.rle.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.rle);
        out
    }

    /// The pixels again (0RGB, `rect.w` x `rect.h`), for the tests.
    pub fn decode(&self) -> Vec<u32> {
        let mut px = Vec::with_capacity((self.rect.w * self.rect.h) as usize);
        for run in self.rle.chunks(4) {
            let rgb = (run[1] as u32) << 16 | (run[2] as u32) << 8 | run[3] as u32;
            px.extend(std::iter::repeat_n(rgb, run[0] as usize));
        }
        px
    }
}

fn rle(px: &[u32], w: u32, r: Rect) -> Vec<u8> {
    let mut out = Vec::new();
    let mut run: Option<(u32, u8)> = None;
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let p = px[(y as u32 * w + x as u32) as usize] & 0xff_ffff;
            run = match run {
                Some((c, n)) if c == p && n < 255 => Some((c, n + 1)),
                Some((c, n)) => {
                    out.extend_from_slice(&[n, (c >> 16) as u8, (c >> 8) as u8, c as u8]);
                    Some((p, 1))
                }
                None => Some((p, 1)),
            };
        }
    }
    if let Some((c, n)) = run {
        out.extend_from_slice(&[n, (c >> 16) as u8, (c >> 8) as u8, c as u8]);
    }
    out
}

/// The smallest rectangle inside `within` holding every pixel that is not black.
fn lit_rect(px: &[u32], w: u32, within: Rect) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in within.y..within.y + within.h {
        for x in within.x..within.x + within.w {
            if px[(y as u32 * w + x as u32) as usize] & 0xff_ffff != VOID {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if x0 > x1 { Rect { x: 0, y: 0, w: 0, h: 0 } } else { Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } }
}

/// The first frame this program shows at `w` x `h` (the full picture, the bar in its first colour; with the first
/// start's note when `first_start`): what the early picture must match pixel for pixel.
pub fn first_frame(w: u32, h: u32, subtitle: Option<&str>, first_start: bool) -> Vec<u32> {
    let mut scene = Scene::with_subtitle(w, h, subtitle);
    let mut buf = vec![VOID; (w * h) as usize];
    let look = Timeline::new(Motion::Full, first_start).after_early().look(Duration::ZERO);
    scene.paint(&mut Canvas::new(&mut buf, w, h), &look);
    buf
}

/// The early picture at `w` x `h`: the lit part of the first frame (without the note; the program clears the rest of
/// the screen to black).
pub fn early_art(w: u32, h: u32, subtitle: Option<&str>) -> EarlyArt {
    let px = first_frame(w, h, subtitle, false);
    let rect = lit_rect(&px, w, Rect { x: 0, y: 0, w: w as i32, h: h as i32 });
    EarlyArt { ref_w: w, ref_h: h, rect, rle: rle(&px, w, rect) }
}

/// The first start's note at `w` x `h` alone ("Getting ready for the first start…"), drawn over the early picture once
/// STORAGE shows a card that is not set up yet (ROCKNIX's /storage/.configured missing, as `pocket-splash` decides).
pub fn early_note(w: u32, h: u32) -> EarlyArt {
    // The note alone (the picture not shown), painted as the program paints it: nothing of the picture comes into its art.
    let mut scene = Scene::new(w, h);
    let mut px = vec![VOID; (w * h) as usize];
    let look = Look { shown: 0, ..Timeline::new(Motion::Full, true).after_early().look(Duration::ZERO) };
    scene.paint(&mut Canvas::new(&mut px, w, h), &look);
    let rect = lit_rect(&px, w, scene.note_rect().clip(w as i32, h as i32));
    EarlyArt { ref_w: w, ref_h: h, rect, rle: rle(&px, w, rect) }
}

/// Every art file of the early picture for the image kit's cards (deploy/image/early-splash/cards.txt, the manifest's
/// text): `<key>.rle` per handheld the cards name (its line, at its screen size), for a "generic" card every row of its
/// family's table and `index-<family>` (the device tree's model and compatible entries per row, for the program to pick
/// by), `plain.rle` (no line, 640x480: a generic card's art for a handheld not in its table) and `note-<W>x<H>.rle` per
/// size. Sorted by name; an unknown family, key or generic family is an error.
pub fn early_art_files(manifest: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    use crate::device::{rk3566_tree_model, Model, RK3566_BOARDS};
    use std::collections::BTreeMap;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut sizes = std::collections::BTreeSet::new();
    let add = |files: &mut BTreeMap<String, Vec<u8>>, sizes: &mut std::collections::BTreeSet<(u32, u32)>, key: &str, model: Model| {
        let (w, h) = model.screen();
        sizes.insert((w, h));
        files.entry(format!("{key}.rle")).or_insert_with(|| early_art(w, h, Some(&device_label(model))).to_file());
    };
    for line in manifest.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [family, _kit_model, key] = f[..] else { return Err(format!("cards.txt: '{line}' is not 'FAMILY MODEL KEY'")) };
        if key == "generic" {
            if family != "RK3566" {
                return Err(format!("cards.txt: no generic table for {family}"));
            }
            let mut index = String::new();
            for b in RK3566_BOARDS {
                add(&mut files, &mut sizes, b.key, Model::Rk3566(b));
                index.push_str(&format!("model {} {}\n", b.key, rk3566_tree_model(b)));
                for c in b.compatible {
                    index.push_str(&format!("compatible {} {c}\n", b.key));
                }
            }
            files.insert(format!("index-{}", family.to_ascii_lowercase()), index.into_bytes());
            files.insert("plain.rle".into(), early_art(640, 480, None).to_file());
            sizes.insert((640, 480));
            continue;
        }
        let model = crate::device::from_override(key).model.filter(|m| m.key() == key).ok_or_else(|| format!("cards.txt: unknown handheld '{key}'"))?;
        add(&mut files, &mut sizes, key, model);
    }
    for (w, h) in sizes {
        files.insert(format!("note-{w}x{h}.rle"), early_note(w, h).to_file());
    }
    Ok(files.into_iter().collect())
}

/// The cartridge at (x, y), `k` screen pixels a pixel, faded towards black by `a` (0..=255).
fn paint_mark(c: &mut Canvas, x: i32, y: i32, k: i32, a: u32) {
    let Some(s) = crate::ui_art::get(crate::ui_art::Art::Logo) else { return };
    for sy in 0..s.h as i32 {
        for sx in 0..s.w as i32 {
            let p = s.px[(sy * s.w as i32 + sx) as usize];
            if p >> 24 != 0 {
                c.rect(x + sx * k, y + sy * k, k, k, mix(VOID, p & 0xff_ffff, a));
            }
        }
    }
}

/// How the frame buffer's picture is turned against the screen: `/sys/class/graphics/fbcon/rotate`, the same value
/// ROCKNIX turns sway's output and pocket-ui turns touch by (1 on both Minis, 3 on the Pocket 5 and Flip 2).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    None,
    /// FB_ROTATE_CW: the picture's top left corner is at the panel's top right.
    Cw,
    Ud,
    /// FB_ROTATE_CCW: the picture's top left corner is at the panel's bottom left.
    Ccw,
}

impl Turn {
    pub fn from_fbcon(s: &str) -> Turn {
        match s.trim() {
            "1" => Turn::Cw,
            "2" => Turn::Ud,
            "3" => Turn::Ccw,
            _ => Turn::None,
        }
    }

    /// The turn on a handheld whose swivel turns the screen (the RG Rotate, `Device::lid_turns_screen`): its
    /// `fbcon/rotate` stays 0, sway's output turns with the swivel (ROCKNIX's `lid-rotate`, the transforms
    /// `system.lid.transform_open` / `transform_closed` of `cfg`, as `touch::SwivelTurns` reads them), and U-Boot's picture
    /// turns the same way. `turned`: the swivel's level at the start (None: unknown, the frame buffer's turn stays).
    /// Every other handheld, and a set `fbcon/rotate`, keep `self`.
    pub fn with_swivel(self, swivel_screen: bool, turned: Option<bool>, cfg: &str) -> Turn {
        let (true, Turn::None, Some(turned)) = (swivel_screen, self, turned) else { return self };
        match crate::touch::SwivelTurns::from_cfg(cfg).for_level(turned) {
            // `Rotation::from_fbcon`: fbcon 1 is Deg270, 3 is Deg90.
            crate::touch::Rotation::Deg270 => Turn::Cw,
            crate::touch::Rotation::Deg180 => Turn::Ud,
            crate::touch::Rotation::Deg90 => Turn::Ccw,
            crate::touch::Rotation::Deg0 => Turn::None,
        }
    }

    /// The picture's size for a frame buffer of `xres` x `yres`.
    pub fn picture_size(self, xres: u32, yres: u32) -> (u32, u32) {
        match self {
            Turn::Cw | Turn::Ccw => (yres, xres),
            Turn::None | Turn::Ud => (xres, yres),
        }
    }
}

/// A frame buffer's layout, from `FBIOGET_VSCREENINFO` and `FBIOGET_FSCREENINFO`: never assumes width x 4 bytes a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Format {
    pub xres: u32,
    pub yres: u32,
    /// Bytes from one row to the next (can be more than xres x bytes per pixel).
    pub line_length: u32,
    /// 2, 3 or 4.
    pub bytes: u32,
    /// (offset, length) of red, green and blue in a pixel.
    pub red: (u32, u32),
    pub green: (u32, u32),
    pub blue: (u32, u32),
}

impl Format {
    /// XRGB8888 with rows of exactly `xres` pixels (the host tests' and snapshots' layout).
    pub fn xrgb(xres: u32, yres: u32) -> Format {
        Format { xres, yres, line_length: xres * 4, bytes: 4, red: (16, 8), green: (8, 8), blue: (0, 8) }
    }

    /// Whether this program can write it.
    pub fn usable(&self) -> Result<(), String> {
        let fits = |(off, len): (u32, u32)| (1..=8).contains(&len) && off + len <= self.bytes * 8;
        if !(2..=4).contains(&self.bytes) || !fits(self.red) || !fits(self.green) || !fits(self.blue) {
            return Err(format!("pixel format not supported ({} bytes, r {:?} g {:?} b {:?})", self.bytes, self.red, self.green, self.blue));
        }
        if self.xres == 0 || self.yres == 0 || self.line_length < self.xres * self.bytes {
            return Err(format!("frame buffer {}x{} with {} bytes a row", self.xres, self.yres, self.line_length));
        }
        Ok(())
    }

    /// The bytes of the frame buffer's visible picture.
    pub fn frame_len(&self) -> usize {
        self.line_length as usize * self.yres as usize
    }

    fn encode(&self, rgb: u32) -> u32 {
        let ch = |v: u32, (off, len): (u32, u32)| (v >> (8 - len)) << off;
        ch((rgb >> 16) & 0xff, self.red) | ch((rgb >> 8) & 0xff, self.green) | ch(rgb & 0xff, self.blue)
    }

    fn is_xrgb(&self) -> bool {
        self.bytes == 4 && self.red == (16, 8) && self.green == (8, 8) && self.blue == (0, 8)
    }
}

/// Puts the part `r` of the picture `src` (`w` x `h`, 0RGB) into `dst`, the frame buffer's bytes in `fmt`, turned by
/// `turn`. Returns the frame buffer rows it touched (`y0..y1`): the program writes only those.
pub fn convert(src: &[u32], w: u32, h: u32, r: Rect, turn: Turn, fmt: &Format, dst: &mut [u8]) -> (usize, usize) {
    let r = r.clip(w as i32, h as i32);
    if r.is_empty() {
        return (0, 0);
    }
    let (xres, yres) = (fmt.xres as i32, fmt.yres as i32);
    // The same rectangle on the frame buffer.
    let (px0, py0, pw, ph) = match turn {
        Turn::None => (r.x, r.y, r.w, r.h),
        Turn::Cw => (xres - r.y - r.h, r.x, r.h, r.w),
        Turn::Ud => (xres - r.x - r.w, yres - r.y - r.h, r.w, r.h),
        Turn::Ccw => (r.y, yres - r.x - r.w, r.h, r.w),
    };
    let fast = fmt.is_xrgb();
    let (line, bytes, w) = (fmt.line_length as usize, fmt.bytes as usize, w as i32);
    for py in py0.max(0)..(py0 + ph).min(yres) {
        let row = &mut dst[py as usize * line..py as usize * line + line];
        for px in px0.max(0)..(px0 + pw).min(xres) {
            let (lx, ly) = match turn {
                Turn::None => (px, py),
                Turn::Cw => (py, xres - 1 - px),
                Turn::Ud => (xres - 1 - px, yres - 1 - py),
                Turn::Ccw => (yres - 1 - py, px),
            };
            let v = src[(ly * w + lx) as usize];
            let at = px as usize * bytes;
            if fast {
                row[at..at + 4].copy_from_slice(&(v & 0xff_ffff).to_le_bytes());
            } else {
                row[at..at + bytes].copy_from_slice(&fmt.encode(v).to_le_bytes()[..bytes]);
            }
        }
    }
    (py0.max(0) as usize, (py0 + ph).min(yres) as usize)
}

/// Where the frames go: `/dev/fb0` in the program, a buffer in the tests.
pub trait Screen {
    /// Writes rows `y0..y1` of `frame` (the whole frame buffer, `Format::frame_len` bytes) to the screen.
    fn write_rows(&mut self, frame: &[u8], y0: usize, y1: usize) -> std::io::Result<()>;
    /// Whether another program has taken the screen (sway is DRM master: the frame buffer refuses to pan).
    fn taken(&mut self) -> bool;
}

/// The program's clock: real time in the program, simulated in the tests.
pub trait Clock {
    /// Time since the start.
    fn now(&self) -> Duration;
    /// Sleeps for `d`, or less when a signal comes.
    fn sleep(&mut self, d: Duration);
}

/// What the program watches besides the clock.
pub trait Watch {
    /// SIGTERM or SIGINT came.
    fn told_to_stop(&mut self) -> bool;
    /// sway (or its start scripts) runs: it takes the screen in a moment.
    fn sway_starting(&mut self) -> bool;
    /// What the start is doing now and how long it has run (`start_stage`), asked once a second; None: nothing known.
    fn stage(&mut self) -> Option<(Status, Duration)> {
        None
    }
}

/// How often sway and the screen are looked at; also the longest sleep, so a stop is seen within it.
pub const CHECK: Duration = Duration::from_millis(200);

/// Why the program ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ended {
    /// Told to stop (SIGTERM, SIGINT): faded out.
    Stopped,
    /// sway started: faded out.
    Sway,
    /// Another program shows its picture already: ended at once.
    Taken,
    /// The screen refused a write.
    Failed(String),
}

/// What `run` did, for the log line and the tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub ended: Ended,
    pub frames: u32,
    /// Bytes written to the screen.
    pub bytes: u64,
}

/// Shows the picture until sway starts, the program is told to stop or the screen is taken; fades out at the end
/// (not when taken: the screen is no longer ours).
pub fn run(scene: &mut Scene, screen: &mut dyn Screen, fmt: &Format, turn: Turn, mut timeline: Timeline, clock: &mut dyn Clock, watch: &mut dyn Watch) -> Report {
    let (w, h) = (scene.w as u32, scene.h as u32);
    let mut picture = vec![VOID; w as usize * h as usize];
    let mut frame = vec![0u8; fmt.frame_len()];
    let mut prev: Option<Look> = None;
    let mut why = Ended::Stopped;
    let mut next_check = Duration::ZERO;
    let mut next_stage = Duration::ZERO;
    let mut report = Report { ended: Ended::Stopped, frames: 0, bytes: 0 };
    loop {
        let t = clock.now();
        if t >= next_stage && timeline.stop_at.is_none() {
            timeline.set_stage(watch.stage(), t);
            next_stage = t + STAGE_STEP;
        }
        if t >= next_check {
            if screen.taken() {
                report.ended = Ended::Taken;
                return report;
            }
            if timeline.stop_at.is_none() && watch.sway_starting() {
                why = Ended::Sway;
                timeline.stop(t);
            }
            next_check = t + CHECK;
        }
        if timeline.stop_at.is_none() && watch.told_to_stop() {
            why = Ended::Stopped;
            timeline.stop(t);
        }
        let look = timeline.look(t);
        let mut c = Canvas::new(&mut picture, w, h);
        if let Some(r) = scene.update(&mut c, prev.as_ref(), &look) {
            let (y0, y1) = convert(&picture, w, h, r, turn, fmt, &mut frame);
            if y1 > y0 {
                if let Err(e) = screen.write_rows(&frame, y0, y1) {
                    report.ended = Ended::Failed(e.to_string());
                    return report;
                }
                report.frames += 1;
                report.bytes += ((y1 - y0) * fmt.line_length as usize) as u64;
            }
        }
        prev = Some(look);
        if timeline.finished(t) {
            report.ended = why;
            return report;
        }
        let wake = timeline.next_change(t).map_or(next_check, |n| n.min(next_check)).max(t + Duration::from_millis(1));
        clock.sleep(wake - t);
    }
}

/// The whole name of a process of sway's unit: `sway` itself, ROCKNIX's `sway.sh` (its ExecStart) and
/// `sway-config` (its ExecStartPre, the first to run), also under systemd's name for a process about to
/// start one ("(sway-config)"). The whole name, never a prefix: ROCKNIX's `sway-touch.sh` runs from
/// `rocknix.target` minutes before sway on a slow boot (seconds at least), and `swaymsg`, `swaybar` and
/// friends are sway's tools, not sway. A prefix ended the first device boot's splash at 3.33 s, a blink
/// before the frame buffer appeared at 3.50 s.
fn is_sway_comm(comm: &str) -> bool {
    let name = comm.trim().strip_prefix('(').and_then(|n| n.strip_suffix(')')).unwrap_or_else(|| comm.trim());
    matches!(name, "sway" | "sway.sh" | "sway-config" | "kwin_wayland" | "kwin-session")
}

/// Whether a process of sway's unit runs. Reads `<proc>/*/comm`.
pub fn sway_starting(proc: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(proc) else { return false };
    entries.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| is_sway_comm(&c))
    })
}

/// How waiting for the frame buffer ended without one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WaitEnded {
    /// Told to stop (SIGTERM, SIGINT) while waiting.
    Stopped,
    /// sway started while waiting: it takes the screen itself in a moment.
    Sway,
    /// The deadline passed; carries the last try's error, for the log line.
    TimedOut(String),
}

/// Waits for the frame buffer: tries `try_open` at once, then every `poll`, until it opens, sway starts,
/// the program is told to stop or `deadline` (on `clock`, whose zero is the program's start) passes.
/// sway is looked for every [`CHECK`], as in [`run`] — looking means reading `/proc` — while a stop is
/// seen every poll, so SIGTERM is never slept through. Nothing here blocks the boot: the caller is
/// `Type=simple`, so systemd went on the moment this program started.
pub fn wait_for_fb<T>(deadline: Duration, poll: Duration, clock: &mut dyn Clock, watch: &mut dyn Watch, try_open: &mut dyn FnMut() -> Result<T, String>) -> Result<T, WaitEnded> {
    let mut next_check = Duration::ZERO;
    loop {
        let tried = try_open();
        let t = clock.now();
        match tried {
            Ok(found) => return Ok(found),
            Err(e) if t >= deadline => return Err(WaitEnded::TimedOut(e)),
            Err(_) => {}
        }
        if watch.told_to_stop() {
            return Err(WaitEnded::Stopped);
        }
        if t >= next_check {
            if watch.sway_starting() {
                return Err(WaitEnded::Sway);
            }
            next_check = t + CHECK;
        }
        clock.sleep(poll);
    }
}

/// Settings → Look → Motion as saved (Full when unset or unreadable): Off shows a still picture without fades.
pub fn motion(data_dir: &std::path::Path) -> Motion {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "crate::settings::lenient")]
        motion: Motion,
    }
    std::fs::read(data_dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().motion
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn file_source_rule_splash_settings() {
        let d = crate::testutil::TestDir::new("splash-file-rule");
        let file = d.join("settings.json");
        let seed = serde_json::to_vec(&serde_json::json!({"motion": "off"})).unwrap();
        for (label, bytes) in crate::file_faults::faults(&seed) {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let got = motion(&d);
            if label == "valid" { assert_eq!(got, Motion::Off); }
            let look = Timeline::new(got, true).look(Duration::from_millis(500));
            assert!(!look.note.text().trim().is_empty());
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn red(c: u32) -> u32 {
        (c >> 16) & 0xff
    }

    #[test]
    fn androids_start_picture_is_the_boot_screens_and_fits_the_splash_circle() {
        let (side, px) = android_icon();
        let lit: Vec<(i32, i32)> = (0..side as i32).flat_map(|y| (0..side as i32).map(move |x| (x, y))).filter(|&(x, y)| px[(y * side as i32 + x) as usize] != VOID).collect();
        assert!(!lit.is_empty(), "the picture is there");
        // Android shows the icon's middle circle, two thirds of the square wide: everything lit stays inside it.
        let (c, r) = (side as f32 / 2.0, side as f32 / 3.0);
        for &(x, y) in &lit {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            assert!(d <= r, "({x},{y}) is {d:.0} px from the middle, the circle is {r:.0}");
        }
        // The bar in its first colour (NES) and the wordmark in Chalk, as the boot screen's first moment.
        assert!(px.contains(&STRIPES[0]) && px.contains(&CHALK));
        // The APK carries this very picture (regenerate: `cargo run --bin pocket-splash -- --android-icon android/res/drawable-nodpi/splash_mark.png`).
        let shipped = include_bytes!("../android/res/drawable-nodpi/splash_mark.png");
        let decoder = png::Decoder::new(std::io::Cursor::new(&shipped[..]));
        let mut reader = decoder.read_info().expect("a PNG");
        let mut data = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut data).expect("its pixels");
        assert_eq!((info.width, info.height), (side, side), "splash_mark.png is out of date: regenerate it");
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let differ = px.iter().zip(data.chunks(3)).filter(|(p, d)| [(**p >> 16) as u8, (**p >> 8) as u8, **p as u8] != d[..3]).count();
        assert!(differ * 100 <= px.len(), "splash_mark.png is out of date ({differ} pixels differ): regenerate it");
    }

    #[test]
    fn the_picture_fades_in_holds_and_fades_out() {
        let mut t = Timeline::new(Motion::Full, false);
        assert_eq!(t.look(ms(0)).shown, 0, "starts black");
        let mid = t.look(ms(200)).shown;
        assert!(mid > 100 && mid < 160, "half way up at half time ({mid})");
        assert_eq!(t.look(ms(400)).shown, 255);
        assert_eq!(t.look(ms(30_000)).shown, 255);
        assert_eq!(t.look(ms(0)).note, Note::None);
        t.stop(ms(5000));
        t.stop(ms(6000));
        assert_eq!(t.stop_at, Some(ms(5000)), "only the first stop counts");
        assert_eq!(t.look(ms(4999)).shown, 255);
        assert!(t.look(ms(5125)).shown < 200);
        assert_eq!(t.look(ms(5250)).shown, 0);
        assert!(!t.finished(ms(5100)) && t.finished(ms(5250)));
        assert_eq!(t.next_change(ms(5250)), None);
    }

    #[test]
    fn the_stripe_holds_each_console_colour_then_crossfades() {
        let t = Timeline::new(Motion::Full, false);
        assert_eq!(t.look(ms(0)).stripe, STRIPES[0]);
        assert_eq!(t.look(ms(1199)).stripe, STRIPES[0]);
        let between = t.look(ms(1400)).stripe;
        assert!(between != STRIPES[0] && between != STRIPES[1], "half way between NES and GB");
        assert_eq!(t.look(ms(1600)).stripe, STRIPES[1]);
        assert_eq!(t.look(ms(1600 * 6)).stripe, STRIPES[0], "round again after the sixth");
        // Still after about three minutes, on a colour of its own.
        let still = t.look(STILL_AFTER).stripe;
        assert!(STRIPES.contains(&still));
        assert_eq!(t.look(STILL_AFTER + ms(777)).stripe, still);
        assert_eq!(t.look(ms(3_600_000)).stripe, still);
    }

    #[test]
    fn the_notes_say_what_is_going_on() {
        let t = Timeline::new(Motion::Full, true);
        assert_eq!(t.look(ms(0)).note, Note::FirstStart);
        assert_eq!(t.look(ms(400)).note_a, 255);
        let late = t.look(LATE + ms(400));
        assert_eq!((late.note, late.note_a), (Note::Late, 255), "after a minute: still starting, never just black");
        let t = Timeline::new(Motion::Full, false);
        assert_eq!(t.look(ms(59_000)).note, Note::None);
        assert_eq!(t.look(LATE).note, Note::Late);
        assert_eq!(t.look(LATE).note_a, 0, "it fades in too");
        assert_eq!(Note::Late.text(), "Still starting…");
    }

    #[test]
    fn motion_off_is_a_still_picture_without_fades() {
        let mut t = Timeline::new(Motion::Off, true);
        let first = t.look(ms(0));
        assert_eq!((first.shown, first.note_a, first.stripe), (255, 255, STRIPES[0]));
        assert_eq!(t.look(ms(1400)), first, "the stripe does not move");
        assert_eq!(t.next_change(ms(0)), Some(LATE), "nothing to draw until the late note");
        t.stop(ms(2000));
        assert_eq!(t.look(ms(2000)).shown, 0, "gone at once");
        assert!(t.finished(ms(2000)));
        // Reduced keeps the fades: nothing on the splash moves, it only fades.
        let r = Timeline::new(Motion::Reduced, false);
        assert_eq!(r.look(ms(0)).shown, 0);
        assert_ne!(r.look(ms(1400)).stripe, STRIPES[0]);
    }

    /// Frame pacing: at most 30 frames a second, none while a colour holds, about 7 a second on average.
    #[test]
    fn frames_come_only_when_something_changes_and_at_most_30_a_second() {
        let t = Timeline::new(Motion::Full, false);
        let (mut now, mut frames, mut gaps) = (Duration::ZERO, 0u32, Vec::new());
        while now < ms(20_000) {
            let next = t.next_change(now).expect("something changes");
            assert!(next > now);
            gaps.push(next - now);
            now = next;
            frames += 1;
        }
        assert!(gaps.iter().all(|g| *g >= FRAME), "never sooner than a frame: {gaps:?}");
        assert!(frames <= 20 * 30, "{frames} frames in 20 s");
        let per_s = frames as f32 / 20.0;
        assert!(per_s < 10.0, "{per_s} frames a second on average: the holds draw nothing");
        // During a hold the next change is the hold's end, 1.2 s later.
        assert_eq!(t.next_change(ms(1600)), Some(ms(1600) + HOLD));
        // After three minutes nothing moves: no frames until the stop.
        assert_eq!(t.next_change(STILL_AFTER + ms(10)), None);
    }

    fn scene() -> Scene {
        Scene::new(1240, 1080)
    }

    fn picture(scene: &mut Scene, look: &Look) -> Vec<u32> {
        let mut buf = vec![0u32; (scene.w * scene.h) as usize];
        let (w, h) = (scene.w as u32, scene.h as u32);
        scene.paint(&mut Canvas::new(&mut buf, w, h), look);
        buf
    }

    #[test]
    fn the_picture_is_the_cartridge_over_the_wordmark_on_black() {
        let mut s = scene();
        let look = Timeline::new(Motion::Full, false).look(ms(1000));
        let buf = picture(&mut s, &look);
        let at = |x: i32, y: i32| buf[(y * s.w + x) as usize];
        let r = s.picture_rect();
        assert_eq!(mark_scale(1080), 4);
        assert!((r.y + r.h / 2 - 540).abs() <= 1 && (r.x + r.w / 2 - 620).abs() <= 1, "in the middle of the Mini V2's screen: {r:?}");
        assert_eq!(at(10, 10), VOID, "true black around it");
        // The cartridge: its paper label (light, warm) in the top part of the picture, four screen pixels a pixel.
        let label = (r.y..r.y + 52 * 4).flat_map(|y| (r.x..r.x + r.w).map(move |x| (x, y))).filter(|&(x, y)| {
            let p = at(x, y);
            red(p) > 0xf0 && (p & 0xff) < 0xd8
        }).count();
        assert!(label > 4000, "the label's paper is there ({label} px)");
        // The bar under the wordmark in the first colour, the wordmark between the cartridge and the bar.
        let b = s.bar_rect();
        assert_eq!(at(b.x + 2, b.y + 2), STRIPES[0]);
        assert!(b.y > r.y + 52 * 4 && b.y + b.h <= r.y + r.h);
        let chalk = (r.y + 52 * 4..b.y).flat_map(|y| (0..s.w).map(move |x| (x, y))).filter(|&(x, y)| red(at(x, y)) > 0xb0).count();
        assert!(chalk > 500, "the wordmark is there ({chalk} px)");
        // Nothing lit outside the picture.
        assert!((0..s.h).all(|y| (0..s.w).all(|x| at(x, y) == VOID || (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h))));
        // Black at the start and at the end of a fade.
        assert!(picture(&mut s, &Timeline::new(Motion::Full, false).look(ms(0))).iter().all(|p| *p == VOID));
    }

    #[test]
    fn the_notes_are_painted_in_dust_centred_near_the_bottom() {
        let mut s = scene();
        let buf = picture(&mut s, &Timeline::new(Motion::Full, true).look(ms(1000)));
        let r = s.note_rect();
        let pic = s.picture_rect();
        let lit: Vec<(i32, i32)> = (0..s.h).flat_map(|y| (0..s.w).map(move |x| (x, y))).filter(|&(x, y)| {
            let p = buf[(y * s.w + x) as usize];
            p != VOID && !(pic.y..pic.y + pic.h).contains(&y)
        }).collect();
        assert!(!lit.is_empty(), "the first start says so");
        assert!(lit.iter().all(|&(x, y)| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h), "inside the note's line");
        assert!(lit.iter().all(|&(x, y)| red(buf[(y * s.w + x) as usize]) <= red(DUST)), "Dust, never brighter");
        // Centred under the centred picture, its baseline a tenth of the height above the bottom.
        let (x0, x1) = (lit.iter().map(|p| p.0).min().unwrap(), lit.iter().map(|p| p.0).max().unwrap());
        assert!(((x0 + x1) / 2 - s.w / 2).abs() <= 3, "centred: {x0}..{x1} on {}", s.w);
        assert_eq!(s.m.note_from_bottom, (s.h as f32 * 0.1).round() as i32);
    }

    /// The note never runs off a narrow screen (a portrait frame buffer shown unturned, as with HDMI at boot), and the
    /// loader's rules hold for every art file (a file it refuses is a boot without the picture).
    #[test]
    fn the_note_fits_narrow_screens_and_every_art_file_is_one_the_program_takes() {
        for (w, h) in [(544, 960), (480, 640), (720, 1280), (1080, 1240)] {
            let mut s = Scene::new(w, h);
            let buf = picture(&mut s, &Timeline::new(Motion::Full, true).look(ms(1000)));
            let band = s.note_rect();
            let lit: Vec<i32> = (band.y.max(0)..(band.y + band.h).min(h as i32)).flat_map(|y| (0..w as i32).map(move |x| (x, y))).filter(|&(x, y)| buf[(y * w as i32 + x) as usize] != VOID).map(|(x, _)| x).collect();
            assert!(!lit.is_empty(), "{w}x{h}: the note is there");
            let (x0, x1) = (*lit.iter().min().unwrap(), *lit.iter().max().unwrap());
            assert!(x0 >= 8 && x1 < w as i32 - 8, "{w}x{h}: the note {x0}..{x1} runs off the screen");
        }
        let dir = early_dir().join("art");
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".rle") {
                assert!(art_from_file(&std::fs::read(e.path()).unwrap()).is_some(), "art/{name}: the program would refuse it");
            }
        }
        // A file with an empty run (the loader refuses it) is caught, even though its pixels decode the same.
        let mut bad = early_art(640, 480, None).to_file();
        bad.extend_from_slice(&[0, 0, 0, 0]);
        let n = (bad.len() - 24) as u32;
        bad[20..24].copy_from_slice(&n.to_le_bytes());
        assert!(art_from_file(&bad).is_none());
    }

    /// The picture takes about the share of the screen's height it takes on the RG35XX Plus (640x480, the reference) on
    /// every handheld: before 02.12.2026 only the cartridge grew with the height, and the Brick's picture was 38 % of its
    /// height against the Plus's 49 %. The tolerance per height: the cartridge keeps whole pixels (3x from
    /// 720, 4x from 960) and the type grows at most 2x, so the tallest screens stay a little under the Plus.
    #[test]
    fn the_picture_takes_the_pluss_share_of_every_screen() {
        let share = |w: u32, h: u32, label: &str| {
            let s = Scene::with_subtitle(w, h, Some(label));
            s.picture_rect().h as f32 / h as f32 * 100.0
        };
        let plus = share(640, 480, "for Anbernic RG35XX Plus");
        assert!((45.0..53.0).contains(&plus), "the Plus's own share {plus:.1}");
        // (screen, line, allowed points under the Plus, allowed points over it)
        for (w, h, label, under, over) in [
            (720, 480, "for Anbernic RG34XX-SP", 1.0, 1.0),
            (960, 544, "for Anbernic RG503", 4.0, 2.0),
            (720, 720, "for Anbernic RG CubeXX", 2.5, 2.5),
            (1280, 720, "for TrimUI Smart Pro", 2.5, 2.5),
            (960, 720, "for MiniLoong Pocket 1", 2.5, 2.5),
            (1024, 768, "for TrimUI Brick", 2.5, 2.5),
            (1024, 768, "for Anbernic RG DS Plus", 2.5, 2.5),
            (1280, 960, "for Retroid Pocket Nova", 2.5, 2.5),
            (1240, 1080, "for Retroid Pocket Mini V2", 7.0, 2.5),
            (1920, 1080, "for Retroid Pocket 5", 7.0, 2.5),
        ] {
            let got = share(w, h, label);
            assert!(got >= plus - under && got <= plus + over, "{w}x{h}: {got:.1} % of the height, the Plus {plus:.1} %");
        }
        // The wordmark stays wider than the cartridge as on the Plus (it was only 1.1x on the Brick).
        for (w, h) in [(640, 480), (1024, 768), (1280, 720), (1920, 1080)] {
            let s = Scene::new(w, h);
            let ratio = s.wordmark_w as f32 / s.mark_size().0 as f32;
            assert!(ratio > 1.45, "{w}x{h}: wordmark {ratio:.2}x the cartridge");
        }
    }

    #[test]
    fn every_screen_size_gets_the_picture_in_its_middle() {
        // The Mini V2, the first Mini, the Pocket 5 and Flip 2, a portrait frame buffer shown unturned, and the H700
        // handhelds' 640x480.
        for (w, h) in [(1240, 1080), (1280, 960), (1920, 1080), (1080, 1240), (640, 480)] {
            let mut s = Scene::new(w, h);
            let r = s.picture_rect();
            let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
            assert!((cx - w as i32 / 2).abs() <= 1 && (cy - h as i32 / 2).abs() <= 1, "{w}x{h}: {r:?}");
            let look = Timeline::new(Motion::Full, true).look(LATE + ms(1000));
            let buf = picture(&mut s, &look);
            let b = s.bar_rect();
            assert_eq!(buf[(b.y * w as i32 + b.x + 2) as usize], STRIPES[look_index(&look)], "{w}x{h}");
            let nr = s.note_rect();
            assert!(nr.y + nr.h <= h as i32 && nr.y > r.y + r.h, "{w}x{h}: the note under the picture, on screen");
        }
        assert_eq!((mark_scale(480), mark_scale(720), mark_scale(960)), (2, 3, 4));
    }

    fn look_index(look: &Look) -> usize {
        STRIPES.iter().position(|c| *c == look.stripe).unwrap_or(0)
    }

    #[test]
    fn an_update_repaints_only_what_changed() {
        let mut s = scene();
        let t = Timeline::new(Motion::Full, false);
        let mut buf = vec![0u32; (s.w * s.h) as usize];
        let (w, h) = (s.w as u32, s.h as u32);
        let mut c = Canvas::new(&mut buf, w, h);
        assert_eq!(s.update(&mut c, None, &t.look(ms(500))), Some(Rect { x: 0, y: 0, w: 1240, h: 1080 }));
        let a = t.look(ms(1300));
        assert_eq!(s.update(&mut c, Some(&t.look(ms(500))), &a), Some(s.bar_rect()), "a colour step: the bar only");
        assert_eq!(s.update(&mut c, Some(&a), &a), None);
        // The bar-only update gives exactly the picture a full paint gives.
        let full = picture(&mut s, &a);
        assert!(buf == full);
        let mut t2 = t.clone();
        t2.stop(ms(2000));
        let mut c = Canvas::new(&mut buf, w, h);
        let r = s.update(&mut c, Some(&a), &t2.look(ms(2100))).unwrap();
        assert_eq!(r, s.picture_rect().union(s.note_rect()), "a fade: the picture and the note's line");
    }

    /// Turns the frame buffer back into the picture, by the definition of each turn (where the picture's top left
    /// corner lands), not by `convert`'s own formulas.
    fn unturn(frame: &[u8], fmt: &Format, turn: Turn) -> (u32, u32, Vec<u32>) {
        let (w, h) = turn.picture_size(fmt.xres, fmt.yres);
        let mut out = vec![0u32; (w * h) as usize];
        for ly in 0..h {
            for lx in 0..w {
                let (px, py) = match turn {
                    Turn::None => (lx, ly),
                    // Top left at the panel's top right; the picture's rows run down the panel's columns.
                    Turn::Cw => (fmt.xres - 1 - ly, lx),
                    Turn::Ud => (fmt.xres - 1 - lx, fmt.yres - 1 - ly),
                    // Top left at the panel's bottom left.
                    Turn::Ccw => (ly, fmt.yres - 1 - lx),
                };
                let at = (py * fmt.line_length + px * fmt.bytes) as usize;
                let mut v = [0u8; 4];
                v[..fmt.bytes as usize].copy_from_slice(&frame[at..at + fmt.bytes as usize]);
                let v = u32::from_le_bytes(v);
                let ch = |(off, len): (u32, u32)| ((v >> off) & ((1 << len) - 1)) << (8 - len);
                out[(ly * w + lx) as usize] = ch(fmt.red) << 16 | ch(fmt.green) << 8 | ch(fmt.blue);
            }
        }
        (w, h, out)
    }

    #[test]
    fn convert_turns_the_picture_for_every_fbcon_rotation_and_row_padding() {
        let test_picture = |w: u32, h: u32| -> Vec<u32> { (0..w * h).map(|i| (i % w) << 16 | (i / w) << 4 | 0x0f).collect() };
        // The Mini V2's 1080x1240 panel turned clockwise, a padded row, the Pocket 5's turned the other way, upside
        // down, and not turned at all.
        for (xres, yres, turn, pad) in [(108, 124, Turn::Cw, 0), (108, 124, Turn::Cw, 64), (108, 192, Turn::Ccw, 12), (124, 108, Turn::Ud, 0), (124, 108, Turn::None, 8)] {
            let fmt = Format { line_length: xres * 4 + pad, ..Format::xrgb(xres, yres) };
            let (w, h) = turn.picture_size(xres, yres);
            assert!(w > h, "{turn:?}: landscape picture");
            let src = test_picture(w, h);
            let mut frame = vec![0xAAu8; fmt.frame_len()];
            let rows = convert(&src, w, h, Rect { x: 0, y: 0, w: w as i32, h: h as i32 }, turn, &fmt, &mut frame);
            assert_eq!(rows, (0, yres as usize));
            let (_, _, back) = unturn(&frame, &fmt, turn);
            let mask = |v: &u32| v & 0xff_ffff;
            assert!(back.iter().map(mask).eq(src.iter().map(mask)), "{turn:?} pad {pad}: the picture comes back");
            // The padding at the end of each row is left alone.
            if pad > 0 {
                assert!((0..yres as usize).all(|y| frame[y * fmt.line_length as usize + xres as usize * 4] == 0xAA));
            }
        }
    }

    #[test]
    fn convert_writes_only_the_rows_of_the_part_that_changed() {
        let fmt = Format::xrgb(1080, 1240);
        let src = vec![0x123456u32; 1240 * 1080];
        let mut frame = vec![0u8; fmt.frame_len()];
        // A part at x 72..84, y 504..576 of the picture is rows 72..84 of the Mini V2's frame buffer.
        let rows = convert(&src, 1240, 1080, Rect { x: 72, y: 504, w: 12, h: 72 }, Turn::Cw, &fmt, &mut frame);
        assert_eq!(rows, (72, 84));
        let touched = frame.chunks(4).filter(|p| p != &[0, 0, 0, 0]).count();
        assert_eq!(touched, 12 * 72, "only the part's pixels");
        // A picture's bottom left is the panel's top left.
        let mut frame = vec![0u8; fmt.frame_len()];
        convert(&src, 1240, 1080, Rect { x: 0, y: 1079, w: 1, h: 1 }, Turn::Cw, &fmt, &mut frame);
        assert_eq!(&frame[0..4], &[0x56, 0x34, 0x12, 0]);
    }

    #[test]
    fn the_rg_rotates_swivel_turns_the_picture_as_sway_does() {
        // Closed (turned): lid-rotate's default transform 90 = fbcon 1 = Cw (U-Boot's picture turns the same way).
        assert_eq!(Turn::None.with_swivel(true, Some(true), ""), Turn::Cw);
        assert_eq!(Turn::None.with_swivel(true, Some(false), ""), Turn::None, "open: as the panel");
        assert_eq!(Turn::None.with_swivel(true, None, ""), Turn::None, "level unknown: as before");
        // The player's transforms in system.cfg, as touch::SwivelTurns reads them.
        let cfg = "system.lid.transform_closed=270\nsystem.lid.transform_open=180\n";
        assert_eq!(Turn::None.with_swivel(true, Some(true), cfg), Turn::Ccw);
        assert_eq!(Turn::None.with_swivel(true, Some(false), cfg), Turn::Ud);
        assert_eq!(Turn::None.with_swivel(true, Some(true), "system.lid.transform_closed=flipped-90\n"), Turn::Cw, "mirrored: the default");
        // Other handhelds (the Flip 2's lid is a lid) and a set fbcon/rotate keep their turn.
        assert_eq!(Turn::None.with_swivel(false, Some(true), ""), Turn::None);
        assert_eq!(Turn::Ccw.with_swivel(false, Some(true), ""), Turn::Ccw);
        assert_eq!(Turn::Ud.with_swivel(true, Some(true), ""), Turn::Ud);
    }

    #[test]
    fn sixteen_bit_frame_buffers_get_rgb565() {
        let fmt = Format { bytes: 2, line_length: 20, red: (11, 5), green: (5, 6), blue: (0, 5), ..Format::xrgb(10, 4) };
        assert!(fmt.usable().is_ok());
        let src = vec![0xFF8000u32; 40];
        let mut frame = vec![0u8; fmt.frame_len()];
        convert(&src, 10, 4, Rect { x: 0, y: 0, w: 10, h: 4 }, Turn::None, &fmt, &mut frame);
        assert_eq!(u16::from_le_bytes([frame[0], frame[1]]), 0xFC00, "red 31, green 32 of 63, blue 0");
        assert!(Format { bytes: 1, ..fmt }.usable().is_err(), "8-bit: not ours to draw");
        assert!(Format { line_length: 10, ..fmt }.usable().is_err(), "a row shorter than its pixels");
        assert!(Format { red: (30, 8), ..Format::xrgb(10, 4) }.usable().is_err());
    }

    #[test]
    fn the_fbcon_rotation_names_the_turn() {
        assert_eq!(Turn::from_fbcon("1\n"), Turn::Cw);
        assert_eq!(Turn::from_fbcon("3"), Turn::Ccw);
        assert_eq!(Turn::from_fbcon("2"), Turn::Ud);
        assert_eq!(Turn::from_fbcon(""), Turn::None, "unreadable: not turned");
        assert_eq!(Turn::Cw.picture_size(1080, 1240), (1240, 1080));
        assert_eq!(Turn::Ccw.picture_size(1080, 1920), (1920, 1080));
    }

    /// A screen that keeps every write; taken from a given time on.
    struct FakeScreen {
        frame: Vec<u8>,
        writes: u32,
        taken_at: Option<Duration>,
        now: std::rc::Rc<std::cell::Cell<Duration>>,
        fail: bool,
    }

    impl Screen for FakeScreen {
        fn write_rows(&mut self, frame: &[u8], y0: usize, y1: usize) -> std::io::Result<()> {
            if self.fail {
                return Err(std::io::Error::other("no space left on device"));
            }
            let line = frame.len() / 124;
            self.frame[y0 * line..y1 * line].copy_from_slice(&frame[y0 * line..y1 * line]);
            self.writes += 1;
            Ok(())
        }
        fn taken(&mut self) -> bool {
            self.taken_at.is_some_and(|t| self.now.get() >= t)
        }
    }

    struct FakeClock {
        now: std::rc::Rc<std::cell::Cell<Duration>>,
        sleeps: Vec<Duration>,
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            self.now.get()
        }
        fn sleep(&mut self, d: Duration) {
            self.sleeps.push(d);
            self.now.set(self.now.get() + d);
        }
    }

    struct FakeWatch {
        now: std::rc::Rc<std::cell::Cell<Duration>>,
        stop_at: Option<Duration>,
        sway_at: Option<Duration>,
        looked: AtomicU32,
    }

    impl Watch for FakeWatch {
        fn told_to_stop(&mut self) -> bool {
            self.stop_at.is_some_and(|t| self.now.get() >= t)
        }
        fn sway_starting(&mut self) -> bool {
            self.looked.fetch_add(1, Ordering::Relaxed);
            self.sway_at.is_some_and(|t| self.now.get() >= t)
        }
    }

    /// A small screen (a 108x124 frame buffer turned clockwise, 124x108 picture) through `run`.
    fn run_small(stop_at: Option<Duration>, sway_at: Option<Duration>, taken_at: Option<Duration>, fail: bool) -> (Report, FakeScreen, FakeClock, FakeWatch, Scene) {
        let now = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
        let fmt = Format::xrgb(108, 124);
        let mut screen = FakeScreen { frame: vec![0; fmt.frame_len()], writes: 0, taken_at, now: now.clone(), fail };
        let mut clock = FakeClock { now: now.clone(), sleeps: Vec::new() };
        let mut watch = FakeWatch { now, stop_at, sway_at, looked: AtomicU32::new(0) };
        let mut scene = Scene::new(124, 108);
        let report = run(&mut scene, &mut screen, &fmt, Turn::Cw, Timeline::new(Motion::Full, false), &mut clock, &mut watch);
        (report, screen, clock, watch, scene)
    }

    #[test]
    fn told_to_stop_it_fades_to_black_and_ends() {
        let (report, screen, clock, _, _) = run_small(Some(ms(3000)), None, None, false);
        assert_eq!(report.ended, Ended::Stopped);
        let end = clock.now();
        assert!(end >= ms(3000 + 250) && end < ms(3000 + 250 + 2 * 33 + 200), "ended {end:?}: the fade, a frame, the next look");
        assert!(screen.frame.iter().all(|b| *b == 0), "the last frame is black");
        assert!(clock.sleeps.iter().all(|s| *s <= CHECK), "never asleep longer than {CHECK:?}: a stop is seen in time");
        assert!(clock.sleeps.iter().all(|s| !s.is_zero()));
        assert!(report.frames >= 20 && report.frames < 80, "{} frames in 3.25 s", report.frames);
    }

    #[test]
    fn when_sway_starts_it_fades_out_on_its_own() {
        let (report, screen, clock, watch, _) = run_small(None, Some(ms(10_000)), None, false);
        assert_eq!(report.ended, Ended::Sway);
        assert!(clock.now() <= ms(10_000) + CHECK + FADE_OUT + FRAME * 2, "seen within {CHECK:?}, then the fade: {:?}", clock.now());
        assert!(screen.frame.iter().all(|b| *b == 0));
        let looks = watch.looked.load(Ordering::Relaxed);
        assert!((40..=60).contains(&looks), "sway looked for about 5 times a second, not every frame: {looks}");
    }

    #[test]
    fn a_taken_screen_ends_it_at_once_without_another_write() {
        let (report, screen, clock, _, _) = run_small(None, None, Some(ms(2000)), false);
        assert_eq!(report.ended, Ended::Taken);
        assert!(clock.now() < ms(2000) + CHECK + ms(1));
        let writes = screen.writes;
        assert!(screen.frame.iter().any(|b| *b != 0), "the last frame it wrote was the picture, not a fade: the screen is not ours");
        assert_eq!(report.frames, writes);
    }

    #[test]
    fn a_failed_write_ends_it() {
        let (report, _, clock, _, _) = run_small(None, None, None, true);
        assert_eq!(report.ended, Ended::Failed("no space left on device".into()));
        assert_eq!(clock.now(), Duration::ZERO, "at the first frame");
    }

    /// The CPU budget: 20 s of the boot screen at the Mini V2's size (crossfades, holds, the fade in), painted,
    /// turned and copied as on the device, take a small share of one core. Measured on the build computer; the
    /// Mini V2's cores are slower, so the bound is a tenth of the time, against about a hundredth measured.
    #[test]
    fn twenty_seconds_of_the_boot_screen_cost_little_cpu() {
        struct Sink(u64);
        impl Screen for Sink {
            fn write_rows(&mut self, frame: &[u8], y0: usize, y1: usize) -> std::io::Result<()> {
                let line = frame.len() / 1240;
                self.0 += frame[y0 * line..y1 * line].iter().step_by(4096).map(|b| *b as u64).sum::<u64>();
                Ok(())
            }
            fn taken(&mut self) -> bool {
                false
            }
        }
        let now = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
        let mut clock = FakeClock { now: now.clone(), sleeps: Vec::new() };
        let mut watch = FakeWatch { now, stop_at: Some(ms(20_000)), sway_at: None, looked: AtomicU32::new(0) };
        let fmt = Format::xrgb(1080, 1240);
        let mut scene = Scene::new(1240, 1080);
        let started = crate::testutil::clock::CpuInstant::now();
        let report = run(&mut scene, &mut Sink(0), &fmt, Turn::Cw, Timeline::new(Motion::Full, true), &mut clock, &mut watch);
        let spent = started.elapsed();
        let share = spent.as_secs_f64() / clock.now().as_secs_f64();
        let per_frame = spent / report.frames.max(1);
        println!(
            "boot screen, 20 s at 1240x1080: {} frames ({:.1} a second), {:.1} MB written, {spent:?} of work ({per_frame:?} a frame, {:.2} % of a core)",
            report.frames,
            report.frames as f64 / clock.now().as_secs_f64(),
            report.bytes as f64 / 1e6,
            share * 100.0
        );
        assert_eq!(report.ended, Ended::Stopped);
        assert!(report.frames as f64 / clock.now().as_secs_f64() < 12.0, "{} frames", report.frames);
        assert!(share < 0.10, "{:.1} % of a core", share * 100.0);
    }

    #[test]
    fn sway_is_seen_by_any_process_of_its_unit() {
        let root = crate::testutil::TestDir::new("splash-proc");
        let proc = |pid: &str, comm: &str| {
            std::fs::create_dir_all(root.join(pid)).unwrap();
            std::fs::write(root.join(pid).join("comm"), format!("{comm}\n")).unwrap();
        };
        proc("1", "systemd");
        proc("230", "pocket-splash");
        std::fs::create_dir_all(root.join("self")).unwrap();
        std::fs::create_dir_all(root.join("sys")).unwrap();
        assert!(!sway_starting(&root));
        for comm in ["(sway-config)", "sway-config", "sway.sh", "sway", "kwin_wayland", "(kwin_wayland)", "kwin-session", "(kwin-session)"] {
            proc("900", comm);
            assert!(sway_starting(&root), "{comm}");
        }
        // ROCKNIX's sway-touch.sh runs from rocknix.target, long before sway.service: in a name, but not sway.
        for comm in ["sway-touch.sh", "swaymsg", "swaybar", "swayidle", "kwin-helper", "kwin_rules"] {
            proc("900", comm);
            assert!(!sway_starting(&root), "{comm} is not sway starting");
        }
        assert!(!sway_starting(&root.join("missing")), "no /proc: no sway");
    }

    /// A frame buffer that appears when the opening has been tried `on_try` times (never, with None).
    fn fake_fb(root: &crate::testutil::TestDir, on_try: Option<u32>, tries: std::rc::Rc<std::cell::Cell<u32>>) -> impl FnMut() -> Result<std::fs::File, String> {
        let path = root.join("fb0");
        move || {
            tries.set(tries.get() + 1);
            if on_try == Some(tries.get()) {
                std::fs::write(&path, []).unwrap();
            }
            std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))
        }
    }

    fn wait_parts() -> (FakeClock, FakeWatch, std::rc::Rc<std::cell::Cell<Duration>>) {
        let now = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
        (FakeClock { now: now.clone(), sleeps: Vec::new() }, FakeWatch { now: now.clone(), stop_at: None, sway_at: None, looked: AtomicU32::new(0) }, now)
    }

    #[test]
    fn the_wait_finds_a_frame_buffer_that_comes_late() {
        let root = crate::testutil::TestDir::new("splash-wait-late");
        let (mut clock, mut watch, _) = wait_parts();
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut open = fake_fb(&root, Some(5), tries.clone());
        let found = wait_for_fb(Duration::from_secs(20), ms(25), &mut clock, &mut watch, &mut open);
        assert!(found.is_ok(), "{found:?}");
        assert_eq!(tries.get(), 5, "tried until the file was there");
        assert_eq!(clock.now(), ms(100), "four polls of waiting, then the picture starts at once");
        // There from the first look: no waiting at all.
        let (mut clock, mut watch, _) = wait_parts();
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut open = fake_fb(&root, Some(1), tries);
        assert!(wait_for_fb(Duration::from_secs(20), ms(25), &mut clock, &mut watch, &mut open).is_ok());
        assert_eq!(clock.now(), Duration::ZERO);
        assert!(clock.sleeps.is_empty());
    }

    #[test]
    fn the_wait_gives_up_when_the_frame_buffer_never_comes() {
        let root = crate::testutil::TestDir::new("splash-wait-never");
        let (mut clock, mut watch, _) = wait_parts();
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut open = fake_fb(&root, None, tries.clone());
        let ended = wait_for_fb(Duration::from_secs(1), ms(25), &mut clock, &mut watch, &mut open);
        let Err(WaitEnded::TimedOut(e)) = ended else { panic!("{ended:?}") };
        assert!(e.contains("fb0"), "the log line names what stayed missing: {e}");
        assert_eq!(clock.now(), Duration::from_secs(1), "the full deadline, no early give-up");
        assert_eq!(tries.get(), 41, "one try a poll, from the first moment to the deadline");
    }

    #[test]
    fn the_wait_ends_for_sway_and_for_a_stop() {
        let root = crate::testutil::TestDir::new("splash-wait-ends");
        // sway at 300 ms, looked for every CHECK: the wait ends at the 400 ms look, not at the deadline.
        let (mut clock, mut watch, _) = wait_parts();
        watch.sway_at = Some(ms(300));
        let mut open = fake_fb(&root, None, std::rc::Rc::new(std::cell::Cell::new(0)));
        let ended = wait_for_fb(Duration::from_secs(20), ms(25), &mut clock, &mut watch, &mut open);
        assert_eq!(ended.err(), Some(WaitEnded::Sway));
        assert_eq!(clock.now(), ms(400));
        // Told to stop at 310 ms: seen at the next poll, not slept through to the next sway look.
        let (mut clock, mut watch, _) = wait_parts();
        watch.stop_at = Some(ms(310));
        let mut open = fake_fb(&root, None, std::rc::Rc::new(std::cell::Cell::new(0)));
        let ended = wait_for_fb(Duration::from_secs(20), ms(25), &mut clock, &mut watch, &mut open);
        assert_eq!(ended.err(), Some(WaitEnded::Stopped));
        assert_eq!(clock.now(), ms(325));
    }

    /// The unit's keys are ones systemd knows (255 on the device and on the build computer). One wrong
    /// name — `ConditionPathIsExecutable`, the first device boot's journal — and systemd ignores the
    /// line, so the unit ran without its condition. `systemd-analyze verify` says the same where it can
    /// run; this test runs everywhere.
    #[test]
    fn the_units_keys_are_ones_systemd_knows() {
        let unit = std::fs::read_to_string(crate::testutil::manifest_dir().join("deploy/pocket-splash.service")).unwrap();
        let known: &[(&str, &[&str])] = &[
            ("Unit", &["Description", "DefaultDependencies", "Conflicts", "Before", "After", "Wants", "Requires", "ConditionPathExists", "ConditionFileIsExecutable", "ConditionFileNotEmpty", "ConditionKernelCommandLine"]),
            ("Service", &["Type", "ExecStart", "ExecStartPre", "TimeoutStopSec", "TimeoutStartSec", "Restart", "RestartSec", "StandardOutput", "StandardError", "RemainAfterExit"]),
            ("Install", &["WantedBy", "RequiredBy", "Alias", "Also"]),
        ];
        let mut section = "";
        let mut conditions = 0;
        for line in unit.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
                section = name;
                assert!(known.iter().any(|(s, _)| *s == section), "unknown section [{section}]");
                continue;
            }
            let (key, value) = line.split_once('=').unwrap_or_else(|| panic!("no key in {line:?}"));
            let keys = known.iter().find(|(s, _)| *s == section).map_or(&[][..], |(_, k)| *k);
            assert!(keys.contains(&key), "[{section}] {key}: not a key systemd knows");
            if key == "ConditionFileIsExecutable" {
                conditions += 1;
                assert_eq!(value, "/storage/pocket-ui/current/pocket-splash");
            }
            if key == "ExecStart" {
                assert_eq!(value, "/storage/pocket-ui/current/pocket-splash");
            }
        }
        assert_eq!(conditions, 1, "the condition that keeps a card without the program quiet");
        assert!(!unit.contains("ConditionPath"), "the wrong name the first device boot's journal named");
    }

    #[test]
    fn the_motion_setting_is_read_leniently() {
        let d = crate::testutil::TestDir::new("splash-motion");
        assert_eq!(motion(&d), Motion::Full, "no settings.json");
        std::fs::write(d.join("settings.json"), br#"{"motion": "off", "theme": "shelf"}"#).unwrap();
        assert_eq!(motion(&d), Motion::Off);
        std::fs::write(d.join("settings.json"), br#"{"motion": "sideways"}"#).unwrap();
        assert_eq!(motion(&d), Motion::Full, "an unknown value");
        std::fs::write(d.join("settings.json"), b"{not json").unwrap();
        assert_eq!(motion(&d), Motion::Full);
    }

    // ---- the device line and the early picture (docs/BOOT-SPLASH.md "The early picture") ----

    fn lit_box(px: &[u32], w: i32, h: i32) -> Rect {
        lit_rect(px, w as u32, Rect { x: 0, y: 0, w, h })
    }

    /// Every handheld pocket-ui knows, at its own screen size: the line under the bar names it, sits under the bar in Dust,
    /// in the middle, inside the screen with a margin, clear of the first start's note, and the whole picture stays in the
    /// middle. A long name on the smallest screen (640x480) still fits.
    #[test]
    fn the_device_line_names_the_handheld_under_the_bar_on_every_screen() {
        use crate::device::{from_override, Model, H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};
        let mut models: Vec<Model> = ["miniv2", "mini", "rp5", "flip2", "rp6", "nova", "odin2", "odin2mini", "odin2portal", "rp-classic", "rgdsplus", "rgrotate", "rg556"]
            .iter()
            .map(|k| from_override(k).model.unwrap_or_else(|| panic!("{k}")))
            .collect();
        models.extend(H700_BOARDS.iter().map(Model::H700).chain(RK3566_BOARDS.iter().map(Model::Rk3566)).chain(RK3326_BOARDS.iter().map(Model::Rk3326)));
        for m in models {
            let (w, h) = m.screen();
            let label = device_label(m);
            assert!(label.starts_with("for ") && label.len() > 6, "{label}");
            assert!(!label.contains('\u{2014}') && !label.contains('\u{2013}'), "no dashes: {label}");
            let mut s = Scene::with_subtitle(w, h, Some(&label));
            let px = first_frame(w, h, Some(&label), true);
            let (sr, bar, note, pic) = (s.subtitle_rect().unwrap(), s.bar_rect(), s.note_rect(), s.picture_rect());
            assert!(sr.y >= bar.y + bar.h + 8, "{label} at {w}x{h}: the line is under the bar ({sr:?}, bar {bar:?})");
            assert!(sr.x >= 24 && sr.x + sr.w <= w as i32 - 24, "{label} at {w}x{h}: inside the screen ({sr:?})");
            assert!((sr.x + sr.w / 2 - w as i32 / 2).abs() <= 1, "{label}: in the middle");
            assert!(sr.y + sr.h < note.y, "{label} at {w}x{h}: clear of the note ({sr:?}, note {note:?})");
            assert!((pic.y + pic.h / 2 - h as i32 / 2).abs() <= 1, "{label} at {w}x{h}: the picture in the middle ({pic:?})");
            // Painted: Dust in the line's box, as much as the text needs.
            let dust = (sr.y..sr.y + sr.h).flat_map(|y| (sr.x..sr.x + sr.w).map(move |x| (x, y))).filter(|&(x, y)| px[(y * w as i32 + x) as usize] == DUST).count();
            assert!(dust > 50, "{label} at {w}x{h}: the line is painted ({dust} px of Dust)");
            // Everything lit is the picture, the line and the note.
            let lit = lit_box(&first_frame(w, h, Some(&label), false), w as i32, h as i32);
            let all = pic.union(sr);
            assert!(lit.x >= all.x && lit.y >= all.y && lit.x + lit.w <= all.x + all.w && lit.y + lit.h <= all.y + all.h, "{label}: lit {lit:?} outside {all:?}");
            s.paint(&mut Canvas::new(&mut vec![VOID; (w * h) as usize], w, h), &Timeline::new(Motion::Full, false).look(ms(1000)));
        }
        // No device (an unknown handheld, a computer): the picture as before, no line.
        assert_eq!(first_frame(1240, 1080, None, false), first_frame(1240, 1080, Some("  "), false));
        assert!(Scene::new(640, 480).subtitle_rect().is_none());
        assert_eq!(device_label(crate::device::Model::Rk3326(&RK3326_BOARDS[0])), "for R36S");
        assert_eq!(device_label_for_key("eeclone").as_deref(), Some("for EE clone"));
        assert_eq!(device_label_for_key("g350").as_deref(), Some("for BatleXP G350"));
        assert_eq!(device_label_for_key("miniv2").as_deref(), Some("for Retroid Pocket Mini V2"));
        assert_eq!(device_label_for_key("no-such-handheld"), None);
    }

    /// After the early picture the program starts at full strength (and with the first start's note) and holds the first
    /// colour as usual: its first frame is the early picture's, so the screen does not blink.
    #[test]
    fn after_the_early_picture_there_is_no_fade_in() {
        for first in [false, true] {
            let t = Timeline::new(Motion::Full, first).after_early();
            let l = t.look(ms(0));
            assert_eq!((l.shown, l.stripe), (255, STRIPES[0]));
            assert_eq!(l.note_a, if first { 255 } else { 0 });
            assert_eq!(t.look(ms(1199)).stripe, STRIPES[0], "the first colour holds");
            assert_ne!(t.look(ms(1400)).stripe, STRIPES[0], "then the bar moves as always");
            assert_eq!(t.next_change(ms(0)), Some(HOLD), "nothing to paint until the hold ends");
            // The late note still fades in, and the stop still fades out.
            assert!(t.look(LATE + ms(100)).note_a < 255);
            let mut t = t;
            t.stop(ms(5000));
            assert_eq!(t.look(ms(5250)).shown, 0);
        }
        // Without it: from black, as before.
        assert_eq!(Timeline::new(Motion::Full, false).look(ms(0)).shown, 0);
    }

    /// The early art is the first frame: decoded and put back at its place it gives the frame pixel for pixel (the note
    /// art too, over the frame without it).
    #[test]
    fn the_early_art_is_the_first_frame_exactly() {
        for (w, h, label) in [(640, 480, Some("for Anbernic RG35XX Plus")), (720, 720, Some("for Anbernic RG CubeXX")), (1920, 1080, Some("for AYN Odin 2 Mini")), (960, 544, None)] {
            let frame = first_frame(w, h, label, false);
            let art = early_art(w, h, label);
            assert_eq!((art.ref_w, art.ref_h), (w, h));
            let mut back = vec![VOID; (w * h) as usize];
            let px = art.decode();
            assert_eq!(px.len(), (art.rect.w * art.rect.h) as usize);
            for y in 0..art.rect.h {
                for x in 0..art.rect.w {
                    back[((art.rect.y + y) as u32 * w + (art.rect.x + x) as u32) as usize] = px[(y * art.rect.w + x) as usize];
                }
            }
            assert!(back == frame, "{w}x{h}: art and frame differ");
            let file = art.to_file();
            assert_eq!(&file[..8], EARLY_ART_MAGIC);
            assert_eq!(file.len(), 24 + art.rle.len());
            assert!(art.rle.chunks(4).all(|r| r[0] > 0), "no empty runs");
            // The note over it gives the first start's frame.
            let note = early_note(w, h);
            let npx = note.decode();
            for y in 0..note.rect.h {
                for x in 0..note.rect.w {
                    back[((note.rect.y + y) as u32 * w + (note.rect.x + x) as u32) as usize] = npx[(y * note.rect.w + x) as usize];
                }
            }
            assert!(back == first_frame(w, h, label, true), "{w}x{h}: with the note");
            assert!(!note.rect.is_empty() && note.rect.y > art.rect.y + art.rect.h, "{w}x{h}: the note is below the picture");
        }
    }

    /// An art file read back (`EarlyArt::to_file`'s layout).
    fn art_from_file(b: &[u8]) -> Option<EarlyArt> {
        if b.len() < 24 || &b[..8] != EARLY_ART_MAGIC {
            return None;
        }
        let u = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u32;
        let n = u32::from_le_bytes([b[20], b[21], b[22], b[23]]) as usize;
        // The loader's own rules (deploy/image/early-splash/early_splash.c load_art): whole runs, none empty, exactly the
        // rectangle's pixels, the rectangle on its screen. A file that breaks one is refused there, so it fails here too.
        let a = EarlyArt { ref_w: u(8), ref_h: u(10), rect: Rect { x: u(12) as i32, y: u(14) as i32, w: u(16) as i32, h: u(18) as i32 }, rle: b[24..].to_vec() };
        let runs_ok = n % 4 == 0 && a.rle.chunks(4).all(|r| r[0] > 0);
        let fits = a.rect.w > 0 && a.rect.h > 0 && (a.rect.x + a.rect.w) as u32 <= a.ref_w && (a.rect.y + a.rect.h) as u32 <= a.ref_h;
        let count: usize = a.rle.chunks(4).map(|r| r[0] as usize).sum();
        (b.len() == 24 + n && runs_ok && fits && count == (a.rect.w * a.rect.h) as usize).then_some(a)
    }

    /// The same picture up to what another CPU's text drawing changes: at most one pixel in a thousand, each at most four
    /// shades apart (measured 02.12.2026: one pixel, one shade, x86 against aarch64).
    fn nearly_same(a: &[u32], b: &[u32], what: &str) {
        assert_eq!(a.len(), b.len(), "{what}: another size (regenerate it)");
        let ch = |p: u32, s: u32| ((p >> s) & 0xff) as i32;
        let mut differ = 0;
        for (p, q) in a.iter().zip(b) {
            if p != q {
                differ += 1;
                let far = [16, 8, 0].iter().map(|s| (ch(*p, *s) - ch(*q, *s)).abs()).max().unwrap();
                assert!(far <= 4, "{what}: a pixel {far} shades off: not the current picture (regenerate it)");
            }
        }
        assert!(differ * 1000 <= a.len(), "{what}: {differ} of {} pixels differ: not the current picture (regenerate it)", a.len());
    }

    fn early_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/image/early-splash")
    }

    /// The art on the cards is what this module paints: deploy/image/early-splash/art is exactly what cards.txt makes
    /// (`cargo run --bin pocket-splash -- --early-art-all deploy/image/early-splash` after a change to the picture).
    #[test]
    fn the_committed_early_art_is_the_current_picture() {
        let dir = early_dir();
        let files = early_art_files(&std::fs::read_to_string(dir.join("cards.txt")).unwrap()).unwrap();
        let mut on_disk: Vec<String> = std::fs::read_dir(dir.join("art")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        on_disk.sort();
        assert_eq!(on_disk, files.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(), "the art files (regenerate: --early-art-all)");
        for (name, bytes) in &files {
            let disk = std::fs::read(dir.join("art").join(name)).unwrap();
            if disk == *bytes {
                continue;
            }
            // Text drawn on another kind of CPU can come out a shade apart on a pixel or two (the art is made on one, the
            // tests run on x86 and aarch64): the place and size exactly, the pixels within a shade or two.
            let (a, b) = (art_from_file(&disk), art_from_file(bytes));
            assert!(a.is_some() && b.is_some() && name.ends_with(".rle"), "art/{name} is not the current picture or not art the program takes (regenerate: --early-art-all)");
            let (a, b) = (a.unwrap(), b.unwrap());
            assert_eq!((a.ref_w, a.ref_h, a.rect), (b.ref_w, b.ref_h, b.rect), "art/{name}: another place or size (regenerate: --early-art-all)");
            nearly_same(&a.decode(), &b.decode(), &format!("art/{name}"));
        }
        // The generic RK3566 card picks every row by its tree: each row's model and compatible entries are in its index.
        let index = String::from_utf8(files.iter().find(|(n, _)| n == "index-rk3566").unwrap().1.clone()).unwrap();
        for b in crate::device::RK3566_BOARDS {
            assert!(index.contains(&format!("model {} {}\n", b.key, crate::device::rk3566_tree_model(b))), "{}", b.key);
            assert!(files.iter().any(|(n, _)| *n == format!("{}.rle", b.key)));
        }
    }

    /// Every card the image kit builds (scripts/image/pins*.sh <FAMILY>_MODELS) has its line in cards.txt, and every line
    /// is a card of the kit: a new model without art would boot without the early picture.
    #[test]
    fn every_kit_card_has_its_early_art() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut kit = std::collections::BTreeSet::new();
        for (file, families) in [("scripts/image/pins.sh", &["SM8250", "H700", "SM8550", "SM4450"][..]), ("scripts/image/pins-rk3566.sh", &["RK3566"][..]), ("scripts/image/pins-rk3566a.sh", &["RK3566A"][..]), ("scripts/image/pins-rk3326.sh", &["RK3326"][..]), ("scripts/image/pins-rk3576.sh", &["RK3576"][..])] {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            for fam in families {
                let start = text.find(&format!("\n{fam}_MODELS=\"")).unwrap_or_else(|| panic!("{fam}_MODELS in {file}")) + fam.len() + 10;
                let block = &text[start..start + text[start..].find('"').unwrap()];
                for line in block.lines().filter(|l| !l.trim().is_empty()) {
                    kit.insert((fam.to_string(), line.split(['|', ' ']).next().unwrap().to_string()));
                }
            }
        }
        let cards: std::collections::BTreeSet<(String, String)> = std::fs::read_to_string(early_dir().join("cards.txt"))
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f[0].to_string(), f[1].to_string())
            })
            .collect();
        assert!(kit.len() > 25, "{kit:?}");
        assert_eq!(cards, kit, "cards.txt and the kit's models");
    }

    /// The Brick card's start pictures are this picture with the handheld's name (docs/BOOT-SPLASH.md "On the TrimUI card"):
    /// regenerate with `pocket-splash --snapshot deploy/brick/msg/<file> --size WxH --subtitle "<line>" --after-early --at 0`.
    #[test]
    fn the_brick_start_pictures_are_the_current_picture() {
        let msg = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/brick/msg");
        for (file, (w, h), name) in [("starting.png", (1024, 768), "TrimUI Brick"), ("starting-brickpro.png", (1024, 768), "TrimUI Brick Pro"), ("starting-wide.png", (1280, 720), "TrimUI Smart Pro"), ("starting-smartpros.png", (1280, 720), "TrimUI Smart Pro S")] {
            let px = first_frame(w, h, Some(&format!("for {name}")), false);
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let disk = std::fs::read(msg.join(file)).unwrap();
            if disk == crate::screenshot::encode_rgb(w, h, &rgb).unwrap() {
                continue;
            }
            let mut reader = png::Decoder::new(std::io::Cursor::new(&disk[..])).read_info().expect("a PNG");
            let mut data = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut data).expect("its pixels");
            assert_eq!((info.width, info.height, info.color_type), (w, h, png::ColorType::Rgb), "{file}: regenerate it");
            let shipped: Vec<u32> = data.chunks(3).map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect();
            nearly_same(&shipped, &px, &format!("{file} with \"for {name}\""));
        }
        #[cfg(feature = "brick")]
        for b in crate::brick_profile::Board::ALL {
            assert!(["TrimUI Brick", "TrimUI Brick Pro", "TrimUI Smart Pro", "TrimUI Smart Pro S"].contains(&b.name()), "{}", b.name());
        }
    }

    fn card_check(since: u64, est: u64) -> Status {
        Status { stage: Stage::CardCheck, since, estimate: Some(Duration::from_secs(est)) }
    }

    /// A long start says what it does once the picture has been up 10 s (`start_stage`): the card check's line with its
    /// bar and the time left; a quicker one never shows it; the stage's end takes the line away; on a first start the
    /// stage takes the first start's line, and it stays past the minute instead of "Still starting…".
    #[test]
    fn a_long_start_says_what_it_does_after_ten_seconds() {
        use crate::start_stage::BAR_WAITS_AT;
        let mut t = Timeline::new(Motion::Full, false);
        t.set_stage(Some((card_check(3, 60), ms(2000))), ms(2000));
        let early = t.look(ms(9_000));
        assert_eq!((early.note, early.bar, early.left), (Note::None, None, Left::Unknown), "nothing before 10 s");
        let l = t.look(SAY_AFTER + FADE_IN);
        assert_eq!((l.note, l.note_a), (Note::Stage(Stage::CardCheck), 255));
        assert_eq!(l.left, Left::Seconds(50), "10 s (whole seconds) of 60");
        assert!(l.bar.is_some_and(|b| b > 0 && b < BAR_WAITS_AT), "{:?}", l.bar);
        assert!(t.look(SAY_AFTER).note_a < 255, "its line fades in like the others");
        // Read again: the same line (no new fade in), the bar further on.
        t.set_stage(Some((card_check(3, 60), ms(30_000))), ms(30_000));
        let later = t.look(ms(30_000));
        assert_eq!(later.note_a, 255);
        assert!(later.bar > l.bar);
        // Past its estimate: almost done, the bar short of its end.
        let past = t.look(ms(90_000));
        assert_eq!((past.left, past.bar), (Left::AlmostDone, Some(BAR_WAITS_AT)));
        // Done: no line before the minute, no bar.
        t.set_stage(None, ms(31_000));
        let done = t.look(ms(31_000));
        assert_eq!((done.note, done.bar, done.left), (Note::None, None, Left::Unknown));
        let mut f = Timeline::new(Motion::Full, true);
        f.set_stage(Some((card_check(0, 200), ms(0))), ms(0));
        assert_eq!(f.look(ms(5000)).note, Note::FirstStart);
        assert_eq!(f.look(SAY_AFTER + FADE_IN).note, Note::Stage(Stage::CardCheck));
        assert_eq!(f.look(LATE + ms(5000)).note, Note::Stage(Stage::CardCheck));
        // A stage without an estimate: its line alone.
        let mut g = Timeline::new(Motion::Off, false);
        g.set_stage(Some((Status { stage: Stage::Library, since: 0, estimate: None }, ms(0))), ms(0));
        let lib = g.look(ms(12_000));
        assert_eq!((lib.note, lib.note_a, lib.bar, lib.left), (Note::Stage(Stage::Library), 255, None, Left::Unknown));
        // While a stage shows, the picture is drawn again once a second (the bar, the time left), not every frame.
        let mut quiet = Timeline::new(Motion::Off, false);
        quiet.set_stage(Some((card_check(0, 60), ms(0))), ms(0));
        assert_eq!(quiet.next_change(ms(2000)), Some(SAY_AFTER), "nothing to draw before its line comes");
        assert_eq!(quiet.next_change(ms(20_000)), Some(ms(20_000) + STAGE_STEP));
    }

    /// The stage's line, bar and time left sit in the note's band on every screen and in every language: inside the screen
    /// with a margin, clear of the picture and the device line, the bar's filled part in Dust over its darker track.
    #[test]
    fn a_stages_line_bar_and_time_left_fit_every_screen_and_language() {
        for (w, h) in [(640, 480), (720, 480), (960, 544), (720, 720), (1024, 768), (1280, 720), (1240, 1080), (1920, 1080), (544, 960)] {
            for lang in crate::i18n::Lang::ALL {
                let _l = crate::i18n::for_this_thread(lang);
                let mut s = Scene::with_subtitle(w, h, Some("for Anbernic RG35XX Plus"));
                let mut t = Timeline::new(Motion::Off, false);
                t.set_stage(Some((card_check(0, 60), ms(0))), ms(0));
                let look = t.look(ms(20_000));
                let buf = picture(&mut s, &look);
                let band = s.note_rect();
                let pic = s.picture_rect().union(s.subtitle_rect().unwrap());
                assert!(band.y >= pic.y + pic.h + 2, "{w}x{h}: the stage's band {band:?} runs into the picture {pic:?}");
                assert!(band.y + band.h <= h as i32, "{w}x{h}: below the screen");
                let lit: Vec<(i32, i32)> = (0..h as i32)
                    .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
                    .filter(|&(x, y)| buf[(y * w as i32 + x) as usize] != VOID && !(pic.y..pic.y + pic.h).contains(&y))
                    .collect();
                assert!(lit.iter().all(|&(x, y)| y >= band.y && y < band.y + band.h), "{w}x{h} {lang:?}: outside the band");
                let (x0, x1) = (lit.iter().map(|p| p.0).min().unwrap(), lit.iter().map(|p| p.0).max().unwrap());
                assert!(x0 >= 8 && x1 < w as i32 - 8, "{w}x{h} {lang:?}: {x0}..{x1} runs off the screen");
                // The bar: Dust from its left end, the track after the fill, never brighter than Dust.
                let bar = s.stage_bar_rect(s.stage_base(true));
                let (_, _, _, lp) = s.stage_block();
                assert!(s.stage_base(true) + s.stage_drop() + lp as i32 / 4 <= h as i32 - (h as f32 * 0.055).round() as i32, "{w}x{h}: the time left keeps clear of the bottom edge");
                let row = bar.y + bar.h / 2;
                assert_eq!(buf[(row * w as i32 + bar.x) as usize], DUST, "{w}x{h}: the bar's filled part");
                assert_eq!(buf[(row * w as i32 + bar.x + bar.w - 1) as usize], STAGE_TRACK, "{w}x{h}: the bar's track");
                assert!(lit.iter().all(|&(x, y)| red(buf[(y * w as i32 + x) as usize]) <= red(DUST)), "Dust, never brighter");
            }
        }
    }

    /// With a stage the boot screen still costs little: about one frame more a second than without.
    #[test]
    fn a_stage_redraws_about_once_a_second() {
        struct StageWatch(std::rc::Rc<std::cell::Cell<Duration>>, bool);
        impl Watch for StageWatch {
            fn told_to_stop(&mut self) -> bool {
                self.0.get() >= ms(40_000)
            }
            fn sway_starting(&mut self) -> bool {
                false
            }
            fn stage(&mut self) -> Option<(Status, Duration)> {
                self.1.then(|| (card_check(0, 60), self.0.get()))
            }
        }
        let frames = |stage: bool| {
            let now = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
            let fmt = Format::xrgb(108, 124);
            let mut screen = FakeScreen { frame: vec![0; fmt.frame_len()], writes: 0, taken_at: None, now: now.clone(), fail: false };
            let mut clock = FakeClock { now: now.clone(), sleeps: Vec::new() };
            let mut scene = Scene::new(124, 108);
            run(&mut scene, &mut screen, &fmt, Turn::Cw, Timeline::new(Motion::Full, false), &mut clock, &mut StageWatch(now, stage)).frames
        };
        let (with, without) = (frames(true), frames(false));
        assert!(with > without, "the stage was drawn: {with} vs {without}");
        assert!(with <= without + 30 + 13, "{with} frames with a stage, {without} without, over 40 s");
    }
}
