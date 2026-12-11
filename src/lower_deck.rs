//! Our player's lower display on a dual-screen Android handheld (docs/ANDROID-DUAL-SCREEN.md, "In a game"): what it shows
//! while a game of ours runs on the upper one, as the RG DS Plus's lower screen does under pocket-core.
//!
//! - Playing: black. On the OLED panels of these handhelds black pixels are off: nothing to look at, nothing to wear in,
//!   no light from a launcher Android would put there otherwise. A DS game split over two displays shows its other
//!   screen there instead (`ds_dual`).
//! - The pause menu open above: the paused deck the handheld view painted when the game started (`Picture`): the game
//!   in its console, its name, and while the menu's main page is in front its controls (`Controls`): a large Continue
//!   card, the first four save slots (a tap on a slot that holds a save loads it, on an empty one saves there, as the
//!   menu's Load and Save on that slot do) and, for a DS game split over two displays, Swap screens. The player puts the
//!   slots' saved pictures in as they are when the pause opens. Over a split DS game the deck's controls lie over that
//!   display's DS screen, dimmed, so where the game stands stays in sight.
//! - Settings › Screen & sound › Lower screen Off: black the whole game.
//!
//! The view and the player are two processes: the view paints the paused deck into a file once (`PICTURE`), the player
//! shows it (`PlayerSecond.java`) and asks `LowerDeck` what to show after each frame and what a tap there hit.

/// The paused deck's file in the app's data folder, made new for every game of ours that starts.
pub const PICTURE: &str = "lower-pause.deck";

/// What the player does with the lower display for one game (chosen by the view, `second_display::player_lower`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Black the whole game (Lower screen Off).
    Dark,
    /// Black while playing, the paused deck under the pause menu.
    PauseDeck,
}

impl Mode {
    /// The name in the player's launch (`lowerMode`).
    pub fn name(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::PauseDeck => "deck",
        }
    }

    pub fn parse(name: &str) -> Option<Mode> {
        match name {
            "dark" => Some(Mode::Dark),
            "deck" => Some(Mode::PauseDeck),
            _ => None,
        }
    }
}

/// What the lower display shows now. `code` is what `PlayerSecond.java` gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    Black,
    /// The game in its console, no controls (a page of the pause menu other than its main one is in front).
    Deck,
    /// The game in its console and its controls: Continue, the slots, Swap screens where it applies.
    DeckWithContinue,
}

impl Shows {
    pub fn code(self) -> i32 {
        match self {
            Shows::Black => 0,
            Shows::Deck => 1,
            Shows::DeckWithContinue => 2,
        }
    }
}

/// `LowerDeck::state`'s bit for "the slots changed since the player last told Java about them": Java asks for them again
/// (`slot_lines`) and puts their pictures in.
pub const SLOTS_CHANGED: i32 = 0x10;

/// What the lower display shows: `paused` the pause menu is open above, `main_page` it shows its first page (where
/// Continue is), `picture` the view's paused deck could be read.
pub fn shows(mode: Mode, picture: bool, paused: bool, main_page: bool) -> Shows {
    match (mode, picture, paused) {
        (Mode::PauseDeck, true, true) if main_page => Shows::DeckWithContinue,
        (Mode::PauseDeck, true, true) => Shows::Deck,
        _ => Shows::Black,
    }
}

/// A rectangle in the picture's pixels (x, y, w, h).
pub type Rect = (i32, i32, i32, i32);

/// How many save slots the paused deck shows: the first four of the game's slots.
pub const SLOTS: usize = 4;

/// Where the paused deck's controls are, as the view painted them (all None: the deck had none to paint, no game on it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    /// The Continue card.
    pub cont: Option<Rect>,
    /// Swap screens (a DS game split over two displays).
    pub swap: Option<Rect>,
    /// The slot cards, for a tap, and inside each the place of its saved picture.
    pub slots: Option<[Rect; SLOTS]>,
    pub slot_pics: Option<[Rect; SLOTS]>,
}

/// The start of the file: its size, where the controls are, and the two patches (`Picture::encode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub w: u32,
    pub h: u32,
    pub controls: Controls,
    /// Where the picture with the controls differs from the calm one: only these pixels are kept twice.
    pub patch: Rect,
    /// Where Swap screens is painted over the picture with the controls (0, 0, 0, 0: none).
    pub swap_patch: Rect,
}

impl Header {
    /// The Continue card (the old name: it was a pill on the strip).
    pub fn pill(&self) -> Option<Rect> {
        self.controls.cont
    }
}

const MAGIC: &[u8; 8] = b"PUILOW02";
/// The magic, the size, then twelve rectangles: Continue, the patch, Swap, its patch, the four slots, their pictures.
const RECTS: usize = 4 + 2 * SLOTS;
const HEADER_LEN: usize = 8 + 4 * 2 + 4 * 4 * RECTS;
/// No real panel is larger: a larger number is a broken file, not a picture to make room for.
const MAX_SIDE: u32 = 4096;
const NONE: Rect = (0, 0, 0, 0);

