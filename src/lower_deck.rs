//! Our player's lower display on a dual-screen Android handheld (docs/ANDROID-DUAL-SCREEN.md, "In a game"): what it shows
//! while a game of ours runs on the upper one, as the RG DS Plus's lower screen does under pocket-core.
//!
//! - Playing: black. On the OLED panels of these handhelds black pixels are off: nothing to look at, nothing to wear in,
//!   no light from a launcher Android would put there otherwise. A DS game split over two displays shows its other
//!   screen there instead (`ds_dual`).
//! - The pause menu open above: for a single-screen game the lower screen stays calm without flashing a redundant
//!   second pause menu. `Console desk` (`Shows::PlayDeck`) keeps the dark companion deck softly dimmed and tap-locked;
//!   `Manual & notes` (`Shows::PlayManual`) keeps the open manual/notes calmly readable; `Off` (`Mode::PauseDeck`) and
//!   `Dark` (`Mode::Dark`) stay pure OLED black (`Shows::Black`). Over a split DS game (`ds_split`), the lower DS
//!   screen dims with the dark controls (`Controls`: Continue, the first four save slots, Swap screens) from the paused
//!   deck the handheld view painted when the game started (`Picture`, always in the active theme's dark palette).
//! - Settings › Screen & sound › Lower screen Off: black the whole game.
//! - Settings › Screen & sound › While playing (`LowerPlayMode`, a one-screen game only): Off keeps the panel black while
//!   playing and while paused; Console desk keeps the companion deck lit while playing and softly dimmed while paused
//!   (`Shows::PlayDeck`); Manual & notes shows the game's manual, box back, note, controls, description and achievements
//!   there (`Shows::PlayManual`, the reading handed over with the start: `Reading`), and keeps it readable while paused.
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
    /// The calm deck while playing (While playing: Console desk), the paused deck under the pause menu.
    PlayDeck,
    /// The game's manual and notes while playing (While playing: Manual & notes), the paused deck under the pause menu.
    PlayManual,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Dark, Mode::PauseDeck, Mode::PlayDeck, Mode::PlayManual];

    /// The name in the player's launch (`lowerMode`).
    pub fn name(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::PauseDeck => "deck",
            Mode::PlayDeck => "play_deck",
            Mode::PlayManual => "play_manual",
        }
    }

    pub fn parse(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == name)
    }

    /// The paused deck shows under the pause menu (every mode but Lower screen Off): the view paints its file.
    pub fn has_deck(self) -> bool {
        self != Mode::Dark
    }

    /// Whether a launch actually renders a `PUILOW04` deck picture on the lower display: single-screen games with
    /// `Mode::PauseDeck` always stay pure OLED black (`shows` returns `Shows::Black`), so painting and writing
    /// a 17 MiB deck file can be skipped completely.
    pub fn needs_picture(self, dual_screen_game: bool) -> bool {
        match self {
            Mode::Dark => false,
            Mode::PauseDeck => dual_screen_game,
            Mode::PlayDeck | Mode::PlayManual => true,
        }
    }
}

/// Settings › Screen & sound › While playing: what a built-in lower panel shows while a one-screen game of our player
/// runs (`second_display::other_panel_mode`). Off unless chosen: settings.json keeps only the other two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LowerPlayMode {
    /// Black while playing: OLED pixels off.
    #[default]
    #[serde(rename = "off")]
    Off,
    /// The calm console desk, dimmed, while playing.
    #[serde(rename = "desk")]
    ConsoleDesk,
    /// The game's manual, box back, note, controls and more while playing.
    #[serde(rename = "manual")]
    ManualNotes,
}

impl LowerPlayMode {
    pub const ALL: [LowerPlayMode; 3] = [LowerPlayMode::Off, LowerPlayMode::ConsoleDesk, LowerPlayMode::ManualNotes];

    pub fn is_off(&self) -> bool {
        *self == LowerPlayMode::Off
    }

