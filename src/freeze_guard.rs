//! Continue's freeze guard: a game that hung is never written over the Continue that worked (docs/user/continue.md,
//! "A game that got stuck").
//!
//! RG556, 01.12.2026 (notes/rg556-armsx2-freeze-2026-12-01.md): two PS2 games hung in ARMSX2 (the emulator ran on, the
//! game inside stood still). Quit wrote that hang into the Continue state, so every Continue after it hung again.
//! Now the Quit (and the save before sleep) asks first whether the game is stuck; if so the Continue it had stays as it
//! is, nothing is written, and the shelf says so ([`KEPT`]).
//!
//! Only cheap signals, and always more than one, so a game's own still menu or pause screen is never taken for a hang:
//!
//! - **pocket-core** ([`Watch`]): the picture has not changed for [`STILL_FOR`] of play (the pause menu, sleep and
//!   "Where was I?" don't count; fast-forward, rewind, a Load and From the start begin the count again), the player
//!   pressed buttons [`PRESSES`] times on at least two different buttons in that time, Start among them, without any
//!   answer on the screen (Start pauses, unpauses or skips in nearly every game: a still menu or cutscene that waits for
//!   another button answers it), and the picture is not dark (a black loading screen ignores buttons too). One sampled
//!   hash every [`SAMPLE_EVERY`]; hardware-rendered cores have no picture here and are never judged.
//! - **ARMSX2** ([`armsx2_stuck`]): its PerfLog (every 30 s in `logs/emulog.txt`) reports the PS2 still running at full
//!   speed while its graphics do nothing (GPU 0 %, GS at most 5 %) for the last two reports in a row ([`STALLED_REPORTS`],
//!   a minute: a lit loading screen that draws nothing for half a minute is no hang), and the picture the pause menu
//!   opened on is not dark. Both hangs showed exactly that (GS 2 %, GPU 0 % at 50 fps for minutes; normal play GS 16 to
//!   36 %, GPU 5 to 34 %). Time in pocket-ui's pause menu stops the emulator (SIGSTOP) and pulls that interval's fps
//!   down: such an interval counts for nothing, unless it shows drawing, which ends the hang; nothing from before the
//!   last loaded state counts.
//! - Dolphin, Azahar and hakuX report nothing cheap yet: they are never judged stuck; Dolphin and Azahar keep the previous
//!   Continue (below) as their way back.
//! - Only a Continue that exists is kept: a game's first Quit is saved as always.
//!
//! Every Continue that gets replaced is kept one step back as "Previous quit" (`states::Target::Prev`), so a hang
//! the guard missed is one Load away from the moment before it.

use std::time::Duration;

/// How long the picture must stand still in play before buttons without an answer count.
pub const STILL_FOR: Duration = Duration::from_secs(30);
/// Presses (new ones, of any button) without an answer on the screen.
pub const PRESSES: u32 = 3;
/// Different buttons among them: someone trying to get the game going, not a thumb resting on one key.
pub const DIFFERENT_BUTTONS: u32 = 2;
/// Start (libretro's RETRO_DEVICE_ID_JOYPAD_START bit), one of them: the button every game answers somehow.
pub const START: u32 = 1 << 3;
/// How often the picture is hashed.
pub const SAMPLE_EVERY: Duration = Duration::from_millis(500);

/// What the shelf says after a Quit that kept the Continue.
pub const KEPT: &str = "The game seemed stuck, so your last Continue was kept.";
/// Where pocket-core leaves [`KEPT`] for pocket-ui (a runtime file, like `notice::ERROR_FILE`).
pub const KEPT_FILE: &str = "/tmp/pocket-core.stuck-kept";

/// pocket-core's watch over the running game. Fed once per refresh of play ([`Watch::play`]).
#[derive(Default, Debug)]
pub struct Watch {
    hash: Option<u64>,
    /// Play since the picture last changed.
    still: Duration,
    since_sample: Duration,
    /// Buttons held at the last refresh (a press is a button that wasn't).
    held: u32,
    presses: u32,
    pressed: u32,
    /// Whether the still picture has light in it, asked once per still picture.
    lit: Option<bool>,
}