/// The paused deck as the view painted it: `base` the calm deck (the menu's other pages), `patch` the pixels of
/// `Header::patch` with the controls, `swap_patch` those of `Header::swap_patch` with Swap screens too. Pixels are
/// 0xAARRGGBB, opaque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub header: Header,
    pub base: Vec<u32>,
    pub patch: Vec<u32>,
    pub swap_patch: Vec<u32>,
}

impl Picture {
    /// The file from the deck painted at `w` x `h` calm (`calm`), with its controls (`with`) and, for a DS game, with Swap
    /// screens as well (`with_swap`), the controls at `controls`. Little-endian numbers, then `calm`, then the patches
    /// (`PlayerSecond.java` reads it the same way).
    pub fn encode(w: u32, h: u32, calm: &[u32], with: &[u32], with_swap: Option<&[u32]>, controls: Controls) -> Vec<u8> {
        let n = (w * h) as usize;
        assert!(calm.len() == n && with.len() == n && with_swap.is_none_or(|s| s.len() == n), "pictures of {w}x{h}");
        let patch = differ(w, h, calm, with);
        let swap_patch = with_swap.map_or(NONE, |s| differ(w, h, with, s));
        let controls = Controls { swap: controls.swap.filter(|_| with_swap.is_some()), ..controls };
        let mut out = Vec::with_capacity(HEADER_LEN + 4 * (n + area(patch) + area(swap_patch)));
        out.extend_from_slice(MAGIC);
        for v in [w, h] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let slots = controls.slots.unwrap_or([NONE; SLOTS]);
        let pics = controls.slot_pics.unwrap_or([NONE; SLOTS]);
        let rects = [controls.cont.unwrap_or(NONE), patch, controls.swap.unwrap_or(NONE), swap_patch].into_iter().chain(slots).chain(pics);
        for v in rects.flat_map(|r| [r.0, r.1, r.2, r.3]) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for p in calm {
            out.extend_from_slice(&(p | 0xff00_0000).to_le_bytes());
        }
        let mut cut = |from: &[u32], r: Rect| {
            for y in r.1..r.1 + r.3 {
                for x in r.0..r.0 + r.2 {
                    out.extend_from_slice(&(from[(y as u32 * w + x as u32) as usize] | 0xff00_0000).to_le_bytes());
                }
            }
        };
        cut(with, patch);
        if let Some(s) = with_swap {
            cut(s, swap_patch);
        }
        out
    }

    /// The header from the start of a file being read (`r`): exactly the header's bytes are read, however large the
    /// format's header is, never the pixels after it. The player reads its deck's header through this
    /// (`LowerDeck::open`), so the reader and the writer (`encode`) can't disagree on the header's length.
    pub fn read_header(r: impl std::io::Read) -> Option<Header> {
        use std::io::Read;
        let mut head = Vec::with_capacity(HEADER_LEN);
        r.take(HEADER_LEN as u64).read_to_end(&mut head).ok()?;
        Picture::header(&head)
    }

    /// The file's header, or None for something that isn't one (an old or cut file).
    pub fn header(bytes: &[u8]) -> Option<Header> {
        if bytes.len() < HEADER_LEN || &bytes[..8] != MAGIC {
            return None;
        }
        let word = |i: usize| u32::from_le_bytes([bytes[8 + 4 * i], bytes[9 + 4 * i], bytes[10 + 4 * i], bytes[11 + 4 * i]]);
        let rect = |i: usize| (word(2 + 4 * i) as i32, word(3 + 4 * i) as i32, word(4 + 4 * i) as i32, word(5 + 4 * i) as i32);
        let (w, h) = (word(0), word(1));
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let rects: [Rect; RECTS] = std::array::from_fn(rect);
        let inside = |r: &Rect| r.0 >= 0 && r.1 >= 0 && r.2 >= 0 && r.3 >= 0 && r.0 + r.2 <= w as i32 && r.1 + r.3 <= h as i32;
        if !rects.iter().all(inside) {
            return None;
        }
        let some = |r: Rect| (r.2 > 0 && r.3 > 0).then_some(r);
        let four = |from: usize| {
            let r: [Rect; SLOTS] = std::array::from_fn(|i| rects[from + i]);
            r.iter().all(|r| r.2 > 0 && r.3 > 0).then_some(r)
        };
        let controls = Controls { cont: some(rects[0]), swap: some(rects[2]), slots: four(4), slot_pics: four(4 + SLOTS) };
        Some(Header { w, h, controls, patch: rects[1], swap_patch: rects[3] })
    }

    /// The whole file, or None when it is cut short or no picture.
    pub fn decode(bytes: &[u8]) -> Option<Picture> {
        let header = Picture::header(bytes)?;
        let n = (header.w * header.h) as usize;
        let (m, s) = (area(header.patch), area(header.swap_patch));
        if bytes.len() != HEADER_LEN + 4 * (n + m + s) {
            return None;
        }
        let px = |from: usize, count: usize| -> Vec<u32> {
            bytes[from..from + 4 * count].as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
        };
        Some(Picture { header, base: px(HEADER_LEN, n), patch: px(HEADER_LEN + 4 * n, m), swap_patch: px(HEADER_LEN + 4 * (n + m), s) })
    }