    /// The row's value (translated where it is painted).
    pub fn label(self) -> &'static str {
        match self {
            LowerPlayMode::Off => "Off",
            LowerPlayMode::ConsoleDesk => "Console desk",
            LowerPlayMode::ManualNotes => "Manual & notes",
        }
    }

    /// The next value (A or Right forward, Left backward), round.
    pub fn step(self, forward: bool) -> LowerPlayMode {
        let i = LowerPlayMode::ALL.iter().position(|m| *m == self).unwrap_or(0);
        let n = LowerPlayMode::ALL.len();
        LowerPlayMode::ALL[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }

    /// The player's mode for a one-screen game with Lower screen on.
    pub fn mode(self) -> Mode {
        match self {
            LowerPlayMode::Off => Mode::PauseDeck,
            LowerPlayMode::ConsoleDesk => Mode::PlayDeck,
            LowerPlayMode::ManualNotes => Mode::PlayManual,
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
    /// While playing (Console desk): the calm deck, dimmed, no controls. A tap there never pauses, saves or loads.
    PlayDeck,
    /// While playing (Manual & notes): the game's reading (`Reading`); Java shows the calm deck when there is none. A
    /// tap there never pauses, saves or loads.
    PlayManual,
}

impl Shows {
    pub fn code(self) -> i32 {
        match self {
            Shows::Black => 0,
            Shows::Deck => 1,
            Shows::DeckWithContinue => 2,
            Shows::PlayDeck => 3,
            Shows::PlayManual => 4,
        }
    }

    /// The game runs while this shows (no pause menu above).
    pub fn while_playing(self) -> bool {
        matches!(self, Shows::Black | Shows::PlayDeck | Shows::PlayManual)
    }
}

/// `LowerDeck::state`'s bit for "the slots changed since the player last told Java about them": Java asks for them again
/// (`slot_lines`) and puts their pictures in.
pub const SLOTS_CHANGED: i32 = 0x10;
/// `LowerDeck::state`'s bit for "the pause menu is open above": Java softly dims and tap-locks the companion deck while
/// keeping it visible (never flashing a redundant second pause menu) and leaves Manual & notes calmly readable.
pub const PAUSED: i32 = 0x40;

/// What the lower display shows: `paused` the pause menu is open above, `main_page` it shows its first page (where
/// Continue is), `picture` the view's paused deck could be read, `ds_split` a DS/3DS/GBA-DS game is split over both
/// displays.
/// Single-screen games never replace the lower screen with a redundant second pause menu: `PlayDeck` stays on
/// `Shows::PlayDeck` (dimmed and tap-locked while paused), `PlayManual` stays on `Shows::PlayManual` (readable), and
/// `PauseDeck` / `Dark` stay pure OLED black (`Shows::Black`). Split DS games keep the dark dimmed Continue/Swap overlay
/// over their lower DS screen under pause.
pub fn shows(mode: Mode, picture: bool, paused: bool, main_page: bool, ds_split: bool) -> Shows {
    match mode {
        Mode::Dark => Shows::Black,
        _ if ds_split => {
            if !paused || !picture {
                Shows::Black
            } else if main_page {
                Shows::DeckWithContinue
            } else {
                Shows::Deck
            }
        }
        Mode::PauseDeck => Shows::Black,
        Mode::PlayDeck if picture => Shows::PlayDeck,
        Mode::PlayDeck => Shows::Black,
        Mode::PlayManual => Shows::PlayManual,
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
    /// The slot cards, for a tap, and inside each the place of its saved picture and its filled-slot label patch.
    pub slots: Option<[Rect; SLOTS]>,
    pub slot_pics: Option<[Rect; SLOTS]>,
    /// Where each slot card's label switches from "Slot N" (empty) to "Load · N" (filled).
    pub slot_labels: Option<[Rect; SLOTS]>,
}

/// The start of the file: its size, where the controls are, and the patches (`Picture::encode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub w: u32,
    pub h: u32,
    pub controls: Controls,
    /// Where the picture with the controls differs from the calm one: only these pixels are kept twice.
    pub patch: Rect,
    /// Where Swap screens is painted over the picture with the controls (0, 0, 0, 0: none).
    pub swap_patch: Rect,
    /// The companion's desk while playing (`desk_size`): (0, 0, its width, its height), (0, 0, 0, 0) for none.
    pub desk: Rect,
}

impl Header {
    /// The Continue card (the old name: it was a pill on the strip).
    pub fn pill(&self) -> Option<Rect> {
        self.controls.cont
    }
}

const MAGIC: &[u8; 8] = b"PUILOW04";
/// The magic, the size, then seventeen rectangles: Continue, the patch, Swap, its patch, the four slots, their pictures,
/// their filled-slot label patches, and the desk.
const RECTS: usize = 4 + 3 * SLOTS + 1;
const HEADER_LEN: usize = 8 + 4 * 2 + 4 * 4 * RECTS;
/// No real panel is larger: a larger number is a broken file, not a picture to make room for.
const MAX_SIDE: u32 = 4096;
const NONE: Rect = (0, 0, 0, 0);

/// Share of the lower display's height the companion's desk picture takes while playing; the tiles under it take the
/// rest (`LowerManualPager.DESK_PICTURE` in the Android app).
pub const DESK_SHARE: f32 = 0.72;

/// The size the companion's desk is painted at for a lower display of `w` x `h`: the whole width, its share of the
/// height (`DESK_SHARE`), so the picture fills its place without bars.
pub fn desk_size(w: u32, h: u32) -> (u32, u32) {
    (w, ((h as f32 * DESK_SHARE).round() as u32).clamp(1, h.max(1)))
}

/// The paused deck as the view painted it: `base` the calm deck (the menu's other pages), `patch` the pixels of
/// `Header::patch` with the controls, `swap_patch` those of `Header::swap_patch` with Swap screens too, and
/// `filled_patches` each slot's footer patch showing its filled-slot action label. Pixels are 0xAARRGGBB, opaque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub header: Header,
    pub base: Vec<u32>,
    pub patch: Vec<u32>,
    pub swap_patch: Vec<u32>,
    pub filled_patches: [Vec<u32>; SLOTS],
    /// The companion's desk while playing (`Header::desk`), empty without.
    pub desk: Vec<u32>,
}

impl Picture {
    /// The file from the deck painted at `w` x `h` calm (`calm`), with its controls (`with`), for a DS game with Swap
    /// screens as well (`with_swap`), and with filled-slot labels (`with_filled`), the controls at `controls`.
    /// Little-endian numbers, then `calm`, then the patches (`PlayerSecond.java` reads it the same way).
    pub fn encode(
        w: u32,
        h: u32,
        calm: &[u32],
        with: &[u32],
        with_swap: Option<&[u32]>,
        with_filled: Option<&[u32]>,
        controls: Controls,
    ) -> Vec<u8> {
        Picture::encode_with_desk(w, h, calm, with, with_swap, with_filled, controls, None)
    }

    /// [`Picture::encode`] with the companion's desk while playing (`desk`: its width, height and pixels, at most
    /// `w` x `h`, `desk_size`), kept whole after the patches: the playing desk is its own picture (the table at rest,
    /// no card), never the paused deck's calm one.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_with_desk(
        w: u32,
        h: u32,
        calm: &[u32],
        with: &[u32],
        with_swap: Option<&[u32]>,
        with_filled: Option<&[u32]>,
        controls: Controls,
        desk: Option<(u32, u32, &[u32])>,
    ) -> Vec<u8> {
        let n = (w * h) as usize;
        let desk = desk.filter(|&(dw, dh, px)| dw > 0 && dh > 0 && dw <= w && dh <= h && px.len() == (dw * dh) as usize);
        let desk_rect = desk.map_or(NONE, |(dw, dh, _)| (0, 0, dw as i32, dh as i32));
        assert!(
            calm.len() == n
                && with.len() == n
                && with_swap.is_none_or(|s| s.len() == n)
                && with_filled.is_none_or(|f| f.len() == n),
            "pictures of {w}x{h}"
        );
        let patch = differ(w, h, calm, with);
        let swap_patch = with_swap.map_or(NONE, |s| differ(w, h, with, s));
        let label_rects: [Rect; SLOTS] = match (with_filled, controls.slots) {
            (Some(filled), Some(cards)) => std::array::from_fn(|i| differ_in(w, h, with, filled, cards[i])),
            _ => [NONE; SLOTS],
        };
        let has_labels = label_rects.iter().all(|r| r.2 > 0 && r.3 > 0);
        let label_rects = if has_labels { label_rects } else { [NONE; SLOTS] };
        let controls = Controls {
            swap: controls.swap.filter(|_| with_swap.is_some()),
            slot_labels: has_labels.then_some(label_rects),
            ..controls
        };
        let label_area: usize = label_rects.iter().map(|r| area(*r)).sum();
        let mut out = Vec::with_capacity(HEADER_LEN + 4 * (n + area(patch) + area(swap_patch) + label_area + area(desk_rect)));
        out.extend_from_slice(MAGIC);
        for v in [w, h] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let slots = controls.slots.unwrap_or([NONE; SLOTS]);
        let pics = controls.slot_pics.unwrap_or([NONE; SLOTS]);
        let rects = [controls.cont.unwrap_or(NONE), patch, controls.swap.unwrap_or(NONE), swap_patch]
            .into_iter()
            .chain(slots)
            .chain(pics)
            .chain(label_rects)
            .chain([desk_rect]);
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
        if let Some(f) = with_filled {
            for r in label_rects {
                cut(f, r);
            }
        }
        for p in desk.map_or(&[][..], |(_, _, px)| px) {
            out.extend_from_slice(&(p | 0xff00_0000).to_le_bytes());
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
        let controls = Controls {
            cont: some(rects[0]),
            swap: some(rects[2]),
            slots: four(4),
            slot_pics: four(4 + SLOTS),
            slot_labels: four(4 + 2 * SLOTS),
        };
        let desk = rects[RECTS - 1];
        if (desk.2 > 0) != (desk.3 > 0) || desk.0 != 0 || desk.1 != 0 {
            return None;
        }
        Some(Header { w, h, controls, patch: rects[1], swap_patch: rects[3], desk })
    }

    /// The whole file, or None when it is cut short or no picture.
    pub fn decode(bytes: &[u8]) -> Option<Picture> {
        let header = Picture::header(bytes)?;
        let n = (header.w * header.h) as usize;
        let (m, s) = (area(header.patch), area(header.swap_patch));
        let label_rects = header.controls.slot_labels.unwrap_or([NONE; SLOTS]);
        let label_areas: [usize; SLOTS] = label_rects.map(area);
        let label_total: usize = label_areas.iter().sum();
        let d = area(header.desk);
        if bytes.len() != HEADER_LEN + 4 * (n + m + s + label_total + d) {
            return None;
        }
        let px = |from: usize, count: usize| -> Vec<u32> {
            bytes[from..from + 4 * count].as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
        };
        let mut cursor = HEADER_LEN + 4 * (n + m + s);
        let filled_patches: [Vec<u32>; SLOTS] = std::array::from_fn(|i| {
            let count = label_areas[i];
            let part = px(cursor, count);
            cursor += 4 * count;
            part
        });
        Some(Picture {
            header,
            base: px(HEADER_LEN, n),
            patch: px(HEADER_LEN + 4 * n, m),
            swap_patch: px(HEADER_LEN + 4 * (n + m), s),
            desk: px(cursor, d),
            filled_patches,
        })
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
        let labels = self.header.controls.slot_labels;
        let w = self.header.w as i32;
        for (i, (at, shows)) in pics.iter().zip(slots).enumerate() {
            let SlotShows::Saved(pic) = shows else { continue };
            if let Some(label_rects) = labels {
                if !self.filled_patches[i].is_empty() {
                    self.put(&mut out, label_rects[i], &self.filled_patches[i]);
                }
            }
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
    differ_in(w, h, a, b, (0, 0, w as i32, h as i32))
}

/// The smallest rectangle inside `bounds` holding every pixel where `a` and `b` differ (0, 0, 0, 0 when none does).
fn differ_in(w: u32, h: u32, a: &[u32], b: &[u32], bounds: Rect) -> Rect {
    let x_min = bounds.0.clamp(0, w as i32);
    let y_min = bounds.1.clamp(0, h as i32);
    let x_max = (bounds.0 + bounds.2).clamp(x_min, w as i32);
    let y_max = (bounds.1 + bounds.3).clamp(y_min, h as i32);
    let (mut x0, mut y0, mut x1, mut y1) = (x_max, y_max, -1, -1);
    for y in y_min..y_max {
        let row = (y as u32 * w) as usize;
        let (ra, rb) = (&a[row + x_min as usize..row + x_max as usize], &b[row + x_min as usize..row + x_max as usize]);
        if ra == rb {
            continue;
        }
        let first = x_min + ra.iter().zip(rb).position(|(p, q)| p != q).unwrap_or(0) as i32;
        let last = x_min + ra.iter().zip(rb).rposition(|(p, q)| p != q).unwrap_or(0) as i32;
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
    /// An empty slot was saved into (the game goes on when it worked).
    pub const SLOT: i32 = 2;
    /// The DS screens swapped displays.
    pub const SWAPPED: i32 = 3;
    /// A filled slot opened its preview and confirmation prompt on the pause menu (never loads on one tap).
    pub const CONFIRM: i32 = 4;
}

/// Whether the current game session permits save-slot actions: states supported by the core, and not in Hardcore,
/// Kids Mode, or crash recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotPolicy {
    pub states_allowed: bool,
    pub hardcore: bool,
    pub kids: bool,
    pub recovery: bool,
}

impl SlotPolicy {
    pub const fn normal() -> Self {
        Self { states_allowed: true, hardcore: false, kids: false, recovery: false }
    }

    pub const fn allows_slots(self) -> bool {
        self.states_allowed && !self.hardcore && !self.kids && !self.recovery
    }
}

/// Choice inside the filled-slot confirmation prompt: Cancel is always the default so a hurried press never replaces
/// live gameplay progress or overwrites an existing save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfirmChoice {
    #[default]
    Cancel,
    Load,
    Overwrite,
}

impl ConfirmChoice {
    pub const ALL: [ConfirmChoice; 3] = [ConfirmChoice::Cancel, ConfirmChoice::Load, ConfirmChoice::Overwrite];

    pub const fn index(self) -> usize {
        match self {
            ConfirmChoice::Cancel => 0,
            ConfirmChoice::Load => 1,
            ConfirmChoice::Overwrite => 2,
        }
    }

    pub const fn from_index(i: usize) -> ConfirmChoice {
        match i {
            1 => ConfirmChoice::Load,
            2 => ConfirmChoice::Overwrite,
            _ => ConfirmChoice::Cancel,
        }
    }

    pub fn step(self, delta: i32) -> ConfirmChoice {
        let next = (self.index() as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub const fn label(self) -> &'static str {
        match self {
            ConfirmChoice::Cancel => "Cancel",
            ConfirmChoice::Load => "Load",
            ConfirmChoice::Overwrite => "Overwrite",
        }
    }
}

/// Outcome of tapping a slot tile on the lower display (`SlotConfirm::open`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotTapOutcome {
    /// Ignored: locked mode (Hardcore, Kids), recovery, core without states, out-of-range slot, or stale snapshot.
    Ignored,
    /// Empty slot tapped with a fresh snapshot: safe to save directly into this empty slot.
    SaveEmpty(usize),
    /// Filled slot tapped with a fresh snapshot: open preview and confirmation instead of loading immediately.
    ConfirmFilled(SlotConfirm),
}

/// Outcome of activating the selected choice inside `SlotConfirm` (`SlotConfirm::confirm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    Cancelled,
    /// The underlying slot data or policy changed while the prompt was open: abort without loading or overwriting.
    Stale,
    Load(usize),
    Overwrite(usize),
}

/// Confirmation state for a filled save slot: shows its saved preview and timestamp, defaults to `Cancel`, and
/// refuses both Load and Overwrite if the slot's fingerprint or session policy changed before confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotConfirm {
    pub slot: usize,
    pub fingerprint: u64,
    pub choice: ConfirmChoice,
    pub saved_at: Option<u64>,
}

