//! Seasons in the room (Settings › Look › Seasons): decorations for the time of year on the Shelf and the Cabinet.
//! December to Christmas a pine garland on the Cabinet's top board, a wreath on the wall with its own small lamps and an
//! advent wreath; from 27 December to 6 January the garland and the wreath stay, a jar of sparklers stands in the advent wreath's place; from 7 January to the end of February
//! a quiet winter: a string of warm lights on the board, a pine-cone candle and a snow globe. "Lights only" keeps just the
//! string of warm lights. Off by default; the 0.9 tour offers it (`features::Switches::seasons`).
//!
//! Pure: [`season_on`] picks the season from the local date; [`layout`] places the pieces in a [`Room`] that lists
//! everything the room can show in any of its states (every Cabinet shelf, every scroll position, the console and TV,
//! the text blocks). Nothing is ever placed over any of it, so the decorations never cover a case, a spine, the console,
//! the TV or text. The room is the same whatever is selected (the caller builds it from the screen and the cabinet, never
//! from the selection, the row or the scroll), so the pieces stay where they are when the selection moves, a case comes
//! out, the shelf scrolls or another shelf comes up (06.12.2026: "the decorations jump around way too much" on the Mini
//! V2, when the pieces still made room for the case out of the current shelf). Where a case taken out of its shelf can
//! stand (`Room::soft`) the wall stays clear: a wreath there would hang half behind the case out at rest, so where the
//! wall has no other room (the era rooms' rail and the console take what is left) it hangs one step smaller, else not at
//! all. The board's pieces have no other place: they stand there all the same and the case passes in front. The order: things standing on the board first, then the wall, then the garland along the board's front face
//! (it hangs only as deep as the space under it is free, else the plain string goes there instead). A piece without room
//! moves to the next free spot, then a smaller version, then it is left out; the string on the board's face always fits.
//!
//! Static on purpose (0.9): the pieces and their light are painted once into the room's cache; no frame is spent on them.

/// Settings › Look › Seasons (settings.json's `seasons`: "off", "lights", "on").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    /// Only the warm string of lights, no other decorations.
    Lights,
    On,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Lights, Mode::On];

    /// The value in settings.json.
    pub fn key(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Lights => "lights",
            Mode::On => "on",
        }
    }

    /// settings.json's value; anything unknown is Off (nothing switches on by itself).
    pub fn from_key(s: &str) -> Mode {
        match s {
            "on" => Mode::On,
            "lights" => Mode::Lights,
            _ => Mode::Off,
        }
    }

    /// The row's value in Settings › Look.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Lights => "Lights only",
            Mode::On => "On",
        }
    }

    /// Off: settings.json leaves it out.
    pub fn is_off(&self) -> bool {
        *self == Mode::Off
    }

    /// The next value (A, Right) or the one before (Left), round.
    pub fn step(self, forward: bool) -> Mode {
        let i = self.index() as usize;
        Mode::ALL[if forward { (i + 1) % 3 } else { (i + 2) % 3 }]
    }

    /// The index the tour's choice uses (`features::Switches::seasons`).
    pub fn index(self) -> u8 {
        Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) as u8
    }

    pub fn from_index(i: u8) -> Mode {
        Mode::ALL.get(i as usize).copied().unwrap_or(Mode::Off)
    }
}

/// The seasons 0.9 knows. Spring, summer, autumn and Halloween come later (their art is made, not shipped).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Season {
    /// 1 to 26 December.
    Christmas,
    /// 27 December to 6 January: the garland and the wreath stay, a jar of sparklers takes the advent wreath's place.
    NewYear,
    /// 7 January to the end of February: no Christmas pieces, a quiet winter room.
    Winter,
}

/// The season on a local date (month 1-12, day 1-31); None outside the seasons 0.9 knows.
pub fn season_on(month: u32, day: u32) -> Option<Season> {
    match (month, day) {
        (12, 1..=26) => Some(Season::Christmas),
        (12, _) | (1, 1..=6) => Some(Season::NewYear),
        (1, _) | (2, _) => Some(Season::Winter),
        _ => None,
    }
}

/// The local date now as (month, day); `POCKETUI_ROOM_DATE=MM-DD` sets it outright (snapshots, trying a season
/// without waiting), as `POCKETUI_ROOM_MONTH` does for the window.
#[cfg(any(target_os = "linux", target_os = "emscripten", target_os = "android"))]
pub fn today() -> (u32, u32) {
    if let Some((m, d)) = std::env::var("POCKETUI_ROOM_DATE").ok().and_then(|v| {
        let (m, d) = v.trim().split_once('-')?;
        Some((m.parse::<u32>().ok()?, d.parse::<u32>().ok()?))
    }) {
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return (m, d);
        }
    }
    let (_, m, d) = crate::civil_date::civil(local_unix().div_euclid(86_400));
    (m, d)
}

/// The season on this device's clock now (None outside the seasons 0.9 knows).
#[cfg(any(target_os = "linux", target_os = "emscripten", target_os = "android"))]
pub fn now() -> Option<Season> {
    let (m, d) = today();
    season_on(m, d)
}