    /// The picture as the player shows it on one display: calm (`Shows::Deck`), with the controls
    /// (`Shows::DeckWithContinue`), and with Swap screens too where the DS game is split (`swap`).
    pub fn shown(&self, with_controls: bool, swap: bool) -> Vec<u32> {
        let mut out = self.base.clone();
        if with_controls {
            self.put(&mut out, self.header.patch, &self.patch);
            if swap {
                self.put(&mut out, self.header.swap_patch, &self.swap_patch);
            }
        }
        out
    }

    fn put(&self, out: &mut [u32], (px, py, pw, ph): Rect, pixels: &[u32]) {
        for y in 0..ph {
            let from = (y * pw) as usize;
            let to = ((py + y) as u32 * self.header.w + px as u32) as usize;
            out[to..to + pw as usize].copy_from_slice(&pixels[from..from + pw as usize]);
        }
    }
}

/// How dark a split DS game's screen goes under the paused deck's controls (0-255, `PlayerSecond.java`'s `DIM`).
pub const DIM: u32 = 0xb4;

/// What a slot shows on the paused deck when the player puts the slots in (`slot_lines`): empty (as painted), a save
/// without a picture (black), or a save's picture.
#[derive(Clone, Debug)]
pub enum SlotShows {
    Empty,
    Saved(Option<crate::image::Image>),
}

impl Picture {
    /// The lower display as the player draws it under the pause (`PlayerSecond.java`'s `Deck.onDraw`, the same rule):
    /// with the controls (`controls`), Swap screens over a split DS game; over a split DS game's screen (`under`, the
    /// display's pixels) that screen dimmed by `DIM` with only the controls over it, else the whole deck; and each slot
    /// that holds a save black with its picture in it, whole and centred.
    pub fn composed(&self, controls: bool, under: Option<&[u32]>, slots: &[SlotShows; SLOTS]) -> Vec<u32> {
        let n = (self.header.w * self.header.h) as usize;
        let mut out = match under.filter(|u| u.len() == n) {
            Some(u) => u.iter().map(|p| dimmed(*p)).collect(),
            None => self.base.clone(),
        };
        if !controls {
            return out;
        }
        self.put(&mut out, self.header.patch, &self.patch);
        if under.is_some() {
            self.put(&mut out, self.header.swap_patch, &self.swap_patch);
        }
        let Some(pics) = self.header.controls.slot_pics else { return out };
        let w = self.header.w as i32;
        for (at, shows) in pics.iter().zip(slots) {
            let SlotShows::Saved(pic) = shows else { continue };
            for y in at.1..at.1 + at.3 {
                out[(y * w + at.0) as usize..(y * w + at.0 + at.2) as usize].fill(0xff00_0000);
            }
            let Some(pic) = pic.as_ref().filter(|p| p.w > 0 && p.h > 0) else { continue };
            let s = (at.2 as f32 / pic.w as f32).min(at.3 as f32 / pic.h as f32);
            let (dw, dh) = ((pic.w as f32 * s).round() as i32, (pic.h as f32 * s).round() as i32);
            let fitted = pic.resized(dw, dh);
            let (x0, y0) = (at.0 + (at.2 - dw) / 2, at.1 + (at.3 - dh) / 2);
            for y in 0..dh {
                for x in 0..dw {
                    out[((y0 + y) * w + x0 + x) as usize] = fitted.px[(y * dw + x) as usize] | 0xff00_0000;
                }
            }
        }
        out
    }
}

/// A pixel of the split DS screen under the paused deck, dimmed by `DIM`.
fn dimmed(p: u32) -> u32 {
    let ch = |s: u32| ((p >> s & 0xff) * (255 - DIM) / 255) << s;
    0xff00_0000 | ch(16) | ch(8) | ch(0)
}

fn area(r: Rect) -> usize {
    (r.2.max(0) * r.3.max(0)) as usize
}

/// The smallest rectangle holding every pixel where `a` and `b` differ (0, 0, 0, 0 when none does).
fn differ(w: u32, h: u32, a: &[u32], b: &[u32]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (w as i32, h as i32, -1, -1);
    for y in 0..h as i32 {
        let row = (y as u32 * w) as usize;
        let (ra, rb) = (&a[row..row + w as usize], &b[row..row + w as usize]);
        if ra == rb {
            continue;
        }
        let first = ra.iter().zip(rb).position(|(p, q)| p != q).unwrap_or(0) as i32;
        let last = ra.iter().zip(rb).rposition(|(p, q)| p != q).unwrap_or(0) as i32;
        x0 = x0.min(first);
        x1 = x1.max(last);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    if x1 < 0 { NONE } else { (x0, y0, x1 - x0 + 1, y1 - y0 + 1) }
}

/// What a finger lifted on the paused deck hit (`LowerDeck::tap_at`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    Continue,
    /// The slot (0-3): the player loads it when it holds a save, else saves into it.
    Slot(usize),
    /// Swap screens: the split DS game's two screens change displays.
    Swap,
}

/// What a tap on a slot card does (`Tap::Slot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotAction {
    /// The slot holds a save: it is loaded, as the menu's Load on that slot.
    Load,
    /// The slot is empty: the game is saved there, as the menu's Save on that slot. A slot that holds a save is never
    /// written over by a tap (the menu's Save does that, on purpose).
    Save,
}