impl SlotConfirm {
    /// Evaluates a lower-display tap on slot `i` against the snapshot fingerprint `shown` and `policy`.
    /// Filled slots never load on one tap; they always open a confirmation with `ConfirmChoice::Cancel` selected.
    pub fn open(base: &std::path::Path, shown: u64, slot: usize, policy: SlotPolicy) -> SlotTapOutcome {
        if !policy.allows_slots() || slot >= SLOTS || slot_fingerprint(base) != shown {
            return SlotTapOutcome::Ignored;
        }
        match slot_action(&crate::slots::filled(base), slot) {
            Some(SlotAction::Save) => SlotTapOutcome::SaveEmpty(slot),
            Some(SlotAction::Load) => SlotTapOutcome::ConfirmFilled(SlotConfirm {
                slot,
                fingerprint: shown,
                choice: ConfirmChoice::Cancel,
                saved_at: slot_unix_secs(base, slot),
            }),
            None => SlotTapOutcome::Ignored,
        }
    }

    /// Opens confirmation directly for a filled slot (0..`crate::slots::SLOTS`) from an upper pause menu where no
    /// preview was shown yet, capturing the current slot fingerprint.
    pub fn open_direct(base: &std::path::Path, slot: usize, policy: SlotPolicy) -> Option<SlotConfirm> {
        if !policy.allows_slots() || !crate::slots::state_path(base, slot).is_file() {
            return None;
        }
        Some(SlotConfirm {
            slot,
            fingerprint: slot_fingerprint_for(base, slot),
            choice: ConfirmChoice::Cancel,
            saved_at: slot_unix_secs(base, slot),
        })
    }