#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
fn local_unix() -> i64 {
    let unix = crate::appearance::shifted_unix_now();
    let off = {
        let _zone = crate::timezone::zone_lock();
        crate::appearance::utc_offset_now(unix)
    };
    unix + off as i64
}

#[cfg(all(target_os = "android", not(feature = "handheld")))]
fn local_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The pieces (pixel art in `assets/media/seasons`, PixelLab; prompts in `pixellab-seasons.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    Garland,
    Bow,
    Wreath,
    WreathSmall,
    Advent,
    Sparkler,
    SnowGlobe,
    PineconeCandle,
}

impl Piece {
    pub const ALL: [Piece; 8] =
        [Piece::Garland, Piece::Bow, Piece::Wreath, Piece::WreathSmall, Piece::Advent, Piece::Sparkler, Piece::SnowGlobe, Piece::PineconeCandle];

    /// The PNG, built in.
    pub fn png(self) -> &'static [u8] {
        match self {
            Piece::Garland => include_bytes!("../assets/media/seasons/garland.png"),
            Piece::Bow => include_bytes!("../assets/media/seasons/bow.png"),
            Piece::Wreath => include_bytes!("../assets/media/seasons/wreath.png"),
            Piece::WreathSmall => include_bytes!("../assets/media/seasons/wreath_small.png"),
            Piece::Advent => include_bytes!("../assets/media/seasons/advent.png"),
            Piece::Sparkler => include_bytes!("../assets/media/seasons/sparkler.png"),
            Piece::SnowGlobe => include_bytes!("../assets/media/seasons/snow_globe.png"),
            Piece::PineconeCandle => include_bytes!("../assets/media/seasons/pinecone_candle.png"),
        }
    }

    /// Where its flames or lamps are, in its own pixels (light sources): the advent wreath's four flames, the candle's
    /// flame, the sparklers' tips. Measured on the PNGs (`tests::flames_sit_on_bright_pixels`).
    pub fn flames(self) -> &'static [(i32, i32)] {
        match self {
            Piece::Advent => &[(14, 9), (22, 3), (27, 15), (33, 9)],
            Piece::PineconeCandle => &[(17, 0)],
            Piece::Sparkler => &[(8, 0), (15, 0), (11, 9)],
            _ => &[],
        }
    }
}

/// A box in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    pub fn grown(&self, m: i32) -> Rect {
        Rect { x: self.x - m, y: self.y - m, w: self.w + 2 * m, h: self.h + 2 * m }
    }
}

/// What the room looks like, for [`layout`]: the board everything stands on and everything that may be in the way in
/// any state of the room.
#[derive(Clone, Debug, Default)]
pub struct Room {
    /// The Cabinet (a top board with an opening under it) or the Shelf (one plank).
    pub cabinet: bool,
    /// The board's outer left and right edge.
    pub x0: i32,
    pub x1: i32,
    /// The board's top edge and the first row under its front face (the garland hangs between them).
    pub board_top: i32,
    pub face_bottom: i32,
    /// The row things standing on the board have their foot on (the board seen a little from above); 0: `board_top`.
    pub stand: i32,
    /// The top of the free wall (under the header's text).
    pub wall_top: i32,
    /// Screen pixels per art pixel (`media::shelf_scale` rounded, 1 on small screens).
    pub k: i32,
    /// One screen pixel of the 768-line reference (margins scale with it).
    pub s: f32,
    /// Everything that may be in the way in any state: cases on every shelf and in every scroll position, console, TV,
    /// lamp, plant, bookend, earned props, the text blocks, the hint bar.
    pub taken: Vec<Rect>,
    /// Where a case taken out of its shelf may stand, for any case of any shelf (the Cabinet's showcase left of the TV):
    /// the wall's pieces always keep clear of it (left out where the wall has no room); a board piece keeps clear where the
    /// board has room, else it stays in its place and the case passes in front.
    pub soft: Vec<Rect>,
    /// The Shelf on a screen whose plank's face is only a few screen pixels tall: the string hangs from the plank's lower
    /// edge instead ([`Placed::Hang`]), down to `.0` at most (the hint bar's top), in screen pixels of `.1` canvas pixels.
    pub hang: Option<(i32, i32)>,
}

impl Room {
    /// Nothing taken within `margin` of `r`, nor where a case out may stand when `soft`.
    fn free(&self, r: &Rect, margin: i32, soft: bool) -> bool {
        let g = r.grown(margin);
        !self.taken.iter().chain(if soft { &self.soft[..] } else { &[] }).any(|t| t.intersects(&g))
    }

    fn m(&self, px: f32) -> i32 {
        (px * self.s).round() as i32
    }
}

/// One placed thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placed {
    /// A sprite at its top-left, scaled by `k` (nearest); a negative `k` means: scaled to `-k` pixels high.
    Sprite { piece: Piece, x: i32, y: i32, k: i32 },
    /// One garland swag between two ties: the garland stretched to `x0..x1`, its columns bent down by up to `sag`
    /// (a catenary), its top at `y`.
    Swag { x0: i32, x1: i32, y: i32, sag: i32, k: i32 },
    /// A wreath's ribbon from the nail at (`nx`, `ny`) to its top at `y`, the wreath `x..x+w`.
    Ribbon { nx: i32, ny: i32, x: i32, w: i32, y: i32, k: i32 },
    /// A string of small warm bulbs pinned at `x0..x1` (spans of `span`), sagging `sag` between pins, its pins at `y`.
    String { x0: i32, x1: i32, y: i32, span: i32, sag: i32, k: i32 },
    /// The same string hanging from a thin plank's lower edge (`Room::hang`): pinned at `y` every `span`, sagging `sag`,
    /// a bulb at a quarter and three quarters of each span, `k` canvas pixels a bulb pixel; painted as a patch under the
    /// plank, not on its face.
    Hang { x0: i32, x1: i32, y: i32, span: i32, sag: i32, k: i32 },
}

/// A light source (for the static glow): where, how strong (1.0 = a bulb), warm white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    pub x: i32,
    pub y: i32,
    pub strength: f32,
    /// A flame's light (larger, warmer) or a bulb's.
    pub flame: bool,
}

/// What [`layout`] decided.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub items: Vec<Placed>,
    pub glows: Vec<Glow>,
}

/// The size of a piece's PNG (in its own pixels); the caller reads it from the decoded picture.
pub type Sizes = fn(Piece) -> (i32, i32);

/// The pieces of `season` in `room` (see the module's notes for the rule). Pure and deterministic: the same room gives
/// the same layout, whatever is selected.
pub fn layout(room: &Room, season: Season, mode: Mode, size: &dyn Fn(Piece) -> (i32, i32)) -> Layout {
    let mut out = Layout::default();
    if mode == Mode::Off || room.x1 - room.x0 < 40 {
        return out;
    }
    let mut room = room.clone();
    let k = room.k.max(1);
    let xmas = matches!(season, Season::Christmas | Season::NewYear);
    if mode == Mode::On && room.cabinet {
        // 1. On the board top, left of the console: the advent wreath (Christmas, New Year) or the pine-cone candle
        // (winter); the sparklers (New Year) and the snow globe (winter) after it.
        // one light on the board at a time: the advent wreath, after Christmas the sparklers instead, in winter the
        // candle (with the snow globe further left)
        let stand: Vec<Piece> = match season {
            Season::Christmas => vec![Piece::Advent],
            Season::NewYear => vec![Piece::Sparkler],
            Season::Winter => vec![Piece::PineconeCandle, Piece::SnowGlobe],
        };
        let mut right_edge = first_taken_x(&room, room.board_top) - room.m(40.0);
        for p in stand {
            let (w, h) = size(p);
            // at its size, else one step smaller where the board is short (never under 2: the art's grid stays near the
            // room's), else left out; clear of where a case out may stand if the board has room for that, else in front
            // of the console all the same (the case passes in front of it)
            let fit = [true, false].into_iter().find_map(|soft| smaller(k).find_map(|k| stand_left_of(&room, w * k, h * k, right_edge, soft).map(|r| (r, k))));
            if let Some((r, k)) = fit {
                out.items.push(Placed::Sprite { piece: p, x: r.x, y: r.y, k });
                for &(fx, fy) in p.flames() {
                    out.glows.push(Glow { x: r.x + fx * k, y: r.y + fy * k, strength: 1.0, flame: true });
                }
                // the flames' light above it stays free (no wreath sits on the candles)
                room.taken.push(Rect::new(r.x - room.m(10.0), r.y - room.m(40.0), r.w + room.m(20.0), r.h + room.m(40.0)));
                // the next one further left, halfway into the free board (two pieces side by side read as a cluster)
                right_edge = (r.x - room.m(30.0)).min(room.x0 + (r.x - room.x0) * 3 / 5 + w * k / 2);
            }
        }
        // 2. The wall: the wreath (else the small one) on a nail, centred over the free wall left of the console.
        if xmas {
            let target = (room.x0 + first_taken_x(&room, room.board_top)) / 2;
            place_wreath(&mut room, &mut out, size, target);
        }
    }
    if mode == Mode::On && !room.cabinet && xmas {
        // The Shelf: the wreath on the free wall right of the cases; the string from its nail out over the screen's edge.
        let target = room.x1 - room.m(60.0);
        place_wreath(&mut room, &mut out, size, target);
    }
    // 3. The board's front face: the garland (Cabinet, Christmas and New Year, On) where it fits, else the string.
    let face = room.face_bottom - room.board_top;
    let garland = mode == Mode::On && room.cabinet && xmas && garland(&room, &mut out, size(Piece::Garland), size(Piece::Bow), face);
    if !garland && (room.cabinet || !out.items.iter().any(|p| matches!(p, Placed::Ribbon { .. }))) {
        string_on_face(&room, &mut out, face);
    }
    out
}

/// A piece's scales to try: `k`, then one step smaller if that is still 2 or more.
fn smaller(k: i32) -> impl Iterator<Item = i32> {
    let k = k.max(1);
    std::iter::once(k).chain((k > 2).then_some(k - 1))
}

/// The leftmost taken x standing on the board (the console, the TV), or the board's right edge.
fn first_taken_x(room: &Room, board_top: i32) -> i32 {
    room.taken
        .iter()
        .filter(|t| t.bottom() >= board_top - room.m(40.0) && t.y < board_top && t.x > room.x0)
        .map(|t| t.x)
        .min()
        .unwrap_or(room.x1)
}

/// A free spot on the board top for a `w` x `h` piece, as far right as possible but left of `right_edge`.
fn stand_left_of(room: &Room, w: i32, h: i32, right_edge: i32, soft: bool) -> Option<Rect> {
    let margin = room.m(8.0);
    let mut x = right_edge - w;
    while x >= room.x0 + margin {
        let foot = if room.stand != 0 { room.stand } else { room.board_top };
        let r = Rect::new(x, foot - h, w, h);
        if room.free(&r, margin, soft) {
            return Some(r);
        }
        x -= room.m(4.0).max(2);
    }
    None
}

/// The wreath (else the small one, else nothing) on the free wall nearest `target_x`, on a nail with its ribbon, with
/// its own small lamps, always clear of where a case out may stand (`Room::soft`): a case out at rest would hide half
/// of it. Where the wall keeps room only over the console (between the era rooms' rail and the console), it may hang
/// closer to what is around it ([`TIGHT`]); with no room even then the wall stays bare.
fn place_wreath(room: &mut Room, out: &mut Layout, size: &dyn Fn(Piece) -> (i32, i32), target_x: i32) {
    for margin in [10.0, TIGHT] {
        if wreath_at(room, out, size, target_x, margin) {
            return;
        }
    }
}

/// The wreath's gap to what is around it, in 768-line pixels, where the usual 10 leaves no room: the rail's, the
/// console's and the case out's places already keep their own gaps, so it never touches them.
const TIGHT: f32 = 3.0;

/// [`place_wreath`] once, `margin` (768-line pixels) clear of everything taken and of `room.soft`: whether it hung it.
fn wreath_at(room: &mut Room, out: &mut Layout, size: &dyn Fn(Piece) -> (i32, i32), target_x: i32, margin: f32) -> bool {
    let gap = room.board_top - room.wall_top;
    // each at the largest scale up to the room's that leaves a fifth of the wall free, then one step smaller
    let k_fit = |h0: i32| {
        let mut k = room.k.max(1);
        while k > 1 && (h0 * k) as f32 > gap as f32 * 0.8 {
            k -= 1;
        }
        k
    };
    let tries: Vec<(Piece, i32)> = [Piece::Wreath, Piece::WreathSmall].into_iter().flat_map(|p| smaller(k_fit(size(p).1)).map(move |k| (p, k))).collect();
    for (piece, k) in tries {
        let (w0, h0) = size(piece);
        let (w, h) = (w0 * k, h0 * k);
        let hang = room.m(16.0);
        let margin = room.m(margin);
        let mut best: Option<(i32, Rect)> = None;
        let mid = room.wall_top + (gap as f32 * 0.45) as i32;
        let step = room.m(3.0).max(2);
        let mut y = room.wall_top;
        while y + hang + h < room.board_top {
            let mut x = room.x0;
            while x + w < room.x1 {
                let r = Rect::new(x, y, w, h + hang);
                if room.free(&r, margin, true) {
                    let score = (y + hang + h / 2 - mid).abs() + (x + w / 2 - target_x).abs() / 2;
                    if best.map_or(true, |b| score < b.0) {
                        best = Some((score, r));
                    }
                }
                x += step;
            }
            y += step;
        }
        if let Some((_, r)) = best {
            let (x, y) = (r.x, r.y + hang);
            out.items.push(Placed::Ribbon { nx: x + w / 2, ny: r.y + room.m(2.0), x, w, y, k });
            out.items.push(Placed::Sprite { piece, x, y, k });
            // its lamps: a ring of small warm bulbs in the greenery
            let (cx, cy, rx, ry) = (x as f32 + w as f32 / 2.0, y as f32 + h as f32 * 0.47, w as f32 * 0.36, h as f32 * 0.36);
            for i in 0..12 {
                let a = i as f32 / 12.0 * std::f32::consts::TAU + 0.2;
                out.glows.push(Glow { x: (cx + rx * a.cos()) as i32, y: (cy + ry * a.sin()) as i32, strength: 0.8, flame: false });
            }
            room.taken.push(r);
            return true;
        }
    }
    false
}

/// Four swags with five bows on the board's front face, all of it on the face: nothing hangs below the board, so a
/// shelf sunk behind the top board (`SINK_MAX_SHARE`) is never covered. False when the face is too thin for the garland
/// (then the string goes there instead).
fn garland(room: &Room, out: &mut Layout, (_gw, gh0): (i32, i32), (bw, bh): (i32, i32), face: i32) -> bool {
    let mut k = room.k.max(1);
    while k > 1 && gh0 * k + room.m(4.0) > face {
        k -= 1;
    }
    let gh = gh0 * k;
    let inset = room.m(2.0).max(1);
    if gh + 2 * inset > face {
        return false;
    }
    // the deepest sag that keeps the swag on the face
    let sag = (face - gh - 2 * inset).min((face as f32 * 0.35) as i32).max(0);
    let y = room.board_top + inset;
    let bk = (k - 1).max(1);
    let (mut bw, mut bh) = (bw * bk, bh * bk);
    if bh > face - inset {
        // the bow never taller than the face
        bw = bw * (face - inset) / bh;
        bh = face - inset;
    }
    // the end bows wholly on the board, not over its pillars (2-4 px past them)
    let end = room.m(6.0).max(bw / 2 + 1);
    let (x0, x1) = (room.x0 + end, room.x1 - end);
    let n = 4;
    if x1 - x0 < 4 * n {
        // a board too short for four swags between its end bows: the string instead
        return false;
    }
    let seg = (x1 - x0) / n;
    for i in 0..n {
        let (sx0, sx1) = (x0 + i * seg, if i == n - 1 { x1 } else { x0 + (i + 1) * seg });
        out.items.push(Placed::Swag { x0: sx0, x1: sx1, y, sag, k });
        // its bulbs woven in along the swag (every ~9 art pixels)
        let step = (9 * k).max(6);
        let mut x = sx0 + step / 2;
        while x < sx1 - step / 3 {
            let u = (x - sx0) as f32 / (sx1 - sx0) as f32;
            let dy = (sag as f32 * 4.0 * u * (1.0 - u)) as i32;
            out.glows.push(Glow { x, y: y + gh / 2 + dy, strength: 1.0, flame: false });
            x += step;
        }
    }
    let by = room.board_top + ((face - bh) / 2).max(0);
    for i in 0..=n {
        let tx = if i == n { x1 } else { x0 + i * seg };
        out.items.push(Placed::Sprite { piece: Piece::Bow, x: tx - bw / 2, y: by, k: -bh });
    }
    true
}

/// The plain string of warm bulbs pinned along the board's front face; on the Shelf's thin plank just under its top
/// edge (under the white selection bar). The face is free in every state, so it always fits.
fn string_on_face(room: &Room, out: &mut Layout, face: i32) {
    if let Some((limit, px)) = room.hang {
        // seven spans, fourteen bulbs across the plank; each bulb 4 screen pixels tall with a 1-pixel halo, the wire on the
        // plank's lower edge (or higher where the hint bar leaves less room), sagging up to 3 screen pixels
        let px = px.max(1);
        let (x0, x1) = (room.x0 + room.m(8.0), room.x1 - room.m(8.0));
        let span = (x1 - x0) / 7;
        if span < 4 * px {
            return;
        }
        let need = 4 * px + px;
        let y = (room.face_bottom - px).min(limit - need - px);
        let sag = (limit - need - y).clamp(0, 3 * px);
        out.items.push(Placed::Hang { x0, x1, y, span, sag, k: px });
        return;
    }
    // bulbs (4 art pixels long) that fit the face: one step smaller on a face too thin for them at the room's scale
    let k = room.k.max(1).min(((face - 1) / 4).max(1));
    let thin = face < room.m(24.0);
    let spans = if room.cabinet { 6 } else { 8 };
    let (x0, x1) = (room.x0 + room.m(8.0), room.x1 - room.m(8.0));
    let span = (x1 - x0) / spans;
    if span < 4 {
        return; // a board too narrow for a string
    }
    // On the thin plank the bulbs (4 art pixels long) must stay on it: pinned just under its top (the selection's bar),
    // sagging only as far as that leaves room.
    let y = room.board_top + if thin { 1 } else { face / 4 };
    // the lowest bulb (its foot 4 art pixels under the wire) ends on the face, never under it
    let sag = if thin { (face - 2 - 4 * k).max(0) } else { ((face as f32 * 0.55) as i32).min(face - face / 4 - 4 * k - 1).max(0) };
    out.items.push(Placed::String { x0, x1, y, span, sag, k });
    let step = (12.0 * room.s.max(0.75)) as i32;
    let mut x = x0 + step / 2;
    while x < x1 {
        let u = ((x - x0) % span) as f32 / span as f32;
        out.glows.push(Glow { x, y: y + (sag as f32 * 4.0 * u * (1.0 - u)) as i32 + 2 * k, strength: if room.cabinet { 1.4 } else { 1.2 }, flame: false });
        x += step;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(p: Piece) -> (i32, i32) {
        match p {
            Piece::Garland => (178, 18),
            Piece::Bow => (26, 21),
            Piece::Wreath => (62, 68),
            Piece::WreathSmall => (34, 36),
            Piece::Advent => (48, 34),
            Piece::Sparkler => (26, 38),
            Piece::SnowGlobe => (32, 35),
            Piece::PineconeCandle => (36, 28),
        }
    }

    /// The 1024x768 Cabinet of the mockups: board at 424..464, header text above 180, console and TV on the board.
    fn cabinet(cases: &[Rect]) -> Room {
        let mut taken = vec![
            Rect::new(40, 20, 940, 160), // header text blocks
            Rect::new(566, 330, 170, 94), // console + controller
            Rect::new(745, 230, 205, 194), // TV
            Rect::new(90, 690, 900, 70),  // hint bar
        ];
        taken.extend_from_slice(cases);
        Room { cabinet: true, x0: 16, x1: 1007, board_top: 424, face_bottom: 464, stand: 0, wall_top: 180, k: 2, s: 1.0, taken, soft: Vec::new(), hang: None }
    }

    fn rect_of(p: &Placed, size: &dyn Fn(Piece) -> (i32, i32)) -> Rect {
        match *p {
            Placed::Sprite { piece, x, y, k } => {
                let (w, h) = size(piece);
                if k < 0 { Rect::new(x, y, w * -k / h, -k) } else { Rect::new(x, y, w * k, h * k) }
            }
            Placed::Swag { x0, x1, y, sag, k } => Rect::new(x0, y, x1 - x0, 18 * k + sag),
            Placed::Ribbon { nx, ny, y, .. } => Rect::new(nx - 1, ny, 2, y - ny),
            Placed::String { x0, x1, y, sag, k, .. } | Placed::Hang { x0, x1, y, sag, k, .. } => Rect::new(x0, y, x1 - x0, sag + 4 * k),
        }
    }

    fn assert_clear(room: &Room, l: &Layout) {
        for p in &l.items {
            let r = rect_of(p, &sizes);
            for t in &room.taken {
                assert!(!r.intersects(t), "{p:?} covers {t:?}");
            }
        }
    }

    /// The era room's rail across the wall and the left 30 % where the case out stands on Home (`app_seasons`): the
    /// wreath hangs wholly above or under the rail and right of the case, the board's pieces stand right of it or are left
    /// out, and the garland on the board's face stays whole (06.12.2026, the era rooms' art review).
    #[test]
    fn a_rail_and_the_case_out_keep_the_wreath_and_pieces_clear() {
        for season in [Season::Christmas, Season::NewYear, Season::Winter] {
            let mut room = cabinet(&[]);
            room.taken.push(Rect::new(16, 290, 991, 26)); // the rail
            room.taken.push(Rect::new(16, 0, 307 - 16, 404)); // the case out's place
            let l = layout(&room, season, Mode::On, &sizes);
            assert_clear(&room, &l);
            // the wall's and the board top's pieces (the bows sit on the garland, on the face)
            for p in &l.items {
                let r = rect_of(p, &sizes);
                if matches!(p, Placed::Sprite { .. }) && r.y + r.h <= room.board_top {
                    assert!(r.x >= 307, "{season:?}: {p:?} stands where the case out hides it");
                }
            }
            if season != Season::Winter {
                assert!(l.items.iter().any(|p| matches!(p, Placed::Swag { .. })), "{season:?}: the garland stays on the face");
            }
        }
    }

    /// A short free stretch of the board (the era lamp, the case out's place): the advent wreath stands one step smaller
    /// rather than not at all, never under scale 2.
    #[test]
    fn a_short_board_takes_the_advent_wreath_one_step_smaller() {
        let mut room = cabinet(&[]);
        room.k = 3;
        room.taken.push(Rect::new(16, 0, 400 - 16, 404)); // free from 400 to the console's 566
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert_clear(&room, &l);
        let advent = l.items.iter().find_map(|p| match *p {
            Placed::Sprite { piece: Piece::Advent, k, .. } => Some(k),
            _ => None,
        });
        assert_eq!(advent, Some(2), "{:?}", l.items);
        room.k = 2;
        room.taken.push(Rect::new(16, 0, 470 - 16, 404)); // too short even at 2: left out, not smaller
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert!(!l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Advent, .. })), "{:?}", l.items);
    }

    /// The garland's bows stand wholly on the board, its two end bows too: nothing over the cabinet's pillars.
    #[test]
    fn the_end_bows_stay_on_the_board() {
        let room = cabinet(&[]);
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        let bows: Vec<Rect> = l.items.iter().filter(|p| matches!(p, Placed::Sprite { piece: Piece::Bow, .. })).map(|p| rect_of(p, &sizes)).collect();
        assert_eq!(bows.len(), 5, "{:?}", l.items);
        assert!(bows.iter().all(|r| r.x >= room.x0 && r.x + r.w <= room.x1), "{bows:?}");
    }

    #[test]
    fn seasons_follow_the_calendar() {
        assert_eq!(season_on(11, 30), None);
        assert_eq!(season_on(12, 1), Some(Season::Christmas));
        assert_eq!(season_on(12, 26), Some(Season::Christmas));
        assert_eq!(season_on(12, 27), Some(Season::NewYear));
        assert_eq!(season_on(1, 6), Some(Season::NewYear));
        assert_eq!(season_on(1, 7), Some(Season::Winter));
        assert_eq!(season_on(2, 29), Some(Season::Winter));
        assert_eq!(season_on(3, 1), None);
    }

    #[test]
    fn modes_round_trip_and_unknown_is_off() {
        for m in Mode::ALL {
            assert_eq!(Mode::from_key(m.key()), m);
            assert_eq!(Mode::from_index(m.index()), m);
        }
        assert_eq!(Mode::from_key(""), Mode::Off);
        assert_eq!(Mode::from_key("yes"), Mode::Off);
        assert_eq!(Mode::default(), Mode::Off);
    }

    #[test]
    fn off_places_nothing() {
        let room = cabinet(&[]);
        assert_eq!(layout(&room, Season::Christmas, Mode::Off, &sizes), Layout::default());
    }

    #[test]
    fn christmas_cabinet_has_garland_wreath_and_advent_and_covers_nothing() {
        let cases = [Rect::new(58, 480, 220, 196), Rect::new(420, 570, 60, 106)];
        let room = cabinet(&cases);
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert!(l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Advent, .. })));
        assert!(l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath, .. })));
        assert_eq!(l.items.iter().filter(|p| matches!(p, Placed::Swag { .. })).count(), 4);
        assert_eq!(l.items.iter().filter(|p| matches!(p, Placed::Sprite { piece: Piece::Bow, .. })).count(), 5);
        assert_clear(&room, &l);
    }

    #[test]
    fn the_garland_stays_on_the_board_face_so_a_sunk_shelf_is_never_covered() {
        // cases right under the board in every column (a shelf sunk behind the top board)
        let room = cabinet(&[Rect::new(20, 464, 980, 210)]);
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        for p in &l.items {
            if let Placed::Swag { .. } | Placed::Sprite { piece: Piece::Bow, .. } = p {
                let r = rect_of(p, &sizes);
                assert!(r.y >= room.board_top && r.bottom() <= room.face_bottom, "{p:?} leaves the face");
            }
        }
        assert_eq!(l.items.iter().filter(|p| matches!(p, Placed::Swag { .. })).count(), 4);
        assert_clear(&room, &l);
    }

    #[test]
    fn a_thin_board_gets_the_string_instead() {
        let mut room = cabinet(&[]);
        room.face_bottom = room.board_top + 12; // thinner than the garland at any scale
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert!(!l.items.iter().any(|p| matches!(p, Placed::Swag { .. })));
        assert!(l.items.iter().any(|p| matches!(p, Placed::String { .. })));
    }

    #[test]
    fn no_wall_room_leaves_the_wreath_out() {
        let mut room = cabinet(&[]);
        room.taken.push(Rect::new(16, 180, 991, 244)); // the whole wall taken (left of the console, above and beside the TV)
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert!(!l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath | Piece::WreathSmall, .. })));
        assert_clear(&room, &l);
    }

    #[test]
    fn the_same_room_gives_the_same_layout() {
        let room = cabinet(&[Rect::new(58, 480, 220, 196)]);
        assert_eq!(layout(&room, Season::NewYear, Mode::On, &sizes), layout(&room, Season::NewYear, Mode::On, &sizes));
    }

    #[test]
    fn lights_only_is_just_the_string() {
        let room = cabinet(&[]);
        let l = layout(&room, Season::Christmas, Mode::Lights, &sizes);
        assert_eq!(l.items.len(), 1);
        assert!(matches!(l.items[0], Placed::String { .. }));
        assert!(!l.glows.is_empty());
    }

    #[test]
    fn winter_has_no_christmas_pieces() {
        let room = cabinet(&[]);
        let l = layout(&room, Season::Winter, Mode::On, &sizes);
        for p in &l.items {
            assert!(!matches!(p, Placed::Sprite { piece: Piece::Advent | Piece::Wreath | Piece::WreathSmall | Piece::Bow, .. } | Placed::Swag { .. }), "{p:?}");
        }
        assert!(l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::SnowGlobe, .. })));
        assert_clear(&room, &l);
    }

    /// A thin plank on a short screen: the string hangs under its lower edge, fourteen bulbs across, every bulb and its
    /// halo above the hint bar, a soft sag; the face keeps nothing.
    #[test]
    fn a_thin_plank_on_a_short_screen_hangs_the_string_under_it() {
        for room_below in [6, 10, 30] {
            let room = Room {
                cabinet: false, x0: 30, x1: 1250, board_top: 870, face_bottom: 882, stand: 0, wall_top: 380, k: 3, s: 1.25,
                taken: vec![Rect::new(30, 400, 1220, 466), Rect::new(0, 882 + room_below, 1280, 70)],
                soft: Vec::new(),
                hang: Some((882 + room_below, 2)),
            };
            let l = layout(&room, Season::Winter, Mode::Lights, &sizes);
            let Some(&Placed::Hang { x0, x1, y, span, sag, k }) = l.items.iter().find(|p| matches!(p, Placed::Hang { .. })) else {
                panic!("{room_below}: no hanging string: {:?}", l.items)
            };
            assert!(!l.items.iter().any(|p| matches!(p, Placed::String { .. })), "{:?}", l.items);
            assert_eq!(k, 2);
            assert!(y < 882 && y >= 870, "{room_below}: the wire {y} on the plank's lower part");
            assert!(y + sag + 5 * k <= 882 + room_below, "{room_below}: a bulb and its halo reach {} under the hint bar's top", y + sag + 5 * k);
            assert!((12..=16).contains(&(2 * (x1 - x0) / span)), "{room_below}: {} bulbs", 2 * (x1 - x0) / span);
            if room_below >= 10 {
                assert!(sag > 0, "{room_below}: a soft sag where there is room");
            }
        }
    }

    #[test]
    fn full_shelf_keeps_only_the_plank_string() {
        // Shelf: spines over the whole plank (any scroll position), header text down to the spines' top
        let room = Room {
            cabinet: false, x0: 30, x1: 1000, board_top: 686, face_bottom: 702, stand: 0, wall_top: 380, k: 2, s: 1.0,
            taken: vec![Rect::new(30, 400, 970, 286), Rect::new(40, 20, 940, 360)],
            soft: Vec::new(),
            hang: None,
        };
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert_eq!(l.items.len(), 1, "{:?}", l.items);
        assert!(matches!(l.items[0], Placed::String { .. }));
    }

    /// Where a case out may stand (`Room::soft`, the Cabinet's whole showcase left of the console): the wreath hangs over
    /// the console where the wall has room, clear of it; the board's pieces, which have no other place, still stand by the
    /// console (the case passes in front of them). 06.12.2026: the pieces made room for the current shelf's case out and
    /// jumped with every shelf and every case of a mixed one.
    #[test]
    fn where_a_case_out_may_stand_the_wall_keeps_clear_and_the_board_keeps_its_pieces() {
        let mut room = cabinet(&[]);
        room.k = 1;
        room.soft.push(Rect::new(16, 300, 566 - 16 - 10, 124)); // a case out from the left end to the console, 124 high
        let l = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert_clear(&room, &l);
        let wreath = l.items.iter().find_map(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath | Piece::WreathSmall, .. }).then(|| rect_of(p, &sizes)));
        let wreath = wreath.unwrap_or_else(|| panic!("no wreath: {:?}", l.items));
        assert!(!room.soft.iter().any(|s| s.intersects(&wreath)), "the wreath {wreath:?} hangs where the case out stands");
        assert!(l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Advent, .. })), "the advent wreath stays: {:?}", l.items);
        // no wall left outside it: no wreath (a case out at rest would hide half of it), the board's pieces stay, the
        // same every time
        room.soft = vec![Rect::new(16, 180, 991, 244)];
        let a = layout(&room, Season::Christmas, Mode::On, &sizes);
        assert!(!a.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath | Piece::WreathSmall, .. } | Placed::Ribbon { .. })), "{:?}", a.items);
        assert!(a.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Advent, .. })), "the advent wreath stays: {:?}", a.items);
        assert_eq!(a, layout(&room, Season::Christmas, Mode::On, &sizes));
        assert_clear(&room, &a);
    }

    /// The era rooms: the case out may stand anywhere left of the console, the rail runs across the wall, and the wall
    /// left free is the strip between the rail and the console. The wreath never hangs where the case out stands (it hung
    /// half behind the case out at rest in all three era rooms): it hangs in the strip, closer to what is around it,
    /// or the wall stays bare; never across the rail.
    #[test]
    fn the_wreath_never_hangs_where_a_case_out_stands() {
        for k in [1, 2, 3] {
            for strip in [40, 70, 100, 140] {
                let mut room = cabinet(&[]);
                room.k = k;
                let rail = Rect::new(16, 290 - 10, 991, 26);
                room.taken.push(rail);
                // the console's place (with its gap above it) reaches up to `strip` under the rail's band
                room.taken[1] = Rect::new(566 - 12, rail.bottom() + strip, 745 - 566, 424 - rail.bottom() - strip);
                room.soft.push(Rect::new(16, 180, 566 - 16 - 16, 244));
                let l = layout(&room, Season::Christmas, Mode::On, &sizes);
                assert_clear(&room, &l);
                for p in l.items.iter().filter(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath | Piece::WreathSmall, .. } | Placed::Ribbon { .. })) {
                    let r = rect_of(p, &sizes);
                    assert!(!room.soft.iter().any(|s| s.intersects(&r)), "k {k}, strip {strip}: {p:?} hangs where the case out stands");
                }
                if strip >= 100 {
                    assert!(l.items.iter().any(|p| matches!(p, Placed::Sprite { piece: Piece::Wreath | Piece::WreathSmall, .. })), "k {k}, strip {strip}: room for the small wreath over the console, none hung: {:?}", l.items);
                }
            }
        }
    }

    #[test]
    fn flames_sit_on_bright_pixels() {
        for p in Piece::ALL {
            let img = crate::system_art::decode(p.png()).expect("png");
            for &(x, y) in p.flames() {
                let px = img.px[(y * img.w as i32 + x) as usize];
                let (r, g) = ((px >> 16 & 0xff) as i32, (px >> 8 & 0xff) as i32);
                assert!(r > 200 && g > 140 && px >> 24 != 0, "{p:?} flame at ({x},{y}) is {px:08x}");
            }
        }
    }
}