impl Watch {
    /// One refresh of play: `dt` the game time it ran, `buttons` every player's buttons (0 while HOME is held),
    /// `picture` the frame the core made this refresh (None: it repeated the last one), `lit` whether that picture has
    /// light in it (asked at most once per still picture).
    pub fn play(&mut self, dt: Duration, buttons: u32, picture: Option<&[u8]>, lit: impl FnOnce() -> bool) {
        let new = buttons & !self.held;
        self.held = buttons;
        self.still += dt;
        self.since_sample += dt;
        if new != 0 {
            self.presses += new.count_ones();
            self.pressed |= new;
        }
        // Once the picture has stood still that long, every new frame is looked at: a game that answers at last is
        // never judged on a sample from before (Sol review 01.12.2026).
        let due = self.since_sample >= SAMPLE_EVERY || self.hash.is_none() || self.still >= STILL_FOR;
        if let Some(data) = picture.filter(|d| !d.is_empty() && due) {
            self.since_sample = Duration::ZERO;
            let h = picture_hash(data);
            if self.hash != Some(h) {
                self.hash = Some(h);
                self.still = Duration::ZERO;
                self.presses = 0;
                self.pressed = 0;
                self.lit = None;
                return;
            }
        }
        // Also when the core only repeats its frame (None): the picture on the screen is the one hashed last.
        if self.hash.is_some() && self.still >= STILL_FOR && self.lit.is_none() {
            self.lit = Some(lit());
        }
    }

    /// A Load, a restart or a rewind: what stood still before is no evidence about the game now.
    pub fn forget(&mut self) {
        *self = Watch { held: self.held, ..Watch::default() };
    }

    /// Whether the game looks stuck: every signal of the module's list at once.
    pub fn stuck(&self) -> bool {
        self.hash.is_some()
            && self.still >= STILL_FOR
            && self.presses >= PRESSES
            && self.pressed.count_ones() >= DIFFERENT_BUTTONS
            && self.pressed & START != 0
            && self.lit == Some(true)
    }

    /// For the log: the evidence as it stands.
    pub fn line(&self) -> String {
        format!("still {:.0} s, {} presses on {} buttons, lit {:?}", self.still.as_secs_f32(), self.presses, self.pressed.count_ones(), self.lit)
    }
}

/// A fast hash of a frame's bytes, eight at a time (a moved cursor of a few pixels changes it).
pub fn picture_hash(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ data.len() as u64;
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        h = (h ^ u64::from_le_bytes(c.try_into().unwrap())).wrapping_mul(0x100_0000_01b3).rotate_left(29);
    }
    for b in chunks.remainder() {
        h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// What is known of the picture the game stands on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Picture {
    /// Something to see: a menu, a scene.
    Lit,
    /// Black or nearly: a loading screen may wait like this.
    Dark,
    /// No picture (the screenshot failed, a sleep's save).
    Unknown,
}

impl Picture {
    /// The pause menu's picture of a standalone emulator (`grim`, 0x00RRGGBB pixels): lit by `boot_screen::lit`'s rule
    /// over the middle quarter.
    pub fn of_image(img: Option<&crate::image::Image>) -> Picture {
        let Some(img) = img.filter(|i| i.w > 0 && i.h > 0 && i.px.len() >= (i.w * i.h) as usize) else { return Picture::Unknown };
        let (w, h) = (img.w as usize, img.h as usize);
        let mut rgba = Vec::with_capacity(w * h);
        for y in h / 4..h / 4 + (h / 2).max(1) {
            for x in w / 4..w / 4 + (w / 2).max(1) {
                let p = img.px[y * w + x];
                rgba.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
            }
        }
        if crate::boot_screen::lit(&rgba) { Picture::Lit } else { Picture::Dark }
    }
}

/// One PerfLog interval of ARMSX2's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Interval {
    /// Seconds since ARMSX2's start when it was written; it covers the time since the line before.
    pub at: f32,
    pub fps: f32,
    pub gs: u32,
    pub gpu: u32,
}

/// The lowest fps of an interval that was all play: pocket-ui's pause menu stops ARMSX2, and a few seconds of that
/// pull 50 or 60 fps below this.
pub const FULL_SPEED_FPS: f32 = 45.0;
/// GS load at most this (percent) with GPU 0 %: the game draws nothing.
pub const STALL_GS: u32 = 5;

impl Interval {
    pub fn full_speed(&self) -> bool {
        self.fps >= FULL_SPEED_FPS
    }

    pub fn stalled(&self) -> bool {
        self.gpu == 0 && self.gs <= STALL_GS
    }
}