    /// True while `policy` still permits slots, the slot file still exists, and its state + preview fingerprint match.
    pub fn is_fresh(&self, base: &std::path::Path, policy: SlotPolicy) -> bool {
        policy.allows_slots()
            && crate::slots::state_path(base, self.slot).is_file()
            && self.current_fingerprint(base) == self.fingerprint
    }

    fn current_fingerprint(&self, base: &std::path::Path) -> u64 {
        if self.slot < SLOTS { slot_fingerprint(base) } else { slot_fingerprint_for(base, self.slot) }
    }

    pub fn step(&mut self, delta: i32) {
        self.choice = self.choice.step(delta);
    }

    pub fn confirm(&self, base: &std::path::Path, policy: SlotPolicy) -> ConfirmAction {
        match self.choice {
            ConfirmChoice::Cancel => ConfirmAction::Cancelled,
            ConfirmChoice::Load if !self.is_fresh(base, policy) => ConfirmAction::Stale,
            ConfirmChoice::Overwrite if !self.is_fresh(base, policy) => ConfirmAction::Stale,
            ConfirmChoice::Load => ConfirmAction::Load(self.slot),
            ConfirmChoice::Overwrite => ConfirmAction::Overwrite(self.slot),
        }
    }

    pub fn title(&self) -> String {
        format!("Load slot {}?", self.slot + 1)
    }

    pub fn note(&self, now_secs: u64) -> String {
        let n = self.slot + 1;
        let ago = self.saved_at.map(|s| crate::play_time::ago_from(s, now_secs));
        match (self.choice, ago) {
            (ConfirmChoice::Cancel, Some(t)) => format!("Slot {n} · saved {t}"),
            (ConfirmChoice::Cancel, None) => format!("Slot {n}"),
            (ConfirmChoice::Load, Some(t)) => format!("Saved {t}. Replaces your current progress."),
            (ConfirmChoice::Load, None) => "Replaces your current progress.".into(),
            (ConfirmChoice::Overwrite, Some(t)) => format!("Slot {n} · replaces the save from {t}"),
            (ConfirmChoice::Overwrite, None) => format!("Replaces the save in slot {n}."),
        }
    }
}