/// What a tap on slot `i` does with the game's slots as they are now (`filled`); None for a slot the game hasn't.
pub fn slot_action(filled: &[bool], i: usize) -> Option<SlotAction> {
    filled.get(i).map(|f| if *f { SlotAction::Load } else { SlotAction::Save })
}

/// The JNI answer to a tap (`nativeLowerTap`): what the player did.
pub mod tapped {
    pub const NOTHING: i32 = 0;
    /// Continue: the game goes on.
    pub const CONTINUED: i32 = 1;
    /// A slot was loaded or saved into (the game goes on when it worked, as after the menu's Load and Save).
    pub const SLOT: i32 = 2;
    /// The DS screens swapped displays.
    pub const SWAPPED: i32 = 3;
}

/// The player's lower display through one game: the mode the view chose, the picture's header, what Java shows, and the
/// slots as Java last got them.
#[derive(Clone, Debug)]
pub struct LowerDeck {
    mode: Mode,
    picture: Option<Header>,
    shown: Option<Shows>,
    slots_told: Option<u64>,
}

impl LowerDeck {
    /// For a game started in `mode`, with the view's paused deck (`picture`: the header of the file, None when it could
    /// not be read: then black under the pause as well).
    pub fn new(mode: Mode, picture: Option<Header>) -> LowerDeck {
        LowerDeck { mode, picture, shown: None, slots_told: None }
    }

    /// For a game the player starts with the launch's `mode` (`Mode::name`) and the path of the view's paused deck
    /// (`PICTURE`): its header read from the file (`Picture::read_header`), black under the pause when it can't be.
    /// None for a mode that is none of ours.
    pub fn open(mode: &str, picture: &std::path::Path) -> Option<LowerDeck> {
        let mode = Mode::parse(mode)?;
        let header = (mode == Mode::PauseDeck && !picture.as_os_str().is_empty())
            .then(|| std::fs::File::open(picture).ok().and_then(Picture::read_header))
            .flatten();
        Some(LowerDeck::new(mode, header))
    }

    /// The paused deck was wanted but its file couldn't be read: black under the pause as well.
    pub fn missing_picture(&self) -> bool {
        self.mode == Mode::PauseDeck && self.picture.is_none()
    }

    /// What the lower display shows now (as last told).
    pub fn shows(&self) -> Shows {
        self.shown.unwrap_or(Shows::Black)
    }

    /// After a frame: what the display shows now, when that changed since the last answer (Java is told only then).
    pub fn update(&mut self, paused: bool, main_page: bool) -> Option<Shows> {
        let now = shows(self.mode, self.picture.is_some(), paused, main_page);
        (self.shown != Some(now)).then(|| {
            self.shown = Some(now);
            now
        })
    }

    /// After a frame: the code Java gets (`Shows::code`, with `SLOTS_CHANGED` when the slots it shows are not as they
    /// are now: `slots` is their fingerprint, `slot_fingerprint`), or -1 when nothing changed. The slots are only looked
    /// at while the controls show.
    pub fn state(&mut self, paused: bool, main_page: bool, slots: impl FnOnce() -> u64) -> i32 {
        let changed = self.update(paused, main_page);
        let now = self.shown.unwrap_or(Shows::Black);
        let slots_new = now == Shows::DeckWithContinue && self.picture.is_some_and(|h| h.controls.slots.is_some()) && {
            let print = slots();
            let new = self.slots_told != Some(print);
            self.slots_told = Some(print);
            new
        };
        match (changed, slots_new) {
            (None, false) => -1,
            _ => now.code() | if slots_new { SLOTS_CHANGED } else { 0 },
        }
    }

    /// A finger lifted at (`fx`, `fy`), fractions of the shown picture: true when that is Continue.
    pub fn continue_at(&self, fx: f32, fy: f32) -> bool {
        self.tap_at(fx, fy, false) == Some(Tap::Continue)
    }

    /// What a finger lifted at (`fx`, `fy`) (fractions of the shown picture) hit, while the controls show: Continue, a
    /// slot, or Swap screens where it shows (`swap`: the DS game is split). A thumb is wider than an edge, so a little
    /// around each counts (Continue a fortieth of the picture's height, the smaller ones an eightieth); where two are
    /// near, the one the finger is closer to.
    pub fn tap_at(&self, fx: f32, fy: f32, swap: bool) -> Option<Tap> {
        let (Some(Shows::DeckWithContinue), Some(h)) = (self.shown, self.picture) else { return None };
        if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
            return None;
        }
        let (px, py) = (fx * h.w as f32, fy * h.h as f32);
        let c = h.controls;
        let mut targets: Vec<(Tap, Rect, f32)> = Vec::new();
        if let Some(r) = c.cont {
            targets.push((Tap::Continue, r, h.h as f32 / 40.0));
        }
        if let Some(r) = c.swap.filter(|_| swap) {
            targets.push((Tap::Swap, r, h.h as f32 / 80.0));
        }
        for (i, r) in c.slots.into_iter().flatten().enumerate() {
            targets.push((Tap::Slot(i), r, h.h as f32 / 80.0));
        }
        let off = |r: Rect| {
            let dx = (r.0 as f32 - px).max(px - (r.0 + r.2) as f32).max(0.0);
            let dy = (r.1 as f32 - py).max(py - (r.1 + r.3) as f32).max(0.0);
            dx.max(dy)
        };
        targets.into_iter().filter(|(_, r, slack)| off(*r) <= *slack).min_by(|a, b| off(a.1).total_cmp(&off(b.1))).map(|(t, _, _)| t)
    }
}