/// `[   32.3054] PerfLog: 49.7 fps | EE 15% GS 2% VU 0% GPU 0% | frame 1496`
fn perf_line(line: &str) -> Option<Interval> {
    let (stamp, rest) = line.trim_start().strip_prefix('[')?.split_once(']')?;
    let rest = rest.trim_start().strip_prefix("PerfLog: ")?;
    let mut parts = rest.split('|');
    let fps = parts.next()?.trim().strip_suffix("fps")?.trim().parse().ok()?;
    let loads = parts.next()?;
    let pct = |name: &str| -> Option<u32> {
        let mut words = loads.split_whitespace();
        words.find(|w| *w == name)?;
        words.next()?.strip_suffix('%')?.parse().ok()
    };
    Some(Interval { at: stamp.trim().parse().ok()?, fps, gs: pct("GS")?, gpu: pct("GPU")? })
}

/// `[  107.0888] OSD [MemoryCardSave0]: Memory Card 'Mcd001.ps2' was saved to storage.`: the game wrote its save.
fn card_line(line: &str) -> Option<f32> {
    if !line.contains("Memory Card") || !line.contains("was saved") {
        return None;
    }
    line.trim_start().strip_prefix('[')?.split_once(']')?.0.trim().parse().ok()
}

/// `[  101.6823] OSD [LoadStateFromSlot]: Loaded state from slot 99.`: when ARMSX2 last loaded a state (any slot, any
/// way: Continue, Load, its own hotkey).
fn load_line(line: &str) -> Option<f32> {
    if !line.contains("Loaded state") {
        return None;
    }
    line.trim_start().strip_prefix('[')?.split_once(']')?.0.trim().parse().ok()
}

/// The PerfLog intervals of this ARMSX2 session that lie wholly after the last loaded state (a little slack for the
/// clocks), oldest first. A memory card write counts as an interval that drew: the game was doing something (RG556
/// 21:28, after a Load: "Memory Card 'Mcd001.ps2' was saved"), whatever the reports before it said.
pub fn intervals_since_load(log: &str) -> Vec<Interval> {
    let mut out: Vec<Interval> = Vec::new();
    let mut last_load: Option<f32> = None;
    let mut prev_at: Option<f32> = None;
    for line in log.lines() {
        if let Some(t) = load_line(line) {
            last_load = Some(t);
            out.clear();
        } else if let Some(at) = card_line(line) {
            out.push(Interval { at, fps: 0.0, gs: 100, gpu: 100 });
        } else if let Some(i) = perf_line(line) {
            // An interval runs from the line before (the first one: about 30 s back).
            let start = prev_at.unwrap_or(i.at - 30.0);
            prev_at = Some(i.at);
            if last_load.is_none_or(|l| start >= l - 1.0) {
                out.push(i);
            }
        }
    }
    out
}

/// Full-speed PerfLog reports in a row that drew nothing: a minute.
pub const STALLED_REPORTS: usize = 2;

/// Whether ARMSX2's own numbers say the game is stuck: the newest [`STALLED_REPORTS`] full-speed intervals since the last
/// load drew nothing, and no interval after them drew anything (a paused one that shows drawing means the game ran on);
/// never on a dark picture (the pause menu's; none before a sleep).
pub fn armsx2_stuck(log: &str, picture: Picture) -> bool {
    if picture == Picture::Dark {
        return false;
    }
    let mut run = 0;
    for i in intervals_since_load(log).iter().rev() {
        match (i.full_speed(), i.stalled()) {
            (true, true) => run += 1,
            (false, true) => {}
            (_, false) => break,
        }
    }
    run >= STALLED_REPORTS
}

/// ARMSX2's log of the running session (it starts a new one with every start).
pub const ARMSX2_LOG: &str = "/storage/.config/ARMSX2/logs/emulog.txt";

/// The end of a log (at most 256 KB): the newest lines are what counts.
pub fn read_tail(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX: u64 = 256 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(MAX))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// pocket-core: the Quit kept the Continue; pocket-ui says [`KEPT`] on the shelf ([`take_kept`]).
pub fn note_kept(file: &std::path::Path, kept: bool) {
    if kept {
        let _ = std::fs::write(file, KEPT);
    } else {
        let _ = std::fs::remove_file(file);
    }
}

/// pocket-ui after a pocket-core game: [`KEPT`] once if pocket-core left it.
pub fn take_kept(file: &std::path::Path) -> Option<&'static str> {
    let said = std::fs::read_to_string(file).ok();
    let _ = std::fs::remove_file(file);
    said.filter(|s| s.trim() == KEPT).map(|_| KEPT)
}