fn slot_unix_secs(base: &std::path::Path, slot: usize) -> Option<u64> {
    crate::slots::saved_at(base, slot)?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn file_stamp(path: &std::path::Path) -> Option<(Option<std::time::SystemTime>, u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let id = 0;
    Some((meta.modified().ok(), meta.len(), id))
}

fn slot_fingerprint_for(base: &std::path::Path, slot: usize) -> u64 {
    if slot < SLOTS {
        return slot_fingerprint(base);
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    slot.hash(&mut h);
    let state = crate::slots::state_path(base, slot);
    file_stamp(&state).hash(&mut h);
    file_stamp(&crate::slots::preview_path(&state)).hash(&mut h);
    h.finish()
}

/// The player's lower display through one game: the mode the view chose, the picture's header, what Java shows, and the
/// slots as Java last got them.
#[derive(Clone, Debug)]
pub struct LowerDeck {
    mode: Mode,
    picture: Option<Header>,
    shown: Option<Shows>,
    paused_told: Option<bool>,
    slots_told: Option<u64>,
}

impl LowerDeck {
    /// For a game started in `mode`, with the view's paused deck (`picture`: the header of the file, None when it could
    /// not be read: then black under the pause as well).
    pub fn new(mode: Mode, picture: Option<Header>) -> LowerDeck {
        LowerDeck { mode, picture, shown: None, paused_told: None, slots_told: None }
    }

    /// For a game the player starts with the launch's `mode` (`Mode::name`) and the path of the view's paused deck
    /// (`PICTURE`): its header read from the file (`Picture::read_header`), black under the pause when it can't be.
    /// None for a mode that is none of ours.
    pub fn open(mode: &str, picture: &std::path::Path) -> Option<LowerDeck> {
        let mode = Mode::parse(mode)?;
        let header = (mode.has_deck() && !picture.as_os_str().is_empty())
            .then(|| std::fs::File::open(picture).ok().and_then(Picture::read_header))
            .flatten();
        Some(LowerDeck::new(mode, header))
    }

    /// The paused deck was wanted but its file couldn't be read: black under the pause as well.
    pub fn missing_picture(&self) -> bool {
        self.mode.has_deck() && self.picture.is_none()
    }

    /// What the lower display shows now (as last told).
    pub fn shows(&self) -> Shows {
        self.shown.unwrap_or(Shows::Black)
    }

    /// After a frame: what the display shows now, when that changed since the last answer (Java is told only then).
    pub fn update(&mut self, paused: bool, main_page: bool, ds_split: bool) -> Option<Shows> {
        let now = shows(self.mode, self.picture.is_some(), paused, main_page, ds_split);
        (self.shown != Some(now)).then(|| {
            self.shown = Some(now);
            now
        })
    }

    /// After a frame: the code Java gets (`Shows::code`, with `SLOTS_CHANGED` when the slots it shows are not as they
    /// are now and `PAUSED` while the pause menu is open above), or -1 when nothing changed. The slots are only looked
    /// at while the split DS pause controls show.
    pub fn state(&mut self, paused: bool, main_page: bool, ds_split: bool, slots: impl FnOnce() -> u64) -> i32 {
        let changed = self.update(paused, main_page, ds_split);
        let pause_changed = self.paused_told != Some(paused);
        self.paused_told = Some(paused);
        let now = self.shown.unwrap_or(Shows::Black);
        let slots_new = now == Shows::DeckWithContinue && self.picture.is_some_and(|h| h.controls.slots.is_some()) && {
            let print = slots();
            let new = self.slots_told != Some(print);
            self.slots_told = Some(print);
            new
        };
        match (changed, slots_new, pause_changed) {
            (None, false, false) => -1,
            _ => now.code() | if slots_new { SLOTS_CHANGED } else { 0 } | if paused { PAUSED } else { 0 },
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

/// The slots' fingerprint for `LowerDeck::state`: which of the first four hold a save, when and how each and its
/// picture were written (including size and inode so coarse filesystem timestamps still catch a rewrite).
pub fn slot_fingerprint(base: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for i in 0..SLOTS {
        let state = crate::slots::state_path(base, i);
        file_stamp(&state).hash(&mut h);
        file_stamp(&crate::slots::preview_path(&state)).hash(&mut h);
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
    /// their pictures 4x4 inside and a 4x1 footer strip at y 25; with Swap a 6x4 button at (2, 4).
    fn pictures() -> (Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Controls) {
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
        let mut with_filled = with.clone();
        for r in slots {
            paint(&mut with_filled, (r.0 + 1, r.1 + 5, 4, 1), 0xe0a020);
        }
        (
            calm,
            with,
            with_swap,
            with_filled,
            Controls { cont: Some(cont), swap: Some(swap), slots: Some(slots), slot_pics: Some(pics), slot_labels: None },
        )
    }

    fn deck(swap: bool) -> LowerDeck {
        let (a, b, c, f, controls) = pictures();
        LowerDeck::new(Mode::PauseDeck, Picture::header(&Picture::encode(40, 30, &a, &b, swap.then_some(&c[..]), Some(&f[..]), controls)))
    }

    #[test]
    fn ds_split_playing_is_black_and_pause_shows_the_deck_with_continue_on_its_main_page() {
        let mut lower = deck(true);
        // The split DS game starts: live DS surface (Shows::Black tells Deck to hide), told once.
        assert_eq!(lower.update(false, true, true), Some(Shows::Black));
        assert_eq!(lower.update(false, true, true), None, "nothing new while playing on");
        // HOME: the menu's main page shows the dark Continue/Swap/slots overlay over the dimmed DS screen.
        assert_eq!(lower.update(true, true, true), Some(Shows::DeckWithContinue));
        // Options: the controls go, the dimmed DS screen stays.
        assert_eq!(lower.update(true, false, true), Some(Shows::Deck));
        assert!(!lower.continue_at(0.75, 0.23), "no controls shown, no Continue");
        // Back on the main page, then on with the game.
        assert_eq!(lower.update(true, true, true), Some(Shows::DeckWithContinue));
        assert_eq!(lower.update(false, true, true), Some(Shows::Black));
    }

    #[test]
    fn lower_screen_off_or_a_lost_picture_stays_black_under_the_pause_too() {
        let mut off = LowerDeck::new(Mode::Dark, None);
        assert_eq!(off.update(false, true, false), Some(Shows::Black));
        assert_eq!(off.update(true, true, false), None);
        assert_eq!(off.update(true, true, true), None, "Lower screen Off stays black for DS split too");
        let (a, b, _, f, controls) = pictures();
        let mut dark = LowerDeck::new(Mode::Dark, Picture::header(&Picture::encode(40, 30, &a, &b, None, Some(&f[..]), controls)));
        dark.update(true, true, true);
        assert_eq!(dark.tap_at(0.77, 0.23, true), None);
        // Single-screen While playing: Off stays pure OLED black under pause too (no redundant second pause menu).
        let mut single_off = deck(false);
        assert_eq!(single_off.update(false, true, false), Some(Shows::Black));
        assert_eq!(single_off.update(true, true, false), None);
        assert_eq!(single_off.tap_at(0.77, 0.23, false), None);
        // The view's file couldn't be read: no half deck, black even for DS split.
        let mut lost = LowerDeck::new(Mode::PauseDeck, Picture::header(b"PUILOW04 cut"));
        assert_eq!(lost.update(true, true, true), Some(Shows::Black));
        // Older deck formats from an older view: not read as this one.
        for magic in [b"PUILOW01", b"PUILOW02", b"PUILOW03"] {
            let mut old = magic.to_vec();
            old.extend_from_slice(&[0; 400]);
            assert_eq!(Picture::header(&old), None);
        }
    }

    /// Every control the deck paints answers a tap, and only where it is painted: Continue, each of the four slots, and
    /// Swap screens only while the DS game is split (it is not painted otherwise).
    #[test]
    fn a_tap_hits_continue_each_slot_or_swap_and_nowhere_else() {
        let mut lower = deck(true);
        lower.update(false, true, true);
        assert_eq!(lower.tap_at(31.0 / 40.0, 7.0 / 30.0, true), None, "playing: nothing is there");
        lower.update(true, true, true);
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
        lower.update(true, false, true);
        assert_eq!(lower.tap_at(7.0 / 40.0, 23.0 / 30.0, true), None);
    }

    #[test]
    fn the_file_gives_back_every_picture_the_view_painted() {
        let (a, b, c, f, controls) = pictures();
        let bytes = Picture::encode(40, 30, &a, &b, Some(&c), Some(&f), controls);
        let p = Picture::decode(&bytes).expect("its own file");
        let expected_labels: [Rect; SLOTS] = std::array::from_fn(|i| (5 + 8 * i as i32, 25, 4, 1));
        assert_eq!(p.header.controls, Controls { slot_labels: Some(expected_labels), ..controls });
        assert_eq!(p.header.pill(), controls.cont);
        let opaque = |v: &[u32]| v.iter().map(|p| p | 0xff00_0000).collect::<Vec<_>>();
        assert_eq!(p.shown(false, false), opaque(&a));
        assert_eq!(p.shown(true, false), opaque(&b));
        assert_eq!(p.shown(true, true), opaque(&c));
        // Only the controls' pixels are kept twice, Swap's once more, and each slot's filled footer strip.
        assert_eq!(p.header.patch, (4, 4, 32, 22));
        assert_eq!(p.header.swap_patch, (2, 4, 6, 4));
        assert!(bytes.len() < 4 * 40 * 30 + 4 * (32 * 22 + 6 * 4 + 16) + 350);
        // Without Swap (no DS game): no patch, no button.
        let plain = Picture::decode(&Picture::encode(40, 30, &a, &b, None, Some(&f), controls)).unwrap();
        assert_eq!((plain.header.swap_patch, plain.header.controls.swap), ((0, 0, 0, 0), None));
        // Cut short, another file, a broken size: nothing.
        assert_eq!(Picture::decode(&bytes[..bytes.len() - 4]), None);
        assert_eq!(Picture::decode(b"not a deck at all, but long enough to have a header......"), None);
        let mut huge = bytes.clone();
        huge[8..12].copy_from_slice(&100_000u32.to_le_bytes());
        assert_eq!(Picture::header(&huge), None);
    }

    /// The companion's desk while playing travels as its own whole picture after the patches, at its own size (the
    /// lower display's width, `DESK_SHARE` of its height): the paused deck's pictures stay exactly as they were.
    #[test]
    fn the_file_carries_the_playing_desk_whole_beside_the_paused_deck() {
        let (a, b, c, f, controls) = pictures();
        let (dw, dh) = desk_size(40, 30);
        assert_eq!((dw, dh), (40, 22));
        assert_eq!(desk_size(1280, 960), (1280, 691));
        let desk: Vec<u32> = (0..dw * dh).map(|i| 0x6a4428 + i).collect();
        let bytes = Picture::encode_with_desk(40, 30, &a, &b, Some(&c), Some(&f), controls, Some((dw, dh, &desk)));
        let p = Picture::decode(&bytes).expect("its own file");
        assert_eq!(p.header.desk, (0, 0, 40, 22));
        assert_eq!(p.desk, desk.iter().map(|p| p | 0xff00_0000).collect::<Vec<_>>());
        let without = Picture::decode(&Picture::encode(40, 30, &a, &b, Some(&c), Some(&f), controls)).unwrap();
        assert_eq!((without.header.desk, without.desk.len()), ((0, 0, 0, 0), 0));
        assert_eq!((p.base, p.patch, p.swap_patch, p.filled_patches), (without.base, without.patch, without.swap_patch, without.filled_patches));
        // A desk larger than the display, or of the wrong length, is left out rather than written broken.
        let big = vec![0u32; 41 * 22];
        assert_eq!(Picture::decode(&Picture::encode_with_desk(40, 30, &a, &b, None, Some(&f), controls, Some((41, 22, &big)))).unwrap().header.desk, (0, 0, 0, 0));
        assert_eq!(Picture::decode(&bytes[..bytes.len() - 4]), None, "cut in the desk");
    }

    /// Java is told about the slots when the DS split controls come up and again only when a slot changed (a save from
    /// the menu above), never while playing.
    #[test]
    fn the_slots_are_told_when_the_controls_show_and_when_they_change() {
        let mut lower = deck(true);
        let mut asked = 0;
        assert_eq!(lower.state(false, true, true, || { asked += 1; 1 }), Shows::Black.code());
        assert_eq!(asked, 0, "playing: the slots aren't looked at");
        assert_eq!(lower.state(true, true, true, || 1), Shows::DeckWithContinue.code() | SLOTS_CHANGED | PAUSED);
        assert_eq!(lower.state(true, true, true, || 1), -1, "nothing new");
        assert_eq!(lower.state(true, true, true, || 2), Shows::DeckWithContinue.code() | SLOTS_CHANGED | PAUSED, "a slot was saved");
        assert_eq!(lower.state(true, false, true, || 3), Shows::Deck.code() | PAUSED, "another page: the slots don't show");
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
        let (a, b, c, f, controls) = pictures();
        let p = Picture::decode(&Picture::encode(40, 30, &a, &b, Some(&c), Some(&f), controls)).unwrap();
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
        assert_eq!(at(7, 25), 0xe0a020, "slot 1 filled: its Load footer patch shows");
        assert_eq!(at(15, 23), 0x605040, "slot 2 empty, as painted");
        assert_eq!(at(15, 25), 0x605040, "slot 2 empty: keeps its Save here / Slot 2 footer");
        assert_eq!(at(23, 23), 0x000000, "slot 3 holds a save without a picture: black");
        assert_eq!(at(23, 25), 0xe0a020, "slot 3 filled: its Load footer patch shows");
        assert_eq!(at(31, 25), 0x605040, "slot 4 empty: keeps its empty footer");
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
        let controls = Controls {
            cont: Some(cont),
            swap: Some(swap),
            slots: Some(slots),
            slot_pics: Some(slots.map(|r| (r.0 + 5, r.1 + 5, 200, 150))),
            slot_labels: None,
        };
        let mut with_filled = with.clone();
        for r in slots {
            with_filled = paint(&with_filled, (r.0 + 10, r.1 + 165, 190, 24), 0xe0a020);
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(PICTURE);
        std::fs::write(&file, Picture::encode(w, h, &calm, &with, Some(&with_swap), Some(&with_filled), controls)).unwrap();
        assert!(HEADER_LEN > 64, "the format's header is longer than the first deck's");

        let mut lower = LowerDeck::open(Mode::PauseDeck.name(), &file).expect("our mode");
        assert_eq!(lower.state(false, true, true, || 0), Shows::Black.code(), "black/DS surface while playing");
        assert_eq!(lower.state(true, true, true, || 0), Shows::DeckWithContinue.code() | SLOTS_CHANGED | PAUSED, "DS split shows controls under pause");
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
        assert_eq!(gone.state(true, true, true, || 0), Shows::Black.code() | PAUSED);
        assert_eq!(gone.tap_at(x, y, true), None);
        assert!(LowerDeck::open("other", &file).is_none());
        // Lower screen Off reads nothing: black all game.
        let mut off = LowerDeck::open("dark", &file).unwrap();
        assert_eq!(off.state(true, true, true, || 0), Shows::Black.code() | PAUSED);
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

    /// Every mode x pause x main page x picture x ds_split:
    /// - Single-screen games (`ds_split == false`) never switch to a redundant second pause menu: `PlayDeck` stays on
    ///   `Shows::PlayDeck` (when `picture` is present), `PlayManual` stays on `Shows::PlayManual`, and `PauseDeck` /
    ///   `Dark` stay pure black (`Shows::Black`).
    /// - Split DS games (`ds_split == true`, when not `Dark`) keep the dark dimmed Continue/Swap overlay under pause
    ///   (`DeckWithContinue` on main page, `Deck` on subpages, `Black` while playing or without picture).
    #[test]
    fn what_each_mode_shows_playing_and_paused() {
        for mode in Mode::ALL {
            for picture in [true, false] {
                for main_page in [true, false] {
                    // Single-screen game: calm continuity under pause, zero redundant pause deck.
                    let single_playing = shows(mode, picture, false, main_page, false);
                    let single_paused = shows(mode, picture, true, main_page, false);
                    let want_single = match (mode, picture) {
                        (Mode::PlayDeck, true) => Shows::PlayDeck,
                        (Mode::PlayManual, _) => Shows::PlayManual,
                        _ => Shows::Black,
                    };
                    assert_eq!(single_playing, want_single, "{mode:?} pic={picture} main={main_page}: single playing");
                    assert_eq!(single_paused, want_single, "{mode:?} pic={picture} main={main_page}: single paused keeps lower view calm");
                    assert!(!matches!(single_paused, Shows::Deck | Shows::DeckWithContinue), "single-screen pause must never show a redundant second pause deck");

                    // DS-Split game: live DS surface while playing (Shows::Black hides Deck view), dark overlay under pause.
                    let ds_playing = shows(mode, picture, false, main_page, true);
                    let ds_paused = shows(mode, picture, true, main_page, true);
                    assert_eq!(ds_playing, Shows::Black, "{mode:?} pic={picture} main={main_page}: DS split playing");
                    let want_ds_paused = match (mode, picture, main_page) {
                        (Mode::Dark, _, _) | (_, false, _) => Shows::Black,
                        (_, true, true) => Shows::DeckWithContinue,
                        (_, true, false) => Shows::Deck,
                    };
                    assert_eq!(ds_paused, want_ds_paused, "{mode:?} pic={picture} main={main_page}: DS split paused");
                }
            }
        }
        let codes: Vec<i32> = [Shows::Black, Shows::Deck, Shows::DeckWithContinue, Shows::PlayDeck, Shows::PlayManual].iter().map(|s| s.code()).collect();
        assert_eq!(codes, [0, 1, 2, 3, 4], "PlayerSecond.java's codes");
        assert!(codes.iter().all(|c| c & (SLOTS_CHANGED | PAUSED) == 0));
    }

    /// Single-screen companion modes (`PlayDeck`, `PlayManual`) stay on their companion view under pause and toggle
    /// `PAUSED` via `LowerDeck::state` so Java softly dims/locks Console desk and keeps Manual & notes readable without
    /// ever showing or accepting taps for the redundant pause deck.
    #[test]
    fn single_screen_companion_stays_visible_and_signals_paused_bit_without_second_pause_menu() {
        let (a, b, c, f, controls) = pictures();
        for mode in [Mode::PlayDeck, Mode::PlayManual] {
            let mut lower = LowerDeck::new(mode, Picture::header(&Picture::encode(40, 30, &a, &b, Some(&c[..]), Some(&f[..]), controls)));
            assert!(!lower.missing_picture());
            let playing = if mode == Mode::PlayDeck { Shows::PlayDeck } else { Shows::PlayManual };
            let mut looked = false;
            assert_eq!(lower.state(false, true, false, || { looked = true; 1 }), playing.code());
            assert_eq!(lower.state(false, true, false, || { looked = true; 1 }), -1, "steady while playing");
            // Pause: same Shows code + PAUSED bit (never DeckWithContinue!), and lower pause deck taps never match.
            assert_eq!(lower.state(true, true, false, || { looked = true; 1 }), playing.code() | PAUSED);
            assert_eq!(lower.state(true, true, false, || { looked = true; 1 }), -1, "steady while paused");
            assert!(!looked, "{mode:?}: no pause-deck slots read for single-screen companion");
            for y in 0..=20 {
                for x in 0..=20 {
                    assert_eq!(lower.tap_at(x as f32 / 20.0, y as f32 / 20.0, false), None, "{mode:?}: ({x}, {y})");
                }
            }
            // Resume: same Shows code without PAUSED bit.
            assert_eq!(lower.state(false, true, false, || { looked = true; 1 }), playing.code());
            assert_eq!(lower.tap_at(0.75, 0.23, false), None);
        }
    }

    /// Settings › Screen & sound › While playing: Off, Console desk, Manual & notes, round in both directions, each its
    /// player's mode.
    #[test]
    fn while_playing_steps_round_and_names_its_mode() {
        use LowerPlayMode::*;
        assert_eq!([Off.step(true), ConsoleDesk.step(true), ManualNotes.step(true)], [ConsoleDesk, ManualNotes, Off]);
        assert_eq!([Off.step(false), ConsoleDesk.step(false), ManualNotes.step(false)], [ManualNotes, Off, ConsoleDesk]);
        assert_eq!(LowerPlayMode::default(), Off);
        assert_eq!([Off.label(), ConsoleDesk.label(), ManualNotes.label()], ["Off", "Console desk", "Manual & notes"]);
        assert_eq!([Off.mode(), ConsoleDesk.mode(), ManualNotes.mode()], [Mode::PauseDeck, Mode::PlayDeck, Mode::PlayManual]);
        assert!(Mode::ALL.iter().all(|m| m.has_deck() == (*m != Mode::Dark)));
    }

    #[test]
    fn modes_go_through_the_launch_by_name() {
        for m in Mode::ALL {
            assert_eq!(Mode::parse(m.name()), Some(m));
        }
        assert_eq!(Mode::parse(""), None);
    }

    /// Tapping a filled slot on the lower display never loads immediately: it opens confirmation with Cancel selected
    /// by default, supports explicit Load and Overwrite choices, and rejects stale previews, Hardcore, Kids Mode,
    /// cores without states, and active recovery.
    #[test]
    fn filled_slot_requires_confirmation_and_rejects_stale_or_locked_states() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("Game");
        let state0 = crate::slots::state_path(&base, 0);
        let pic0 = crate::slots::preview_path(&state0);
        let at = |secs: u64| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000 + secs);
        let touch = |p: &std::path::Path, when| std::fs::File::options().write(true).open(p).unwrap().set_modified(when).unwrap();
        std::fs::write(&state0, b"slot0-state").unwrap();
        std::fs::write(&pic0, b"png-v1").unwrap();
        touch(&state0, at(0));
        touch(&pic0, at(0));
        let shown = slot_fingerprint(&base);
        let normal = SlotPolicy::normal();

        // Empty slot 2: direct SaveEmpty (labelled Save here).
        assert_eq!(SlotConfirm::open(&base, shown, 1, normal), SlotTapOutcome::SaveEmpty(1));

        // Filled slot 1: NEVER loads on one tap; opens confirmation defaulting to Cancel.
        let SlotTapOutcome::ConfirmFilled(mut confirm) = SlotConfirm::open(&base, shown, 0, normal) else {
            panic!("filled slot must open confirmation");
        };
        assert_eq!(confirm.slot, 0);
        assert_eq!(confirm.choice, ConfirmChoice::Cancel);
        assert_eq!(confirm.title(), "Load slot 1?");
        assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Cancelled, "default choice cancels safely");

        // Stepping selects Load, then Overwrite, then wraps back to Cancel.
        confirm.step(1);
        assert_eq!(confirm.choice, ConfirmChoice::Load);
        assert!(confirm.note(1_800_000_120).contains("Replaces your current progress."));
        assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Load(0));
        confirm.step(1);
        assert_eq!(confirm.choice, ConfirmChoice::Overwrite);
        assert!(confirm.note(1_800_000_120).contains("replaces the save"));
        assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Overwrite(0));
        confirm.step(1);
        assert_eq!(confirm.choice, ConfirmChoice::Cancel);

        // Preview changed on disk while prompt was open -> Load and Overwrite both refuse as Stale.
        confirm.step(1);
        assert_eq!(confirm.choice, ConfirmChoice::Load);
        touch(&pic0, at(30));
        assert!(!confirm.is_fresh(&base, normal));
        assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Stale, "changed preview invalidates pending Load");
        confirm.step(1);
        assert_eq!(confirm.confirm(&base, normal), ConfirmAction::Stale, "changed preview invalidates pending Overwrite");
        assert_eq!(SlotConfirm::open(&base, shown, 0, normal), SlotTapOutcome::Ignored, "stale lower snapshot ignored");
        assert_eq!(SlotConfirm::open(&base, shown, 1, normal), SlotTapOutcome::Ignored, "stale lower snapshot cannot save either");

        // Fresh snapshot again, but locked modes and recovery block both opening and confirming.
        let fresh = slot_fingerprint(&base);
        let locked_policies = [
            SlotPolicy { hardcore: true, ..normal },
            SlotPolicy { kids: true, ..normal },
            SlotPolicy { recovery: true, ..normal },
            SlotPolicy { states_allowed: false, ..normal },
        ];
        for policy in locked_policies {
            assert_eq!(SlotConfirm::open(&base, fresh, 0, policy), SlotTapOutcome::Ignored, "{policy:?} blocks filled slot");
            assert_eq!(SlotConfirm::open(&base, fresh, 1, policy), SlotTapOutcome::Ignored, "{policy:?} blocks empty slot");
            assert_eq!(SlotConfirm::open_direct(&base, 0, policy), None, "{policy:?} blocks direct confirm");
        }

        // Open normally, then lock/recovery activates before confirm -> refused as Stale.
        let SlotTapOutcome::ConfirmFilled(mut armed) = SlotConfirm::open(&base, fresh, 0, normal) else { panic!() };
        armed.step(1);
        for policy in locked_policies {
            assert_eq!(armed.confirm(&base, policy), ConfirmAction::Stale, "{policy:?} refuses already-open confirm");
        }

        // Same-timestamp rewrite (coarse filesystem mtime, e.g. FAT32/exFAT) still invalidates by size.
        let same_time = at(30);
        touch(&pic0, same_time);
        let snap = slot_fingerprint(&base);
        let SlotTapOutcome::ConfirmFilled(mut same_tick) = SlotConfirm::open(&base, snap, 0, normal) else { panic!() };
        same_tick.choice = ConfirmChoice::Load;
        std::fs::write(&pic0, b"png-v2-different-size").unwrap();
        touch(&pic0, same_time);
        assert_eq!(same_tick.confirm(&base, normal), ConfirmAction::Stale, "size change at same mtime is still stale");
    }

    #[test]
    fn needs_picture_skips_single_screen_pause_deck_matching_shows() {
        for mode in Mode::ALL {
            for dual in [false, true] {
                let any_uses_picture = [false, true].into_iter().any(|paused| {
                    [false, true].into_iter().any(|main_page| {
                        shows(mode, true, paused, main_page, dual) != shows(mode, false, paused, main_page, dual)
                            || (mode == Mode::PlayManual && !dual)
                    })
                });
                assert_eq!(mode.needs_picture(dual), any_uses_picture, "mode={mode:?} dual={dual}");
            }
        }
        assert!(!Mode::PauseDeck.needs_picture(false), "single-screen PauseDeck stays OLED black and needs no PUILOW04");
        assert!(Mode::PauseDeck.needs_picture(true), "split DS PauseDeck needs PUILOW04 for pause controls");
        assert!(Mode::PlayDeck.needs_picture(false));
        assert!(Mode::PlayManual.needs_picture(false));
        assert!(!Mode::Dark.needs_picture(true));
    }
}