/// The slots' fingerprint for `LowerDeck::state`: which of the first four hold a save, when each was written and when
/// its picture was (a picture that comes after its save changes what the slot shows).
pub fn slot_fingerprint(base: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for i in 0..SLOTS {
        crate::slots::saved_at(base, i).hash(&mut h);
        let pic = crate::slots::preview_path(&crate::slots::state_path(base, i));
        std::fs::metadata(pic).and_then(|m| m.modified()).ok().hash(&mut h);
    }
    h.finish()
}

/// The slots for the paused deck: a line each for the first four, the path of its saved picture
/// (`slots::preview_path`) when it holds a save that has one of its own, else empty; a slot that holds a save without
/// its picture says "-".
pub fn slot_lines(base: &std::path::Path) -> String {
    (0..SLOTS)
        .map(|i| {
            let state = crate::slots::state_path(base, i);
            if !state.is_file() {
                String::new()
            } else {
                crate::slots::own_preview(&state).map_or_else(|| "-".into(), |p| p.to_string_lossy().into_owned())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// What Java gets for the slots (`nativeLowerSlots`): the slots' fingerprint (`slot_fingerprint`, unsigned decimal),
/// then `slot_lines`. Java shows the four as one snapshot and hands the fingerprint back with a tap on a slot
/// (`slot_tap`), so a tap acts on the slots it saw.
pub fn slot_snapshot(base: &std::path::Path) -> String {
    format!("{}\n{}", slot_fingerprint(base), slot_lines(base))
}

/// What a tap on slot `i` does, the slots shown when it was tapped having the fingerprint `shown`: None when the slots
/// changed since (Java shows them anew first: a slot that looked filled may be empty now, and a tap meant to load must
/// never save), or for a slot the deck hasn't; else `slot_action` on the slots as they are.
pub fn slot_tap(base: &std::path::Path, shown: u64, i: usize) -> Option<SlotAction> {
    if i >= SLOTS || slot_fingerprint(base) != shown {
        return None;
    }
    slot_action(&crate::slots::filled(base), i)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 40x30 "deck": grey; with its controls a 10x6 Continue card at (26, 4) and four 6x6 slots in a row at y 20,
    /// their pictures 4x4 inside; with Swap a 6x4 button at (2, 4).
    fn pictures() -> (Vec<u32>, Vec<u32>, Vec<u32>, Controls) {
        let (w, h) = (40u32, 30u32);
        let calm = vec![0x303030; (w * h) as usize];
        let mut with = calm.clone();
        let paint = |px: &mut Vec<u32>, r: Rect, c: u32| {
            for y in r.1..r.1 + r.3 {
                for x in r.0..r.0 + r.2 {
                    px[(y * w as i32 + x) as usize] = c;
                }
            }
        };
        let cont = (26, 4, 10, 6);
        let slots: [Rect; SLOTS] = std::array::from_fn(|i| (4 + 8 * i as i32, 20, 6, 6));
        let pics = slots.map(|r| (r.0 + 1, r.1 + 1, 4, 4));
        paint(&mut with, cont, 0xf0c040);
        for r in slots {
            paint(&mut with, r, 0x605040);
        }
        let swap = (2, 4, 6, 4);
        let mut with_swap = with.clone();
        paint(&mut with_swap, swap, 0x80a0c0);
        (calm, with, with_swap, Controls { cont: Some(cont), swap: Some(swap), slots: Some(slots), slot_pics: Some(pics) })
    }

    fn deck(swap: bool) -> LowerDeck {
        let (a, b, c, controls) = pictures();
        LowerDeck::new(Mode::PauseDeck, Picture::header(&Picture::encode(40, 30, &a, &b, swap.then_some(&c[..]), controls)))
    }

    #[test]
    fn playing_is_black_and_the_pause_shows_the_deck_with_continue_on_its_main_page() {
        let mut lower = deck(false);
        // The game starts: black, told once.
        assert_eq!(lower.update(false, true), Some(Shows::Black));
        assert_eq!(lower.update(false, true), None, "nothing new while playing on");
        // HOME: the menu's main page.
        assert_eq!(lower.update(true, true), Some(Shows::DeckWithContinue));
        // Options: the controls go, the deck stays.
        assert_eq!(lower.update(true, false), Some(Shows::Deck));
        assert!(!lower.continue_at(0.75, 0.23), "no controls shown, no Continue");
        // Back on the main page, then on with the game.
        assert_eq!(lower.update(true, true), Some(Shows::DeckWithContinue));
        assert_eq!(lower.update(false, true), Some(Shows::Black));
    }

    #[test]
    fn lower_screen_off_or_a_lost_picture_stays_black_under_the_pause_too() {
        let mut off = LowerDeck::new(Mode::Dark, None);
        assert_eq!(off.update(false, true), Some(Shows::Black));
        assert_eq!(off.update(true, true), None);
        let (a, b, _, controls) = pictures();
        let mut dark = LowerDeck::new(Mode::Dark, Picture::header(&Picture::encode(40, 30, &a, &b, None, controls)));
        dark.update(true, true);
        assert_eq!(dark.tap_at(0.77, 0.23, true), None);
        // The view's file couldn't be read: no half deck, black.
        let mut lost = LowerDeck::new(Mode::PauseDeck, Picture::header(b"PUILOW02 cut"));
        assert_eq!(lost.update(true, true), Some(Shows::Black));
        // The first deck's file (one pill, no slots) from an older view: not read as this one.
        let mut old = b"PUILOW01".to_vec();
        old.extend_from_slice(&[0; 400]);
        assert_eq!(Picture::header(&old), None);
    }

    /// Every control the deck paints answers a tap, and only where it is painted: Continue, each of the four slots, and
    /// Swap screens only while the DS game is split (it is not painted otherwise).
    #[test]
    fn a_tap_hits_continue_each_slot_or_swap_and_nowhere_else() {
        let mut lower = deck(true);
        lower.update(false, true);
        assert_eq!(lower.tap_at(31.0 / 40.0, 7.0 / 30.0, true), None, "playing: nothing is there");
        lower.update(true, true);
        // Continue: x 26..36 of 40, y 4..10 of 30.
        assert_eq!(lower.tap_at(31.0 / 40.0, 7.0 / 30.0, true), Some(Tap::Continue));
        assert!(lower.continue_at(31.0 / 40.0, 7.0 / 30.0));
        assert_eq!(lower.tap_at(25.6 / 40.0, 3.5 / 30.0, true), Some(Tap::Continue), "a thumb just off its corner");
        for i in 0..SLOTS {
            let x = 4.0 + 8.0 * i as f32 + 3.0;
            assert_eq!(lower.tap_at(x / 40.0, 23.0 / 30.0, true), Some(Tap::Slot(i)), "slot {}", i + 1);
        }
        assert_eq!(lower.tap_at(11.0 / 40.0, 23.0 / 30.0, true), None, "between two slots");
        assert_eq!(lower.tap_at(5.0 / 40.0, 6.0 / 30.0, true), Some(Tap::Swap));
        assert_eq!(lower.tap_at(5.0 / 40.0, 6.0 / 30.0, false), None, "no split: no Swap screens");
        assert_eq!(lower.tap_at(20.0 / 40.0, 14.0 / 30.0, true), None, "the console above the slots");
        assert_eq!(lower.tap_at(1.3, 0.23, true), None, "outside the picture");
        // A page of the menu other than its main one: nothing answers.
        lower.update(true, false);
        assert_eq!(lower.tap_at(7.0 / 40.0, 23.0 / 30.0, true), None);
    }

    #[test]
    fn the_file_gives_back_every_picture_the_view_painted() {
        let (a, b, c, controls) = pictures();
        let bytes = Picture::encode(40, 30, &a, &b, Some(&c), controls);
        let p = Picture::decode(&bytes).expect("its own file");
        assert_eq!(p.header.controls, controls);
        assert_eq!(p.header.pill(), controls.cont);
        let opaque = |v: &[u32]| v.iter().map(|p| p | 0xff00_0000).collect::<Vec<_>>();
        assert_eq!(p.shown(false, false), opaque(&a));
        assert_eq!(p.shown(true, false), opaque(&b));
        assert_eq!(p.shown(true, true), opaque(&c));
        // Only the controls' pixels are kept twice, and Swap's once more.
        assert_eq!(p.header.patch, (4, 4, 32, 22));
        assert_eq!(p.header.swap_patch, (2, 4, 6, 4));
        assert!(bytes.len() < 4 * 40 * 30 + 4 * (32 * 22 + 6 * 4) + 300);
        // Without Swap (no DS game): no patch, no button.
        let plain = Picture::decode(&Picture::encode(40, 30, &a, &b, None, controls)).unwrap();
        assert_eq!((plain.header.swap_patch, plain.header.controls.swap), ((0, 0, 0, 0), None));
        // Cut short, another file, a broken size: nothing.
        assert_eq!(Picture::decode(&bytes[..bytes.len() - 4]), None);
        assert_eq!(Picture::decode(b"not a deck at all, but long enough to have a header......"), None);
        let mut huge = bytes.clone();
        huge[8..12].copy_from_slice(&100_000u32.to_le_bytes());
        assert_eq!(Picture::header(&huge), None);
    }

    /// Java is told about the slots when the controls come up and again only when a slot changed (a save from the menu
    /// above), never while playing.
    #[test]
    fn the_slots_are_told_when_the_controls_show_and_when_they_change() {
        let mut lower = deck(false);
        let mut asked = 0;
        assert_eq!(lower.state(false, true, || { asked += 1; 1 }), Shows::Black.code());
        assert_eq!(asked, 0, "playing: the slots aren't looked at");
        assert_eq!(lower.state(true, true, || 1), Shows::DeckWithContinue.code() | SLOTS_CHANGED);
        assert_eq!(lower.state(true, true, || 1), -1, "nothing new");
        assert_eq!(lower.state(true, true, || 2), Shows::DeckWithContinue.code() | SLOTS_CHANGED, "a slot was saved");
        assert_eq!(lower.state(true, false, || 3), Shows::Deck.code(), "another page: the slots don't show");
    }

    #[test]
    fn the_slots_lines_name_each_saved_picture_and_leave_empty_slots_empty() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Game");
        std::fs::write(crate::slots::state_path(&base, 0), b"state").unwrap();
        std::fs::write(crate::slots::preview_path(&crate::slots::state_path(&base, 0)), b"png").unwrap();
        std::fs::write(crate::slots::state_path(&base, 2), b"state").unwrap();
        let lines: Vec<String> = slot_lines(&base).split('\n').map(str::to_string).collect();
        assert_eq!(lines.len(), SLOTS);
        assert!(lines[0].ends_with(".png"), "{lines:?}");
        assert_eq!((lines[1].as_str(), lines[2].as_str(), lines[3].as_str()), ("", "-", ""));
        let before = slot_fingerprint(&base);
        std::fs::write(crate::slots::state_path(&base, 1), b"state").unwrap();
        assert_ne!(slot_fingerprint(&base), before, "a new save changes the fingerprint");
    }

    /// Over a split DS game the player shows that game's screen dimmed and only the controls over it (the calm deck's
    /// console would hide where the game stands); a slot that holds a save shows its picture, black around it, an empty
    /// one stays as painted.
    #[test]
    fn over_a_split_ds_game_the_controls_lie_on_its_dimmed_screen_with_the_slots_pictures() {
        let (a, b, c, controls) = pictures();
        let p = Picture::decode(&Picture::encode(40, 30, &a, &b, Some(&c), controls)).unwrap();
        let under = vec![0xff_ff_ff_ffu32; 40 * 30];
        let pic = crate::image::Image { w: 2, h: 2, px: vec![0x00ff00; 4] };
        let slots = [SlotShows::Saved(Some(pic)), SlotShows::Empty, SlotShows::Saved(None), SlotShows::Empty];
        let shown = p.composed(true, Some(&under), &slots);
        let at = |x: usize, y: usize| shown[y * 40 + x] & 0xffffff;
        let dim = 0xff * (255 - DIM) / 255;
        // Outside the controls' patch (in the deck: around the controls' window).
        assert_eq!(at(38, 14), dim << 16 | dim << 8 | dim, "the DS screen, dimmed, where the console was");
        assert_eq!(at(20, 1), dim << 16 | dim << 8 | dim, "the DS screen, dimmed, above the controls");
        assert_eq!(at(30, 6), 0xf0c040, "Continue over it");
        assert_eq!(at(4, 6), 0x80a0c0, "Swap screens over it");
        assert_eq!(at(7, 23), 0x00ff00, "slot 1's picture, fitted into its place");
        assert_eq!(at(15, 23), 0x605040, "slot 2 empty, as painted");
        assert_eq!(at(23, 23), 0x000000, "slot 3 holds a save without a picture: black");
        // One screen: the whole deck, no Swap screens; calm: no controls, no pictures.
        let one = p.composed(true, None, &slots);
        assert_eq!(one[6 * 40 + 4] & 0xffffff, 0x303030);
        assert_eq!(one[14 * 40 + 20] & 0xffffff, 0x303030);
        assert_eq!(p.composed(false, None, &slots), p.shown(false, false));
    }

    /// A tap on a slot that holds a save loads it and never writes over it; an empty one saves there.
    #[test]
    fn a_tapped_slot_loads_its_save_or_saves_into_it_when_empty() {
        let filled = [true, false, true, false, false, false, false, false];
        assert_eq!(slot_action(&filled, 0), Some(SlotAction::Load));
        assert_eq!(slot_action(&filled, 1), Some(SlotAction::Save));
        assert_eq!(slot_action(&filled, 2), Some(SlotAction::Load));
        assert_eq!(slot_action(&filled, 8), None);
        assert_eq!(slot_action(&[], 0), None);
    }

    /// The deck as the view writes it for a real lower panel (the Duo's 1280x960, a DS game's with Swap screens), read
    /// back by the player as its JNI entry does (`LowerDeck::open` on the file): the header is the whole format's, so
    /// under the pause the controls show and every one of them answers a tap. A reader that took fewer bytes than the
    /// header (64 of PUILOW02's 208) saw no deck: black under the pause, no Continue, no slots, no Swap.
    #[test]
    fn the_player_reads_the_deck_the_view_wrote_and_its_controls_answer() {
        let (w, h) = (1280u32, 960u32);
        let calm = vec![0x303030u32; (w * h) as usize];
        let paint = |from: &[u32], r: Rect, c: u32| {
            let mut px = from.to_vec();
            for y in r.1..r.1 + r.3 {
                px[(y * w as i32 + r.0) as usize..(y * w as i32 + r.0 + r.2) as usize].fill(c);
            }
            px
        };
        let cont = (160, 520, 960, 160);
        let slots: [Rect; SLOTS] = std::array::from_fn(|i| (160 + 250 * i as i32, 720, 210, 200));
        let swap = (40, 40, 200, 120);
        let mut with = paint(&calm, cont, 0xf0c040);
        for r in slots {
            with = paint(&with, r, 0x605040);
        }
        let with_swap = paint(&with, swap, 0x80a0c0);
        let controls = Controls { cont: Some(cont), swap: Some(swap), slots: Some(slots), slot_pics: Some(slots.map(|r| (r.0 + 5, r.1 + 5, 200, 150))) };
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(PICTURE);
        std::fs::write(&file, Picture::encode(w, h, &calm, &with, Some(&with_swap), controls)).unwrap();
        assert!(HEADER_LEN > 64, "the format's header is longer than the first deck's");

        let mut lower = LowerDeck::open(Mode::PauseDeck.name(), &file).expect("our mode");
        assert_eq!(lower.state(false, true, || 0), Shows::Black.code(), "black while playing");
        assert_eq!(lower.state(true, true, || 0), Shows::DeckWithContinue.code() | SLOTS_CHANGED, "the deck and its controls under the pause");
        let centre = |r: Rect| ((r.0 as f32 + r.2 as f32 / 2.0) / w as f32, (r.1 as f32 + r.3 as f32 / 2.0) / h as f32);
        let (x, y) = centre(cont);
        assert_eq!(lower.tap_at(x, y, true), Some(Tap::Continue));
        for (i, r) in slots.into_iter().enumerate() {
            let (x, y) = centre(r);
            assert_eq!(lower.tap_at(x, y, true), Some(Tap::Slot(i)), "slot {}", i + 1);
        }
        let (x, y) = centre(swap);
        assert_eq!(lower.tap_at(x, y, true), Some(Tap::Swap));

        // A file that isn't there, or the first deck's format: black under the pause, nothing answers.
        let mut gone = LowerDeck::open("deck", &dir.path().join("none")).unwrap();
        assert_eq!(gone.state(true, true, || 0), Shows::Black.code());
        assert_eq!(gone.tap_at(x, y, true), None);
        assert!(LowerDeck::open("other", &file).is_none());
        // Lower screen Off reads nothing: black all game.
        let mut off = LowerDeck::open("dark", &file).unwrap();
        assert_eq!(off.state(true, true, || 0), Shows::Black.code());
    }

    /// Java shows the slots as one snapshot with their fingerprint and hands it back with a tap: a tap on slots that
    /// changed since does nothing (Java is told the new ones), so a slot that looked filled and was emptied never takes a
    /// save meant as a load; on the slots as shown a filled one loads, an empty one saves. A picture an earlier save left
    /// behind (the new save's couldn't be written) is not shown as the new save's.
    #[test]
    fn a_slot_tap_acts_only_on_the_slots_it_saw_and_old_pictures_are_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Game");
        let state = crate::slots::state_path(&base, 0);
        let pic = crate::slots::preview_path(&state);
        let at = |secs: u64| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000 + secs);
        let touch = |p: &std::path::Path, when| std::fs::File::options().write(true).open(p).unwrap().set_modified(when).unwrap();
        std::fs::write(&state, b"state").unwrap();
        std::fs::write(&pic, b"png").unwrap();
        touch(&state, at(0));
        touch(&pic, at(0));
        let snapshot = slot_snapshot(&base);
        let mut lines = snapshot.split('\n');
        let shown: u64 = lines.next().unwrap().parse().expect("the fingerprint first");
        let lines: Vec<&str> = lines.collect();
        assert_eq!(lines.len(), SLOTS);
        assert!(lines[0].ends_with(".png"), "its own picture: {lines:?}");
        assert_eq!(slot_tap(&base, shown, 0), Some(SlotAction::Load));
        assert_eq!(slot_tap(&base, shown, 1), Some(SlotAction::Save));
        assert_eq!(slot_tap(&base, shown, SLOTS), None);
        // The save goes (another process, a delete) after Java showed it filled: the tap meant to load does nothing.
        std::fs::remove_file(&state).unwrap();
        assert_eq!(slot_tap(&base, shown, 0), None, "slots changed since shown: no save into a slot shown filled");
        let now: u64 = slot_snapshot(&base).split('\n').next().unwrap().parse().unwrap();
        assert_eq!(slot_tap(&base, now, 0), Some(SlotAction::Save), "shown anew as empty: a tap saves");
        // A new save whose picture wasn't written: the old picture is not this save's.
        std::fs::write(&state, b"state 2").unwrap();
        touch(&state, at(60));
        assert_eq!(slot_lines(&base).split('\n').next(), Some("-"));
        // Its picture written after it: shown, and the fingerprint tells Java.
        let before = slot_fingerprint(&base);
        touch(&pic, at(61));
        assert!(slot_lines(&base).split('\n').next().unwrap().ends_with(".png"));
        assert_ne!(slot_fingerprint(&base), before, "a picture that comes after its save is news for the deck");
    }

    #[test]
    fn modes_go_through_the_launch_by_name() {
        for m in [Mode::Dark, Mode::PauseDeck] {
            assert_eq!(Mode::parse(m.name()), Some(m));
        }
        assert_eq!(Mode::parse(""), None);
    }
}