static STANDALONE_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A standalone emulator's Quit or sleep (in pocket-ui itself) kept the Continue (`kept`), or a later one wrote a new
/// one after all (then nothing is said).
pub fn note_kept_standalone(kept: bool) {
    STANDALONE_KEPT.store(kept, std::sync::atomic::Ordering::Relaxed);
}

/// pocket-ui after a standalone game: [`KEPT`] once.
pub fn take_kept_standalone() -> Option<&'static str> {
    STANDALONE_KEPT.swap(false, std::sync::atomic::Ordering::Relaxed).then_some(KEPT)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_A: [u8; 64] = [7; 64];

    fn frame_b() -> [u8; 64] {
        let mut f = FRAME_A;
        f[40] = 8;
        f
    }

    /// `secs` of play at 60 fps on one picture, pressing `presses` (a new press every 2 s, cycling through them).
    fn play(w: &mut Watch, secs: u32, picture: &[u8], presses: &[u32], lit: bool) {
        for i in 0..secs * 60 {
            let buttons = if !presses.is_empty() && i % 120 < 6 { presses[(i / 120) as usize % presses.len()] } else { 0 };
            w.play(Duration::from_micros(16_667), buttons, Some(picture), || lit);
        }
    }

    #[test]
    fn a_still_lit_picture_that_ignores_several_buttons_is_stuck() {
        let mut w = Watch::default();
        play(&mut w, 40, &FRAME_A, &[1, 8, 4], true);
        assert!(w.stuck(), "{}", w.line());
    }

    #[test]
    fn without_start_a_still_screen_may_wait_for_one_button() {
        let mut w = Watch::default();
        play(&mut w, 60, &FRAME_A, &[1, 2, 4, 16], true);
        assert!(!w.stuck(), "a cutscene or menu that waits for one button: {}", w.line());
    }

    #[test]
    fn a_still_menu_nobody_touches_is_not_stuck() {
        let mut w = Watch::default();
        play(&mut w, 600, &FRAME_A, &[], true);
        assert!(!w.stuck(), "a pause screen left alone for ten minutes: {}", w.line());
    }

    #[test]
    fn one_button_held_or_tapped_alone_is_not_enough() {
        let mut w = Watch::default();
        play(&mut w, 60, &FRAME_A, &[1], true);
        assert!(!w.stuck(), "the same key again and again (a menu that waits for another one): {}", w.line());
    }

    #[test]
    fn a_dark_still_picture_is_a_loading_screen_not_a_hang() {
        let mut w = Watch::default();
        play(&mut w, 60, &FRAME_A, &[1, 8, 4], false);
        assert!(!w.stuck(), "{}", w.line());
    }

    #[test]
    fn any_change_of_the_picture_starts_the_count_again() {
        let mut w = Watch::default();
        play(&mut w, 25, &FRAME_A, &[1, 8, 4], true);
        play(&mut w, 1, &frame_b(), &[], true);
        play(&mut w, 25, &frame_b(), &[1, 8, 4], true);
        assert!(!w.stuck(), "25 s still since the last change is not enough: {}", w.line());
        play(&mut w, 10, &frame_b(), &[1, 8], true);
        assert!(w.stuck(), "{}", w.line());
    }

    #[test]
    fn a_game_that_answers_at_last_is_seen_at_once() {
        let mut w = Watch::default();
        play(&mut w, 40, &FRAME_A, &[1, 8, 4], true);
        assert!(w.stuck());
        // One new frame, well inside a sample period: no stale verdict for the Quit that follows.
        w.play(Duration::from_millis(16), 0, Some(&frame_b()), || true);
        assert!(!w.stuck(), "{}", w.line());
    }

    #[test]
    fn a_short_still_moment_is_not_stuck_and_forget_starts_over() {
        let mut w = Watch::default();
        play(&mut w, 20, &FRAME_A, &[1, 8, 4], true);
        assert!(!w.stuck());
        play(&mut w, 20, &FRAME_A, &[1, 8, 4], true);
        assert!(w.stuck());
        w.forget();
        assert!(!w.stuck(), "a Load: the game is another one now");
    }

    #[test]
    fn repeated_frames_count_as_the_same_picture() {
        let mut w = Watch::default();
        w.play(Duration::from_millis(16), 0, Some(&FRAME_A), || true);
        for i in 0..40 * 60 {
            let buttons = if i % 120 < 6 { [1, 8, 4][(i / 120) % 3] } else { 0 };
            w.play(Duration::from_micros(16_667), buttons, None, || true);
        }
        assert!(w.stuck(), "a core that says 'same frame' for 40 s, never a new one (Sol review 01.12.2026): {}", w.line());
    }

    #[test]
    fn no_picture_at_all_is_never_judged() {
        let mut w = Watch::default();
        for i in 0..60 * 60 {
            w.play(Duration::from_micros(16_667), if i % 120 < 6 { [1, 8, 4][(i / 120) % 3] } else { 0 }, None, || true);
        }
        assert!(!w.stuck(), "a hardware-rendered core: nothing to compare");
    }

    // The two real hangs on the RG556, 01.12.2026 (notes/rg556-armsx2-freeze-2026-12-01.md), and normal play.
    const RTL_HANG: &str = "\
[    2.4603] OSD [LoadStateFromSlot]: Loaded state from slot 99.
[   32.3054] PerfLog: 49.7 fps | EE 15% GS 2% VU 0% GPU 0% | frame 1496
[   62.5659] PerfLog: 49.3 fps | EE 15% GS 2% VU 0% GPU 0% | frame 2989
[   92.5865] PerfLog: 50.0 fps | EE 14% GS 2% VU 0% GPU 0% | frame 4490
";
    const RTL_PLAYING: &str = "\
[    6.3148] OSD [SaveStateSlot1]: Saving state to slot 1...
[   32.3370] PerfLog: 41.2 fps | EE 47% GS 30% VU 20% GPU 32% | frame 1243
[   62.6580] PerfLog: 50.0 fps | EE 48% GS 30% VU 19% GPU 33% | frame 2759
[   93.0774] PerfLog: 50.0 fps | EE 48% GS 30% VU 20% GPU 34% | frame 4280
";

    #[test]
    fn armsx2_hang_from_the_rg556_is_stuck() {
        assert!(armsx2_stuck(RTL_HANG, Picture::Lit));
        assert!(armsx2_stuck(RTL_HANG, Picture::Unknown), "three intervals without a picture");
        assert!(!armsx2_stuck(RTL_HANG, Picture::Dark), "a dark screen may be loading");
        let burnout = "[    3.0] OSD [LoadStateFromSlot]: Loaded state from slot 99.\n[   33.1] PerfLog: 59.9 fps | EE 34% GS 3% VU 0% GPU 0% | frame 1800\n";
        assert!(!armsx2_stuck(burnout, Picture::Lit), "half a minute may be a lit loading screen");
        let burnout = format!("{burnout}[   63.2] PerfLog: 59.9 fps | EE 34% GS 3% VU 0% GPU 0% | frame 3600\n");
        assert!(armsx2_stuck(&burnout, Picture::Lit));
    }

    #[test]
    fn armsx2_playing_is_not_stuck() {
        assert!(!armsx2_stuck(RTL_PLAYING, Picture::Lit));
        assert!(!armsx2_stuck("", Picture::Lit), "no PerfLog (another build): never judged");
    }

    #[test]
    fn armsx2_hang_starts_after_play() {
        let onset = format!("{RTL_PLAYING}[  123.5417] PerfLog: 49.4 fps | EE 10% GS 5% VU 3% GPU 0% | frame 5784\n");
        assert!(!armsx2_stuck(&onset, Picture::Lit), "one report: Previous quit is the way back (21:09 on the RG556)");
        let onset = format!("{onset}[  154.0] PerfLog: 49.9 fps | EE 14% GS 2% VU 0% GPU 0% | frame 7300\n");
        assert!(armsx2_stuck(&onset, Picture::Lit));
    }

    #[test]
    fn armsx2_a_load_after_the_hang_ends_it() {
        // Alex 21:28: the hang, then Load (its pause stops ARMSX2: 36 fps), and the game ran again.
        let log = format!("{RTL_HANG}[  101.6823] OSD [LoadStateFromSlot]: Loaded state from slot 99.\n[  122.7485] PerfLog: 36.1 fps | EE 26% GS 16% VU 0% GPU 5% | frame 5579\n");
        assert!(!armsx2_stuck(&log, Picture::Lit), "nothing from before the load counts");
        assert!(intervals_since_load(&log).is_empty(), "the interval the load fell in started before it");
    }

    #[test]
    fn armsx2_time_in_the_pause_menu_is_no_evidence() {
        // A healthy game: the pause menu (SIGSTOP) open most of an interval pulls everything down, fps too.
        let log = format!("{RTL_PLAYING}[  124.0] PerfLog: 12.0 fps | EE 3% GS 1% VU 0% GPU 0% | frame 4650\n");
        assert!(!armsx2_stuck(&log, Picture::Lit));
        // A stuck game stays stuck across a pause interval.
        let log = format!("{RTL_HANG}[  124.0] PerfLog: 12.0 fps | EE 3% GS 1% VU 0% GPU 0% | frame 4650\n");
        assert!(armsx2_stuck(&log, Picture::Unknown));
        // A paused interval that shows drawing: the game ran on after the still part (Sol review 01.12.: a lit loading
        // screen, then play, then the pause menu before the next full report).
        let log = format!("{RTL_HANG}[  124.0] PerfLog: 30.0 fps | EE 20% GS 12% VU 6% GPU 9% | frame 4650\n");
        assert!(!armsx2_stuck(&log, Picture::Lit));
        // The game wrote its memory card after the still reports: it is going on.
        let log = format!("{RTL_HANG}[  100.0] OSD [MemoryCardSave0]: Memory Card 'Mcd001.ps2' was saved to storage.\n");
        assert!(!armsx2_stuck(&log, Picture::Lit));
    }

    #[test]
    fn perf_lines_parse_and_the_session_summary_is_ignored() {
        assert_eq!(perf_line("[   32.3054] PerfLog: 49.7 fps | EE 15% GS 2% VU 0% GPU 0% | frame 1496"),
            Some(Interval { at: 32.3054, fps: 49.7, gs: 2, gpu: 0 }));
        assert_eq!(perf_line("[  124.3354] PerfLog session: 5654 frames in 122.1s wall = 46.28 fps average"), None);
        assert_eq!(perf_line("PerfLog: 49.7 fps"), None);
        // Newer ARMSX2 adds the GS back thread and the IOP thread when they exist (PerformanceMetrics.cpp).
        assert_eq!(perf_line("[   62.0] PerfLog: 59.9 fps | EE 34% GS 3% GSB 1% VU 0% IOP 4% GPU 0% | frame 3600"),
            Some(Interval { at: 62.0, fps: 59.9, gs: 3, gpu: 0 }));
    }

    #[test]
    fn the_picture_of_the_pause_menu_decides_lit_or_dark() {
        let img = |px: u32| crate::image::Image { w: 8, h: 8, px: vec![px; 64] };
        assert_eq!(Picture::of_image(Some(&img(0x00_80_80_80))), Picture::Lit);
        assert_eq!(Picture::of_image(Some(&img(0x00_02_02_02))), Picture::Dark);
        assert_eq!(Picture::of_image(None), Picture::Unknown);
    }

    #[test]
    fn the_kept_note_shows_once() {
        let dir = crate::testutil::TestDir::new("freeze-kept");
        let file = dir.join("stuck-kept");
        note_kept(&file, true);
        assert_eq!(take_kept(&file), Some(KEPT));
        assert_eq!(take_kept(&file), None);
        note_kept(&file, true);
        note_kept(&file, false);
        assert_eq!(take_kept(&file), None, "a later save that went through takes it back");
    }

    /// Damaged inputs say nothing: another note, a missing log, a cut or garbled PerfLog line is no evidence of a hang.
    #[test]
    fn file_source_rule_freeze_guard_files() {
        let dir = crate::testutil::TestDir::new("freeze-files");
        let file = dir.join("stuck-kept");
        for junk in [b"".as_slice(), b"\xff\xfe", b"The game seemed stuck", b"Couldn't save"] {
            std::fs::write(&file, junk).unwrap();
            assert_eq!(take_kept(&file), None, "{junk:?}");
            assert!(!file.exists());
        }
        assert_eq!(read_tail(&dir.join("missing.txt")), None);
        let log = dir.join("emulog.txt");
        let hang = RTL_HANG.as_bytes();
        let second = RTL_HANG.match_indices("PerfLog").nth(1).unwrap().0;
        for cut in [10, second - 30, second + 20, second + 40] {
            std::fs::write(&log, &hang[..cut]).unwrap();
            let text = read_tail(&log).unwrap();
            assert!(!armsx2_stuck(&text, Picture::Unknown), "a log cut at {cut} has fewer than two whole intervals");
        }
        let mut flipped = hang.to_vec();
        for b in flipped.iter_mut().filter(|b| b.is_ascii_digit()) { *b = b'\xff'; }
        std::fs::write(&log, &flipped).unwrap();
        assert!(!armsx2_stuck(&read_tail(&log).unwrap(), Picture::Lit), "numbers that don't parse are no evidence");
    }
}
