//! The pause menu (MENU in a game): pocket-ui mini's own look over the game's frozen, dimmed picture. The same
//! letters (Settings > Letters: Retro or Barlow), text size (Normal or Large), colours (Cocoa, Olive, Famicom,
//! Light) and window chrome as the shelf's Settings and button bar (`parity`), on the 750 x 560 layout scaled to the
//! screen (640 x 480 on the Mini Plus).
//!
//! Rows: Continue, Save state, Load state (four slots each, with the picture of the moment and when it was saved),
//! Picture (Aspect, Integer, Full, shown at once behind the menu), Look (including Pixel Transparency on the
//! Game Boy family, previewed behind the menu), Fast-forward (Off, 2x, 3x), Restart and Back to the shelf. A, B
//! and MENU go back to the game from the first page.

use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::palette::Palette;
use pocket_ui::text::{Face, Text};

use super::saves::Slot;
use super::video::{Fit, LookScope, PictureLook};
use crate::core_video::PtStrength;
use crate::input::Key;
use crate::settings::{Settings, Style, TextSize};
use crate::words::t;

/// The 750 x 560 layout's sizes on this screen, with the player's look.
pub struct Look {
    pub w: i32,
    k: f32,
    pub settings: Settings,
    pub text: Text,
}

impl Look {
    pub fn new(w: u32, h: u32, settings: Settings) -> Look {
        let k = (w as f32 / crate::ui::W as f32).min(h as f32 / crate::ui::H as f32);
        let text = match settings.style {
            Style::Retro => Text::retro_only(),
            Style::Barlow => Text::builtin(),
        };
        Look { w: w as i32, k, settings, text }
    }

    pub fn notice(&mut self, c: &mut Canvas, msg: &str) {
        let p = self.pal();
        let px = self.px(21);
        let w = self.text.width(Face::Body, px, msg);
        let x = (self.w - w) / 2;
        c.rect(x - self.s(14), self.s(25), w + self.s(28), self.s(44), p.pill);
        self.text.draw(c, Face::Body, px, x, self.s(54), p.text, msg);
    }

    fn s(&self, v: i32) -> i32 {
        if self.k == 1.0 { v } else { (v as f32 * self.k).round() as i32 }
    }

    fn px(&self, v: u32) -> u32 {
        self.s(v as i32).max(8) as u32
    }

    /// A text size at Settings > Text size, as the shelf grows it (`App::tpx`): Large in Retro one pixel of Departure
    /// Mono more, in Barlow a third more.
    fn tpx(&mut self, face: Face, v: u32) -> u32 {
        let n = self.px(v);
        if self.settings.text_size != TextSize::Large {
            return n;
        }
        match self.settings.style {
            Style::Retro => {
                let unit = (self.text.width(face, n, "M") / 6).max(1) as u32;
                (unit + 1) * 14
            }
            Style::Barlow => (n * 4 + 1) / 3,
        }
    }

    pub fn pal(&self) -> Palette {
        self.settings.colours.palette()
    }

    fn retro(&self) -> bool {
        self.settings.style == Style::Retro
    }

    fn u(&self) -> i32 {
        self.s(2).max(2)
    }

    /// How tall a line of `face` at `px` stands above its baseline (its capitals).
    fn cap(&mut self, face: Face, px: u32) -> i32 {
        self.text.ink_top(face, px, "H").max(1)
    }

    /// Fits the button bar hints into `room`, tightening horizontal padding before dropping lower-priority entries.
    /// Keeps the last entry only when it is the back/cancel action (`B`); otherwise trims from the end.
    pub fn fit_hints(&mut self, keys: &[(&str, String)]) -> (Vec<(String, String)>, i32, i32, i32) {
        let (l, px) = (self.s(28), self.px(21));
        let room = self.w - 2 * l - self.s(8);
        let mut keys: Vec<(String, String)> = keys.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        let presets = [
            (self.s(18), self.s(10), self.s(26)),
            (self.s(14), self.s(8), self.s(18)),
            (self.s(10), self.s(6), self.s(12)),
            (self.s(8), self.s(5), self.s(9)),
        ];
        let total_w = |look: &mut Self, keys: &[(String, String)], pad: i32, gap: i32, after: i32| -> i32 {
            let sum: i32 = keys.iter().map(|(k, w)| look.text.width(Face::Body, px, k) + pad + gap + look.text.width(Face::Body, px, w) + after).sum();
            sum - if keys.is_empty() { 0 } else { after }
        };
        for (pad, gap, after) in presets {
            if total_w(self, &keys, pad, gap, after) <= room {
                return (keys, pad, gap, after);
            }
        }
        let (pad, gap, after) = presets[presets.len() - 1];
        let keep_last = keys.last().is_some_and(|(k, _)| k == "B");
        while keys.len() > 1 && total_w(self, &keys, pad, gap, after) > room {
            if keep_last {
                keys.remove(keys.len() - 2);
            } else {
                keys.pop();
            }
        }
        (keys, pad, gap, after)
    }

    /// The button bar at the bottom, as the shelf's (`App::hints`).
    fn hints(&mut self, c: &mut Canvas, keys: &[(&str, String)]) {
        let p = self.pal();
        let (retro, u) = (self.retro(), self.u());
        let (l, y, h, px) = (self.s(28), self.s(488), self.s(46), self.px(21));
        let (keys, pad, gap, after) = self.fit_hints(keys);
        crate::parity::chrome_panel(c, l - self.s(12), y, self.w - 2 * l + self.s(24), h, self.s(6), u, &p, retro);
        let mut x = l + self.s(4);
        let (chip_y, chip_h, base) = (y + self.s(9), self.s(28), y + self.s(30));
        for (k, what) in &keys {
            let kw = self.text.width(Face::Body, px, k) + pad;
            crate::parity::chrome_keycap(c, x, chip_y, kw, chip_h, self.s(3), u, p.chip, retro);
            self.text.draw(c, Face::Body, px, x + pad / 2, base, p.ink, k);
            x += kw + gap;
            x += self.text.draw(c, Face::Body, px, x, base, p.soft, what) + after;
        }
    }
}

/// The rows of the first page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Continue,
    Save,
    Load,
    Picture,
    Look,
    PtStrength,
    FastForward,
    Brightness,
    Restart,
    Quit,
}

pub const ITEMS: [Item; 9] = [Item::Continue, Item::Save, Item::Load, Item::Picture, Item::Look, Item::FastForward, Item::Brightness, Item::Restart, Item::Quit];
pub const ITEMS_PT: [Item; 10] = [
    Item::Continue,
    Item::Save,
    Item::Load,
    Item::Picture,
    Item::Look,
    Item::PtStrength,
    Item::FastForward,
    Item::Brightness,
    Item::Restart,
    Item::Quit,
];

/// Pause menu rows for the active look and system scope (`Strength` appears directly below `Look`
/// only when `Pixel Transparency` is active).
pub fn items_for(picture_look: PictureLook, scope: LookScope) -> &'static [Item] {
    if picture_look.for_scope(scope) == PictureLook::PixelTransparency {
        &ITEMS_PT
    } else {
        &ITEMS
    }
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Continue => "Continue",
            Item::Save => "Save state",
            Item::Load => "Load state",
            Item::Picture => "Picture",
            Item::Look => "Look",
            Item::PtStrength => "Strength",
            Item::FastForward => "Fast-forward",
            Item::Brightness => "Brightness",
            Item::Restart => "Restart",
            Item::Quit => "Back to the shelf",
        }
    }
}

/// The low-battery notice over the game (`battery::LowWatch`): a small pill with a battery and "9 % · Battery low"
/// in the player's letters and colours, as `Look::notice` paints its notes. Row by row with each row's painted span
/// (`(x0, x1)`: the corners round, the game shows there), so it goes straight into the framebuffer's rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Pill {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    pub spans: Vec<(usize, usize)>,
}

/// The notice's words: the percentage first, then the warning ("Battery low. Please charge." the second time).
pub fn battery_words(percent: u8, urgent: bool) -> String {
    format!("{percent} % · {}", t(if urgent { "Battery low. Please charge." } else { "Battery low" }))
}

impl Look {
    /// The low-battery pill (`Pill`) at this look's size: the letters measured where they really ink, then centred.
    pub fn battery_pill(&mut self, percent: u8, urgent: bool) -> Pill {
        let p = self.pal();
        let msg = battery_words(percent, urgent);
        // The text size's letters, or the Normal ones where Retro's wide Large letters would make it half the screen.
        let mut px = self.tpx(Face::Body, 19);
        if self.text.width(Face::Body, px, &msg) > self.w * 55 / 100 {
            px = self.px(19);
        }
        let tw = self.text.width(Face::Body, px, &msg).max(1);
        // Where the letters ink, drawn once on a scratch page.
        let (sw, sh) = (tw + 4, px as i32 * 3);
        let mut scratch = vec![0u32; (sw * sh) as usize];
        self.text.draw(&mut Canvas::new(&mut scratch, sw as u32, sh as u32), Face::Body, px, 2, px as i32 * 2, 0xffffff, &msg);
        let rows: Vec<i32> = (0..sh).filter(|y| scratch[(y * sw) as usize..((y + 1) * sw) as usize].iter().any(|q| *q != 0)).collect();
        let (top, bottom) = (rows.first().copied().unwrap_or(px as i32), rows.last().copied().unwrap_or(px as i32 * 2));
        let u = self.s(2).max(2);
        let pad = self.s(12);
        let (bw, bh) = (self.s(22).max(6 * u), (bottom - top + 1).clamp(4 * u, self.s(14).max(6 * u)));
        let ink_h = (bottom - top + 1).max(bh);
        let h = ink_h + 2 * self.s(9);
        let w = pad + bw + u + self.s(10) + tw + pad;
        let mut buf = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        c.rect(0, 0, w, h, mix(p.pill, p.text, 90));
        c.rect(u / 2 + 1, u / 2 + 1, w - 2 * (u / 2 + 1), h - 2 * (u / 2 + 1), p.pill);
        // The battery: an outline, its tip, a fill as full as the charge (at least a sliver), warm red when urgent.
        let (bx, by) = (pad, (h - bh) / 2);
        c.rect(bx, by, bw, bh, p.text);
        c.rect(bx + u, by + u, bw - 2 * u, bh - 2 * u, p.pill);
        c.rect(bx + bw, by + bh / 2 - bh / 4, u, (bh / 2).max(u), p.text);
        let inner = bw - 4 * u;
        let fill = (inner * i32::from(percent.min(100)) / 100).max(u);
        c.rect(bx + 2 * u, by + 2 * u, fill, bh - 4 * u, if urgent { 0xd8402c } else { p.amber });
        let base = (h - ink_h) / 2 + (px as i32 * 2 - top);
        self.text.draw(&mut c, Face::Body, px, bx + bw + u + self.s(10), base, p.text, &msg);
        // Rounded corners: the outermost rows leave their ends to the game.
        let r = u as usize;
        let spans = (0..h as usize)
            .map(|y| {
                let inset = if y < r || y + r >= h as usize { r } else { 0 };
                (inset, w as usize - inset)
            })
            .collect();
        Pill { w: w as usize, h: h as usize, px: buf, spans }
    }
}

/// Live device status displayed in the pause header and brightness row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub battery: Option<crate::battery::Charge>,
    pub clock: String,
    pub brightness: Option<u8>,
}

/// Formats the pause header's top-right status beside "Paused" (e.g. `"Paused · 73% · 14:55"`).
pub fn status_line(battery: Option<crate::battery::Charge>, clock: &str) -> String {
    let mut out = t("Paused");
    if let Some(b) = battery {
        out.push_str(" · ");
        out.push_str(&format!("{}%", b.percent));
        if b.charging {
            out.push('+');
        }
    }
    if !clock.is_empty() {
        out.push_str(" · ");
        out.push_str(clock);
    }
    out
}

/// Fast-forward's choices: off, twice or three times as fast.
pub const SPEEDS: [u8; 3] = [1, 2, 3];

pub fn speed_name(n: u8) -> String {
    if n <= 1 { t("Off") } else { format!("{n}x") }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Main(usize),
    /// The four slots, to save into (`save`) or load from; the slot chosen (0 to 3).
    Slots { save: bool, at: usize },
}

/// What a button in the menu asks of the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    None,
    /// Painted again (the choice moved).
    Moved,
    Resume,
    SaveSlot(u8),
    LoadSlot(u8),
    Fit(Fit),
    Look(PictureLook),
    PtStrength(PtStrength),
    Speed(u8),
    Brightness(i8),
    Restart,
    Quit,
}

pub struct Pause {
    confirm: bool,
    pub view: View,
    pub slots: Vec<Slot>,
    /// A line over the rows for a moment ("Saved · Slot 1"), or why something did not work.
    pub note: Option<String>,
    /// The game's "Where was I?" line (`whereami`), under the rows: read when the menu opens.
    pub where_line: Option<String>,
}

impl Pause {
    pub fn new(slots: Vec<Slot>) -> Pause {
        Pause {
            confirm: false,
            view: View::Main(0),
            slots,
            note: None,
            where_line: None,
        }
    }

    pub fn cancel_confirmation(&mut self) {
        if std::mem::take(&mut self.confirm) {
            self.note = None;
        }
    }

    pub fn confirming_restart(&self) -> bool {
        self.confirm && matches!(self.view, View::Main(_))
    }

    /// One button. `fit`, `picture_look`, `pt_strength`, `speed`: what is in use now (Left and Right change them).
    pub fn key(&mut self, k: Key, fit: Fit, picture_look: PictureLook, pt_strength: PtStrength, scope: LookScope, speed: u8) -> Action {
        match self.view {
            View::Main(r) => {
                let items = items_for(picture_look, scope);
                let r = r.min(items.len() - 1);
                let item = items[r];
                let confirm = std::mem::take(&mut self.confirm);
                if confirm {
                    self.note = None;
                }
                match k {
                    Key::Up | Key::Down => {
                        let d = if k == Key::Up { -1 } else { 1 };
                        self.view = View::Main((r as i32 + d).rem_euclid(items.len() as i32) as usize);
                        self.note = None;
                        Action::Moved
                    }
                    Key::B | Key::Menu if confirm => Action::Moved,
                    Key::B | Key::Menu => Action::Resume,
                    Key::Left | Key::Right if item == Item::Picture => Action::Fit(fit.step(if k == Key::Left { -1 } else { 1 })),
                    Key::Left | Key::Right if item == Item::Look => Action::Look(picture_look.step_for(if k == Key::Left { -1 } else { 1 }, scope)),
                    Key::Left | Key::Right if item == Item::PtStrength => Action::PtStrength(pt_strength.step(if k == Key::Left { -1 } else { 1 })),
                    Key::Left | Key::Right if item == Item::FastForward => {
                        let at = SPEEDS.iter().position(|s| *s == speed).unwrap_or(0) as i32;
                        Action::Speed(SPEEDS[(at + if k == Key::Left { -1 } else { 1 }).rem_euclid(3) as usize])
                    }
                    Key::Left | Key::Right if item == Item::Brightness => Action::Brightness(if k == Key::Left { -1 } else { 1 }),
                    Key::A => match item {
                        Item::Continue => Action::Resume,
                        Item::Save | Item::Load => {
                            let save = item == Item::Save;
                            // Loading starts on the newest slot; saving on the first empty one (else wait for a direction).
                            let at = if save {
                                self.slots.iter().position(|s| !s.protected && s.when.is_none()).unwrap_or(self.slots.len())
                            } else {
                                self.newest().unwrap_or(0)
                            };
                            self.view = View::Slots { save, at };
                            self.note = None;
                            Action::Moved
                        }
                        Item::Picture => Action::Fit(fit.step(1)),
                        Item::Look => Action::Look(picture_look.step_for(1, scope)),
                        Item::PtStrength => Action::PtStrength(pt_strength.step(1)),
                        Item::FastForward => {
                            let at = SPEEDS.iter().position(|s| *s == speed).unwrap_or(0);
                            Action::Speed(SPEEDS[(at + 1) % 3])
                        }
                        Item::Brightness => Action::Brightness(1),
                        Item::Restart if !confirm => {
                            self.confirm = true;
                            self.note = Some(t("Restart? Press A"));
                            Action::Moved
                        }
                        Item::Restart => Action::Restart,
                        Item::Quit => Action::Quit,
                    },
                    _ if confirm => Action::Moved,
                    _ => Action::None,
                }
            }
            View::Slots { save, at } => {
                let n = self.slots.len().max(1);
                let confirm = std::mem::take(&mut self.confirm);
                if confirm {
                    self.note = None;
                }
                if at >= n && matches!(k, Key::Left | Key::Right | Key::Up | Key::Down) {
                    self.view = View::Slots { save, at: 0 };
                    return Action::Moved;
                }
                let moved = |to: usize| (to != at).then_some(to);
                let to = match k {
                    Key::Left => moved(if at % 2 == 1 { at - 1 } else { at }),
                    Key::Right => moved(if at % 2 == 0 && at + 1 < n { at + 1 } else { at }),
                    Key::Up => moved(if at >= 2 { at - 2 } else { at }),
                    Key::Down => moved(if at + 2 < n { at + 2 } else { at }),
                    _ => None,
                };
                if let Some(to) = to {
                    self.view = View::Slots { save, at: to };
                    return Action::Moved;
                }
                match k {
                    Key::B | Key::Menu => {
                        self.view = View::Main(if save { 1 } else { 2 });
                        self.note = None;
                        Action::Moved
                    }
                    Key::A if at >= self.slots.len() => Action::None,
                    Key::A if self.slots[at].protected => {
                        self.note = Some(t(if save { "Read only" } else { "Not loaded" }));
                        Action::Moved
                    }
                    Key::A if save && self.slots[at].when.is_some() && !confirm => {
                        self.confirm = true;
                        self.note = Some(t("Replace? Press A"));
                        Action::Moved
                    }
                    Key::A if save => Action::SaveSlot(at as u8 + 1),
                    Key::A if self.slots.get(at).is_some_and(|s| s.when.is_some()) => Action::LoadSlot(at as u8 + 1),
                    _ => Action::None,
                }
            }
        }
    }

    fn newest(&self) -> Option<usize> {
        self.slots.iter().enumerate().filter(|(_, s)| s.when.is_some()).max_by_key(|(_, s)| s.when).map(|(i, _)| i)
    }
}

/// The game's picture dimmed under the menu: toward the page's colour (a light page's darkened), so the card stands
/// out in every palette and the game stays recognisable behind it.
pub fn dim(px: &mut [u32], p: &Palette) {
    let to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 150) } else { p.void };
    pocket_ui::gfx::mix_run(px, to, 170);
}

/// The menu over `c` (the dimmed game is already there).
#[allow(clippy::too_many_arguments)]
pub fn paint(look: &mut Look, c: &mut Canvas, pause: &Pause, title: &str, fit: Fit, picture_look: PictureLook, pt_strength: PtStrength, scope: LookScope, speed: u8, rewind_depth: usize, status: &Status) {
    match pause.view {
        View::Main(r) => paint_main(look, c, pause, r, title, fit, picture_look, pt_strength, scope, speed, rewind_depth, status),
        View::Slots { save, at } => paint_slots(look, c, pause, save, at),
    }
}

/// Quiet reminder line inside the pause card naming the in-game MENU chords so nobody tries them while paused.
pub fn in_game_shortcut_line(rewind_depth: usize) -> String {
    if rewind_depth > 0 {
        format!("{} MENU+L2 {} · MENU+R2 {}", t("In game:"), t("Rewind"), t("Fast-forward"))
    } else {
        format!("{} MENU+R2 {}", t("In game:"), t("Fast-forward"))
    }
}

/// The button bar of the "Where was I?" keyboard (`Look::note_keyboard`): START right after A, so a narrow bar drops
/// Symbols and Shift first, never the way to keep the line.
pub fn note_keyboard_hints(empty: bool) -> Vec<(&'static str, String)> {
    vec![("A", t("Type")), ("START", t("Save")), ("B", t(if empty { "Back" } else { "Delete" })), ("X", t("Shift")), ("Y", t("Symbols"))]
}

/// Footer bar buttons for the pause menu's main page (only actions that work right now inside pause).
pub fn main_hints(confirming_restart: bool) -> Vec<(&'static str, String)> {
    if confirming_restart {
        vec![("A", t("Restart")), ("B", t("Cancel"))]
    } else {
        vec![("Y", t("Guide")), ("SELECT", t("Games")), ("X", t("Note")), ("B", t("Continue"))]
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_main(look: &mut Look, c: &mut Canvas, pause: &Pause, r: usize, title: &str, fit: Fit, picture_look: PictureLook, pt_strength: PtStrength, scope: LookScope, speed: u8, rewind_depth: usize, status: &Status) {
    let p = look.pal();
    let (retro, u) = (look.retro(), look.u());
    let large = look.settings.text_size == TextSize::Large;
    let (status_px, name_px, value_px, title_px) = (look.px(19), look.tpx(Face::Body, 23), look.tpx(Face::Body, 21), look.tpx(Face::Title, 28));
    let pad = if large { look.s(14) } else { look.s(18) };
    let top = look.s(18);
    let bottom = look.s(478);
    let pic_look = picture_look.for_scope(scope);
    let items = items_for(picture_look, scope);
    let r = r.min(items.len() - 1);
    let has_pt = pic_look == PictureLook::PixelTransparency;
    let bright_val = match status.brightness {
        Some(l) => format!("< {l} / 10 >"),
        None => t("Not here"),
    };
    let values = [
        format!("< {} >", t(fit.name())),
        format!("< {} >", t(pic_look.name())),
        format!("< {} >", t(pt_strength.name())),
        format!("< {} >", speed_name(speed)),
        bright_val,
    ];
    let shortcut_line = in_game_shortcut_line(rewind_depth);
    // As wide as the longest row or in-game shortcut strip needs (Large letters need more), at least 470, at most screen.
    let longest_label = items.iter().map(|i| look.text.width(Face::Body, name_px, &t(i.label()))).max().unwrap_or(0);
    let pt_values = if has_pt { &PtStrength::ALL[..] } else { &[] };
    let longest_value = Fit::ALL
        .iter()
        .map(|f| format!("< {} >", t(f.name())))
        .chain(PictureLook::choices_for(scope).iter().map(|l| format!("< {} >", t(l.name()))))
        .chain(pt_values.iter().map(|s| format!("< {} >", t(s.name()))))
        .chain(SPEEDS.iter().map(|s| format!("< {} >", speed_name(*s))))
        .chain(["< 10 / 10 >".to_string(), t("Not here")])
        .map(|v| look.text.width(Face::Body, value_px, &v))
        .max()
        .unwrap_or(0);
    let shortcut_need = look.text.width(Face::Body, status_px, &shortcut_line) + 2 * pad + look.s(24);
    let need = (longest_label + longest_value + 2 * pad + look.s(64)).max(shortcut_need);
    let cw = need.clamp(look.s(470), look.w - 2 * look.s(24));
    let cx = (look.w - cw) / 2;
    let inner = cw - 2 * pad - look.s(12);
    // Step down the quiet in-game shortcut strip cleanly if needed (whole 14 px grid in Retro) so it never truncates.
    let mut strip_px = status_px;
    if look.text.width(Face::Body, strip_px, &shortcut_line) > inner {
        if retro {
            strip_px = 14;
        } else {
            while strip_px > 12 && look.text.width(Face::Body, strip_px, &shortcut_line) > inner {
                strip_px -= 1;
            }
        }
    }
    // The header: the game's name on the left, and live "Paused · 73% · 14:55" (or note) on the right.
    let title_cap = look.cap(Face::Title, title_px);
    let head = pad + title_cap + if large { look.s(10) } else { look.s(14) };
    let strip_cap = look.cap(Face::Body, strip_px);
    // The game's "Where was I?" line over the shortcut strip, in the strip's letters (one line, cut at the card).
    let where_line = pause.where_line.as_deref().map(|l| look.text.fit(Face::Body, strip_px, &crate::whereami::shown(l), inner));
    let where_h = where_line.as_ref().map_or(0, |_| strip_cap + look.s(10));
    let strip_h = look.s(12) + strip_cap + look.s(6) + where_h;
    // The rows: compact pitch that keeps all rows + in-game shortcut strip crisp with zero overflow on 640x480 Large.
    let name_cap = look.cap(Face::Body, name_px);
    let grown = look.s(42).max(name_cap * 2 + look.s(8));
    let room = bottom - top - head - strip_h - pad;
    let pitch = grown.min(room / items.len() as i32);
    let ch = head + pitch * items.len() as i32 + strip_h + pad;
    let cy = top + ((bottom - top - ch) / 2).max(0);
    crate::parity::chrome_panel(c, cx, cy, cw, ch, look.s(8), u, &p, retro);
    let lx = cx + pad + look.s(6);
    let quiet_raw = pause.note.clone().unwrap_or_else(|| status_line(status.battery, &status.clock));
    let max_qw = (inner * 3 / 5).max(inner / 2);
    let qw = look.text.width(Face::Body, status_px, &quiet_raw).min(max_qw);
    let quiet = look.text.fit(Face::Body, status_px, &quiet_raw, qw);
    let base = cy + pad + title_cap;
    look.text.draw_right(c, Face::Body, status_px, cx + cw - pad - look.s(6), base, if pause.note.is_some() { p.amber } else { p.quiet }, &quiet);
    let name_room = (inner - qw - look.s(14)).max(40);
    let name = look.text.fit(Face::Title, title_px, title, name_room);
    look.text.draw(c, Face::Title, title_px, lx, base, p.text, &name);
    let mut y = cy + head;
    let row_gap = look.s(3).max(2);
    for (i, item) in items.iter().enumerate() {
        let chosen = i == r;
        let row_h = (pitch - row_gap).max(name_cap + 2);
        if chosen {
            crate::parity::chrome_select(c, cx + pad, y, cw - 2 * pad, row_h, look.s(6), u, p.chip, p.ink, retro, true);
        }
        let base = y + (row_h + name_cap) / 2;
        let disabled = *item == Item::Brightness && status.brightness.is_none();
        let ink = if chosen { p.ink } else if disabled { p.quiet } else { p.text };
        let value = match item {
            Item::Picture => Some(&values[0]),
            Item::Look => Some(&values[1]),
            Item::PtStrength => Some(&values[2]),
            Item::FastForward => Some(&values[3]),
            Item::Brightness => Some(&values[4]),
            _ => None,
        };
        let vw = value.map_or(0, |v| look.text.width(Face::Body, value_px, v) + look.s(16));
        let label = look.text.fit(Face::Body, name_px, &t(item.label()), (inner - vw - look.s(18)).max(40));
        look.text.draw(c, Face::Body, name_px, lx + look.s(18), base, ink, &label);
        if let Some(v) = value {
            let v_ink = if chosen { p.ink } else if disabled { p.quiet } else { p.amber };
            look.text.draw_right(c, Face::Body, value_px, cx + cw - pad - look.s(10), base, v_ink, v);
        }
        y += pitch;
    }
    let sep_y = y + look.s(3);
    c.rect(cx + pad, sep_y, cw - 2 * pad, look.s(1).max(1), p.band);
    let mut strip_y = sep_y + look.s(8) + strip_cap;
    if let Some(line) = &where_line {
        let lw = look.text.width(Face::Body, strip_px, line);
        look.text.draw(c, Face::Body, strip_px, cx + (cw - lw) / 2, strip_y, p.amber, line);
        strip_y += where_h;
    }
    // Keep both button combinations and their actions intact on narrow panels.
    let shortcut = if look.text.width(Face::Body, strip_px, &shortcut_line) > inner {
        shortcut_line.strip_prefix(&t("In game:")).unwrap_or(&shortcut_line).trim_start()
    } else {
        &shortcut_line
    };
    let fitted_shortcut = look.text.fit(Face::Body, strip_px, shortcut, inner);
    let sw = look.text.width(Face::Body, strip_px, &fitted_shortcut);
    let sx = cx + (cw - sw) / 2;
    look.text.draw(c, Face::Body, strip_px, sx, strip_y, p.quiet, &fitted_shortcut);
    let hints = main_hints(pause.confirming_restart());
    look.hints(c, &hints);
}

fn paint_slots(look: &mut Look, c: &mut Canvas, pause: &Pause, save: bool, at: usize) {
    let p = look.pal();
    let (retro, u) = (look.retro(), look.u());
    let (small, label_px, title_px) = (look.tpx(Face::Body, 19), look.tpx(Face::Body, 22), look.tpx(Face::Title, 28));
    let (cx, cw) = (look.s(40), look.w - 2 * look.s(40));
    let (cy, ch) = (look.s(18), look.s(458));
    let pad = look.s(16);
    crate::parity::chrome_panel(c, cx, cy, cw, ch, look.s(8), u, &p, retro);
    let title_cap = look.cap(Face::Title, title_px);
    let heading = t(if save { "Save state" } else { "Load state" });
    let lx = cx + pad + look.s(6);
    let hw = look.text.draw(c, Face::Title, title_px, lx, cy + pad + title_cap, p.text, &heading);
    if let Some(note) = &pause.note {
        let note = look.text.fit(Face::Body, small, note, cw - hw - 3 * pad - look.s(24));
        look.text.draw_right(c, Face::Body, small, cx + cw - pad - look.s(6), cy + pad + title_cap, p.amber, &note);
    }
    // Two by two: each slot its picture, its number and when it was saved.
    let gx = look.s(12);
    let grid_top = cy + pad + title_cap + look.s(16);
    let grid_h = cy + ch - pad - grid_top;
    let cell_w = (cw - 2 * pad - gx) / 2;
    let cell_h = (grid_h - gx) / 2;
    let (label_cap, small_cap) = (look.cap(Face::Body, label_px), look.cap(Face::Body, small));
    let lines = label_cap + look.s(8) + small_cap + look.s(10);
    for (i, slot) in pause.slots.iter().enumerate().take(4) {
        let (col, row) = ((i % 2) as i32, (i / 2) as i32);
        let x = cx + pad + col * (cell_w + gx);
        let y = grid_top + row * (cell_h + gx);
        let chosen = i == at;
        if chosen {
            crate::parity::chrome_select(c, x, y, cell_w, cell_h, look.s(6), u, p.chip, p.ink, retro, false);
        }
        let inset = look.s(8);
        let (bx, by, bw, bh) = (x + inset, y + inset, cell_w - 2 * inset, cell_h - 2 * inset - lines);
        c.rect(bx, by, bw, bh, mix(p.void, 0x000000, 60));
        match &slot.thumb {
            Some(th) => blit_fit(c, th, bx, by, bw, bh),
            None => {
                let empty = t(if slot.protected {
                    "Read only"
                } else if slot.when.is_some() {
                    "No picture"
                } else {
                    "Empty"
                });
                let w = look.text.width(Face::Body, small, &empty);
                look.text.draw(c, Face::Body, small, bx + (bw - w) / 2, by + (bh + small_cap) / 2, p.quiet, &empty);
            }
        }
        c.frame(bx, by, bw, bh, look.s(2).max(1), if chosen { p.ink } else { p.band });
        let base = by + bh + look.s(8) + label_cap;
        let ink = if chosen { p.ink } else { p.text };
        let label = format!("{} {}", t("Slot"), slot.n);
        look.text.draw(c, Face::Body, label_px, bx, base, ink, &label);
        if let Some(at) = slot.when {
            let date = super::saves::when_text(at);
            let short = if look.text.width(Face::Body, small, &date) > bw {
                date.get(5..).unwrap_or(&date).replace(" · ", " ")
            } else {
                date
            };
            let when = look.text.fit(Face::Body, small, &short, bw);
            look.text.draw(
                c,
                Face::Body,
                small,
                bx,
                base + look.s(8) + small_cap,
                if chosen { p.label_dust } else { p.quiet },
                &when,
            );
        }
    }
    let can = pause.slots.get(at).is_some_and(|s| !s.protected && (save || s.when.is_some()));
    let mut keys = Vec::new();
    if at >= pause.slots.len() {
        keys.push(("D-pad", "Slot".into()));
    }
    if can {
        keys.push(("A", t(if save { "Save" } else { "Load" })));
    }
    keys.push(("B", t("Back")));
    look.hints(c, &keys);
}

/// A slot's picture as large as fits in the box, in its own shape, centred (nearest neighbour).
fn blit_fit(c: &mut Canvas, th: &super::video::Frame, x: i32, y: i32, w: i32, h: i32) {
    if th.w == 0 || th.h == 0 || w <= 0 || h <= 0 {
        return;
    }
    let (tw, tht) = (th.w as i32, th.h as i32);
    let (dw, dh) = if w * tht > h * tw { (h * tw / tht, h) } else { (w, w * tht / tw) };
    let (ox, oy) = (x + (w - dw) / 2, y + (h - dh) / 2);
    for dy in 0..dh {
        let sy = (dy * tht / dh) as usize;
        for dx in 0..dw {
            let sx = (dx * tw / dw) as usize;
            c.rect(ox + dx, oy + dy, 1, 1, th.px[sy * th.w + sx]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_choices_show_the_copy_warning_and_all_actions_on_the_small_panel() {
        use crate::savecare::{Battery, SavePrompt};
        for lang in crate::words::CHOICES.into_iter().flatten() {
            let _lang = pocket_ui::i18n::for_this_thread(lang);
            let mut settings = Settings::default();
            settings.style = Style::Retro;
            settings.text_size = TextSize::Large;
            let mut look = Look::new(640, 480, settings);
            let p = look.pal();
            for battery in [Battery::Copy, Battery::Incompatible] {
                let mut actual = vec![0; 640 * 480];
                let copy = battery == Battery::Copy;
                let prompt = SavePrompt { battery, slots: false, scene: false };
                look.save_choices(&mut Canvas::new(&mut actual, 640, 480), "Golden Sun", prompt);

                // Compare the solid ink of each line against the full translated label.
                let mut expected = vec![p.void; actual.len()];
                let mut c = Canvas::new(&mut expected, 640, 480);
                let action = if copy { "A  Copy battery save & play" } else { "Y  Start fresh in mini" };
                look.prompt_line(&mut c, 220, 26, p.amber, &t(action));
                if copy {
                    look.prompt_line(&mut c, 267, 21, p.text, &t("Separate copy. Original stays."));
                }
                look.prompt_line(&mut c, 372, 26, p.amber, &t("X  Play with System Launcher"));
                look.hints(&mut c, &[("B", t("Cancel"))]);
                for (i, &ink) in expected.iter().enumerate() {
                    if ink == p.amber || ink == p.text || ink == p.ink || ink == p.soft {
                        assert_eq!(actual[i], ink, "{lang:?}: {action} at {},{}", i % 640, i / 640);
                    }
                }
                if let Ok(dir) = std::env::var("POCKET_MINI_PROOF_DIR") {
                    let kind = if copy { "copy" } else { "fresh" };
                    crate::save_png(&format!("{dir}/{kind}-{lang:?}.png"), &actual, 640, 480).unwrap();
                }
            }
        }
    }

    /// The low-battery notice fits over the game on both screens, in both letters, both sizes, Cocoa and Firefly: a
    /// small pill at the top right, its letters inside it, and over the game it writes only its own pixels (the
    /// rounded corners and everything around it stay the game's).
    #[test]
    fn the_low_battery_pill_is_small_reads_inside_and_paints_only_itself_over_the_game() {
        use crate::settings::Colours;
        let _l = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        crate::words::set(pocket_ui::i18n::Lang::En);
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    for colours in [Colours::Cocoa, Colours::Firefly] {
                        let tag = format!("{w}x{h} {style:?} {size:?} {colours:?}");
                        let mut settings = Settings::default();
                        (settings.style, settings.text_size, settings.colours) = (style, size, colours);
                        let mut look = Look::new(w, h, settings);
                        for (percent, urgent) in [(10u8, false), (5, true)] {
                            let pill = look.battery_pill(percent, urgent);
                            assert_eq!(pill.px.len(), pill.w * pill.h, "{tag}");
                            assert!(pill.h * 9 <= h as usize, "{tag}: a small pill ({} high)", pill.h);
                            assert!(pill.w * 10 <= w as usize * 7, "{tag}: under 70 % of the width ({} wide)", pill.w);
                            // Letters inside: the pill's own colour and the letter colour both on its middle row.
                            let p = look.pal();
                            let mid = &pill.px[(pill.h / 2) * pill.w..(pill.h / 2 + 1) * pill.w];
                            assert!(mid.iter().any(|q| *q & 0xffffff == p.pill & 0xffffff), "{tag}: its ground");
                            let inked = mid.iter().filter(|q| (**q & 0xffffff) != (p.pill & 0xffffff)).count();
                            assert!(inked > pill.w / 6, "{tag}: battery and letters on the middle row ({inked})");
                            // The first and last rows (the border) hold no letter: the words sit inside.
                            for y in [0, pill.h - 1] {
                                let row = &pill.px[y * pill.w + pill.spans[y].0..y * pill.w + pill.spans[y].1];
                                assert!(row.iter().all(|q| *q == row[0]), "{tag}: row {y} is the border only");
                            }
                            // Over a game rectangle of the whole screen: only the pill's spans change.
                            let (rw, rh) = (w as usize, h as usize);
                            let game = 0x00123456u32;
                            let mut pic = vec![game; rw * rh];
                            let margin = (rh / 40).max(6);
                            super::super::play::overlay_pill(&pill, rw, rh, margin, &mut |dy, x, row| pic[dy * rw + x..dy * rw + x + row.len()].copy_from_slice(row));
                            let x0 = rw - margin - pill.w;
                            for y in 0..rh {
                                for x in 0..rw {
                                    let inside = (margin..margin + pill.h).contains(&y) && {
                                        let (a, b) = pill.spans[y - margin];
                                        (x0 + a..x0 + b).contains(&x)
                                    };
                                    let want = if inside { pill.px[(y - margin) * pill.w + x - x0] } else { game };
                                    assert_eq!(pic[y * rw + x], want, "{tag}: ({x}, {y})");
                                }
                            }
                            assert_eq!(pic[margin * rw + x0], game, "{tag}: the rounded corner shows the game");
                        }
                    }
                }
            }
        }
        // Too small a picture: nothing painted rather than a cut pill.
        let mut look = Look::new(750, 560, Settings::default());
        let pill = look.battery_pill(9, false);
        let mut wrote = false;
        super::super::play::overlay_pill(&pill, pill.w, pill.h, 6, &mut |_, _, _| wrote = true);
        assert!(!wrote);
        // The words in the player's language.
        crate::words::set(pocket_ui::i18n::Lang::De);
        assert_eq!(battery_words(9, false), "9 % · Akku schwach");
        crate::words::set(pocket_ui::i18n::Lang::En);
        assert_eq!(battery_words(4, true), "4 % · Battery low. Please charge.");
    }

    fn slots(filled: &[u8]) -> Vec<Slot> {
        (1..=4)
            .map(|n| Slot {
                n,
                checksum: None,
                protected: false,
                when: filled
                    .contains(&n)
                    .then(|| std::time::UNIX_EPOCH + std::time::Duration::from_secs(n as u64 * 100)),
                thumb: None,
            })
            .collect()
    }

    #[test]
    fn a_b_and_menu_go_back_to_the_game_from_the_first_page() {
        for k in [Key::A, Key::B, Key::Menu] {
            let mut p = Pause::new(slots(&[]));
            assert_eq!(p.key(k, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Resume, "{k:?}");
        }
    }

    #[test]
    fn save_starts_on_the_first_empty_slot_and_load_on_the_newest() {
        let mut p = Pause::new(slots(&[1, 3]));
        p.key(Key::Down, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Moved);
        assert_eq!(p.view, View::Slots { save: true, at: 1 });
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::SaveSlot(2));
        p.key(Key::B, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        p.key(Key::Down, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        assert_eq!(p.view, View::Slots { save: false, at: 2 });
        // An empty slot loads nothing.
        p.key(Key::Left, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        p.key(Key::Up, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1);
        assert_eq!(p.view, View::Slots { save: false, at: 1 });
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::None);
    }

    #[test]
    fn picture_look_and_fast_forward_go_round() {
        let mut p = Pause::new(slots(&[]));
        p.view = View::Main(3);
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Fit(Fit::Integer));
        assert_eq!(p.key(Key::Left, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Fit(Fit::Full));
        p.view = View::Main(4);
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Look(PictureLook::Sharp));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Lcd, PtStrength::Authentic, LookScope::Standard, 1), Action::Look(PictureLook::Scanlines));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Lcd, PtStrength::Authentic, LookScope::Handheld, 1), Action::Look(PictureLook::PixelTransparency));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::PixelTransparency, PtStrength::Authentic, LookScope::Handheld, 1), Action::Look(PictureLook::Scanlines));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Lcd, PtStrength::Authentic, LookScope::Gba, 1), Action::Look(PictureLook::LcdGba));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::LcdGba, PtStrength::Authentic, LookScope::Gba, 1), Action::Look(PictureLook::PixelTransparency));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::PixelTransparency, PtStrength::Authentic, LookScope::Gba, 1), Action::Look(PictureLook::Scanlines));
        assert_eq!(p.key(Key::Left, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Look(PictureLook::Scanlines));
        p.view = View::Main(5);
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Speed(2));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 3), Action::Speed(1));
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 2), Action::Speed(3));
        assert_eq!(p.key(Key::Left, Fit::Aspect, PictureLook::PixelTransparency, PtStrength::Authentic, LookScope::Gba, 1), Action::PtStrength(PtStrength::Subtle));
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::PixelTransparency, PtStrength::Authentic, LookScope::Gba, 1), Action::PtStrength(PtStrength::Strong));
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::PixelTransparency, PtStrength::Strong, LookScope::Gba, 1), Action::PtStrength(PtStrength::Subtle));
        p.view = View::Main(6);
        assert_eq!(p.key(Key::Right, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Brightness(1));
        assert_eq!(p.key(Key::Left, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Brightness(-1));
        assert_eq!(p.key(Key::A, Fit::Aspect, PictureLook::Clean, PtStrength::Authentic, LookScope::Standard, 1), Action::Brightness(1));
        assert_eq!(
            status_line(Some(crate::battery::Charge { percent: 73, charging: false }), "14:55"),
            "Paused · 73% · 14:55"
        );
        assert_eq!(
            status_line(Some(crate::battery::Charge { percent: 88, charging: true }), "14:55"),
            "Paused · 88%+ · 14:55"
        );
        assert_eq!(status_line(None, "14:55"), "Paused · 14:55");
    }
}

impl Look {
    fn center(&mut self, c: &mut Canvas, face: Face, px: u32, x: i32, base: i32, max: i32, ink: u32, label: &str) {
        let line = self.text.fit(face, px, label, max);
        let width = self.text.width(face, px, &line);
        self.text.draw(c, face, px, x - width / 2, base, ink, &line);
    }

    /// Fit fixed copy without ellipses, even at the next Retro pixel size.
    fn prompt_line(&mut self, c: &mut Canvas, y: i32, size: u32, ink: u32, label: &str) {
        let mut px = self.tpx(Face::Body, size);
        let width = self.w - self.s(102);
        while px > 10 && self.text.width(Face::Body, px, label) > width { px -= 1; }
        #[cfg(test)]
        assert!(self.text.width(Face::Body, px, label) <= width, "prompt line too long: {label}");
        let base = self.s(y) + self.cap(Face::Body, px) / 2;
        self.center(c, Face::Body, px, self.w / 2, base, width, ink, label);
    }

    pub fn save_choices(&mut self, c: &mut Canvas, title: &str, prompt: crate::savecare::SavePrompt) {
        use crate::savecare::Battery;
        let p = self.pal();
        c.clear(p.void);
        let heading = match (prompt.scene, prompt.slots) {
            (true, true) => "Old mini scene and shared slots",
            (true, false) => "Mini cannot load this old scene",
            (false, true) => "Shared slots found",
            _ => "Shared save found",
        };
        self.prompt_line(c, 56, 27, p.amber, &t(heading));
        let title_px = self.tpx(Face::Title, 31);
        self.center(c, Face::Title, title_px, self.w / 2, self.s(132), self.w - self.s(76), p.text, title);
        // Never a box without a button: a save mini cannot copy still starts fresh here, the card's files untouched.
        let (action, detail) = match (prompt.battery, prompt.scene) {
            (Battery::Copy, _) => ("A  Copy battery save & play", "Separate copy. Original stays."),
            (Battery::Incompatible, false) => ("Y  Start fresh in mini", "Other core's save stays untouched"),
            (Battery::Incompatible, true) => ("Y  Start fresh in mini", "Card save and old scene stay"),
            (Battery::Absent, _) => ("Y  Start fresh in mini", "Your old states stay on the card"),
        };
        let launcher = if prompt.slots { "Check your slots there" }
            else if prompt.battery == Battery::Absent { "The old scene stays on the card" }
            else { "Use the launcher's own save" };
        for (y, action, detail) in [
            (180, action, detail),
            (332, "X  Play with System Launcher", launcher),
        ] {
            crate::parity::chrome_panel(c, self.s(28), self.s(y), self.w - self.s(56), self.s(128),
                self.s(8), self.u(), &p, self.retro());
            self.prompt_line(c, y + 40, 26, p.amber, &t(action));
            self.prompt_line(c, y + 87, 21, p.text, &t(detail));
        }
        self.hints(c, &[("B", t("Cancel"))]);
    }

    pub fn move_data(&mut self, c: &mut Canvas) {
        let p = self.pal();
        c.clear(p.void);
        self.prompt_line(c, 65, 27, p.amber, "Mini data outside SD card");
        for (i, line) in ["Copy your data folder to", "a new folder on the card.", "In config.sh, set", "POCKET_MINI_DATA", "to its full path and restart.", "Keep the original as a backup."].iter().enumerate() {
            self.prompt_line(c, 150 + 55 * i as i32, 23, p.text, line);
        }
        self.hints(c, &[("B", "Exit".into())]);
    }

    /// The game's "Where was I?" line on the keyboard (X in the menu, `whereami`): the game's name, the line typed in a
    /// field with its caret (the end kept in sight), how long it is, the keys as the shelf's keyboard lays them out
    /// (`pocket_ui::keyboard`), and the button bar.
    pub fn note_keyboard(&mut self, c: &mut Canvas, title: &str, kb: &pocket_ui::keyboard::Keyboard) {
        use pocket_ui::keyboard::{Key as KbKey, Special};
        let p = self.pal();
        let (retro, u) = (self.retro(), self.u());
        let (cx, cw, cy, ch) = (self.s(24), self.w - 2 * self.s(24), self.s(14), self.s(464));
        crate::parity::chrome_panel(c, cx, cy, cw, ch, self.s(8), u, &p, retro);
        let pad = self.s(16);
        let (l, inner) = (cx + pad, cw - 2 * pad);
        let (small, title_px, field_px) = (self.px(19), self.tpx(Face::Title, 26), self.tpx(Face::Title, 24));
        let small_cap = self.cap(Face::Body, small);
        self.text.draw(c, Face::Body, small, l, cy + pad + small_cap, p.quiet, &t("Where was I?"));
        let count = if kb.text.is_empty() { t("A short line for next time") } else { format!("{}/{}", kb.text.chars().count(), crate::whereami::MAX_CHARS) };
        let count = self.text.fit(Face::Body, small, &count, inner / 2);
        self.text.draw_right(c, Face::Body, small, l + inner, cy + pad + small_cap, p.quiet, &count);
        let title_cap = self.cap(Face::Title, title_px);
        let title_y = cy + pad + small_cap + self.s(12) + title_cap;
        let name = self.text.fit(Face::Title, title_px, title, inner);
        self.text.draw(c, Face::Title, title_px, l, title_y, p.text, &name);
        // The field: the line's end in sight beside the caret.
        let field_cap = self.cap(Face::Title, field_px);
        let field_y = title_y + self.s(12);
        let field_h = field_cap + self.s(22);
        crate::parity::chrome_window(c, l, field_y, inner, field_h, self.s(6), u, p.pill, p.select, p.void, retro);
        let room = inner - self.s(34);
        let chars: Vec<char> = kb.text.chars().collect();
        let mut keep = chars.len();
        let shown = loop {
            let tail: String = chars[chars.len() - keep..].iter().collect();
            let s = if keep < chars.len() { format!("…{tail}") } else { tail };
            if keep == 0 || self.text.width(Face::Title, field_px, &s) <= room {
                break s;
            }
            keep -= 1;
        };
        let tx = l + self.s(14);
        let base = field_y + (field_h + field_cap) / 2;
        let tw = self.text.draw(c, Face::Title, field_px, tx, base, p.text, &shown);
        c.rect(tx + tw + self.s(3), field_y + self.s(8), self.s(3).max(2), field_h - self.s(16), p.amber);
        // The keys: four rows of ten, the specials under them.
        let rows = kb.rows();
        let top = field_y + field_h + self.s(12);
        let gap = self.s(6).max(4);
        let n = rows.len() as i32;
        let key_h = ((cy + ch - pad - top - (n - 1) * gap) / n).clamp(self.s(30), self.s(56));
        let (char_px, spec_px) = (self.tpx(Face::Body, 22).min((key_h as u32 * 56 / 100).max(14)), self.tpx(Face::Body, 19).min((key_h as u32 * 48 / 100).max(13)));
        let unit = (inner - 9 * gap) / 10;
        // The keys stand out of the window as the shelf's stand out of the page: in the page's colour on its fill.
        let key_bg = mix(p.void, p.pill, 128);
        for (r, row) in rows.iter().enumerate() {
            let y = top + r as i32 * (key_h + gap);
            let widths: Vec<i32> = if r + 1 == rows.len() {
                let shares = [16, 16, 28, 16, 24];
                let avail = inner - gap * (row.len() as i32 - 1);
                shares.iter().take(row.len()).map(|s| avail * s / 100).collect()
            } else {
                vec![unit; row.len()]
            };
            let total: i32 = widths.iter().sum::<i32>() + gap * (widths.len() as i32 - 1);
            let mut x = l + (inner - total) / 2;
            for (col, key) in row.iter().enumerate() {
                let kw = widths[col];
                let chosen = r == kb.row && col == kb.col;
                let on = (matches!(key, KbKey::Special(Special::Shift)) && kb.shift) || (matches!(key, KbKey::Special(Special::Symbols)) && kb.symbols);
                crate::parity::chrome_keycap(c, x, y, kw, key_h, self.s(4), u, if chosen { p.select } else if on { p.band } else { key_bg }, retro);
                let raw = crate::wifi_ui::kb_key_label(*key, kb, &t("Save"));
                let raw = if matches!(key, KbKey::Char(_)) { raw } else { t(&raw) };
                let px = if matches!(key, KbKey::Char(_)) { char_px } else { spec_px };
                let label = self.text.fit(Face::Body, px, &raw, (kw - self.s(6)).max(self.s(12)));
                let lw = self.text.width(Face::Body, px, &label);
                let ink = if chosen { p.ink } else if on { p.amber } else { p.text };
                let cap = self.cap(Face::Body, px);
                self.text.draw(c, Face::Body, px, x + (kw - lw) / 2, y + (key_h + cap) / 2, ink, &label);
                x += kw + gap;
            }
        }
        let hints = note_keyboard_hints(kb.text.is_empty());
        self.hints(c, &hints);
    }

    pub fn message(&mut self, c: &mut Canvas, label: &str, keys: &[(&str, String)]) {
        let p = self.pal();
        let px = self.tpx(Face::Title, 29);
        crate::parity::chrome_panel(
            c,
            self.s(34),
            self.s(194),
            self.w - 2 * self.s(34),
            self.s(130),
            self.s(8),
            self.u(),
            &p,
            self.retro(),
        );
        self.center(c, Face::Title, px, self.w / 2, self.s(270), self.w - self.s(106), p.amber, label);
        self.hints(c, keys);
    }

    pub fn cards(&mut self, c: &mut Canvas, cards: &crate::cards::Cards) {
        let p = self.pal();
        let mid = self.w / 2;
        let head = self.tpx(Face::Title, 32);
        let title = self.tpx(Face::Title, 27);
        let body = self.tpx(Face::Body, 21);
        let n = cards.rows.len();
        if n == 0 {
            self.message(c, &t("No mini scenes yet"), &[("B", t("Back"))]);
            return;
        }
        crate::parity::chrome_panel(
            c,
            self.s(12),
            self.s(12),
            self.w - 2 * self.s(12),
            self.s(458),
            self.s(8),
            self.u(),
            &p,
            self.retro(),
        );
        self.center(c, Face::Title, head, mid, self.s(68), self.w - 48, p.text, "Continue");
        for (i, card) in cards.rows.iter().enumerate() {
            let at = (i + n - cards.at) % n;
            let (x, y, w) = if at == 0 {
                (mid - self.s(150), self.s(106), self.s(300))
            } else if at == 1 {
                (mid + self.s(188), self.s(164), self.s(154))
            } else {
                (mid - self.s(342), self.s(164), self.s(154))
            };
            let h = w * 3 / 4;
            let border = self.s(if at == 0 { 12 } else { 7 });
            let rim = if at == 0 { p.amber } else { p.band };
            c.round_rect(x - border + self.s(4), y - border + self.s(8), w + 2 * border, h + 2 * border, border, p.void);
            c.round_rect(x - border, y - border, w + 2 * border, h + 2 * border, border, rim);
            c.rect(x, y, w, h, 0x151211);
            if let Some(raw) = cards.picture(i) {
                for dy in 0..h {
                    for dx in 0..w {
                        c.rect(x + dx, y + dy, 1, 1, crate::cards::pixel(raw, (dx * 128 / w) as usize, (dy * 96 / h) as usize));
                    }
                }
            } else {
                self.center(
                    c,
                    Face::Title,
                    self.px(24),
                    x + w / 2,
                    y + h / 2 + self.s(7),
                    w - 10,
                    0xf5dfb8,
                    &card.id.core_name,
                );
            }
            if at != 0 {
                self.center(c, Face::Body, self.px(19), x + w / 2, y + h + self.s(39), w, p.soft, &card.title);
            }
        }
        let card = &cards.rows[cards.at];
        self.center(c, Face::Title, title, mid, self.s(395), self.w - self.s(60), p.text, &card.title);
        let line = format!("{}  ·  {}  ·  {} / {}", card.status, card.id.core_name, cards.at + 1, n);
        self.center(c, Face::Body, body, mid, self.s(445), self.w - self.s(50), p.amber, &line);
        self.hints(c, &[("< >", "Game".into()), ("A", t("Play")), ("B", t("Back"))]);
    }

    pub fn leaflet(&mut self, c: &mut Canvas, text: &str, top: &mut usize) {
        let p = self.pal();
        let x = self.s(38);
        let w = self.w - 2 * x;
        let pad = self.s(26);
        let title = self.tpx(Face::Title, 28);
        let px = self.tpx(Face::Body, 21);
        let pitch = self.s(32).max(self.cap(Face::Body, px) * 2 + self.s(5));
        let page = (self.s(320) / pitch).max(1) as usize;
        crate::parity::chrome_panel(c, x, self.s(32), w, self.s(432), self.s(8), self.u(), &p, self.retro());
        self.text.draw(c, Face::Title, title, x + pad, self.s(91), p.amber, "Pinned guide");
        for i in 0..self.s(32) {
            c.rect(x + w - self.s(32) + i, self.s(32) + i, self.s(32) - i, 1, p.amber);
        }
        let width = w - 2 * pad;
        // Byte ranges stay on the stack, even for hundreds of blank lines.
        let mut lines = [(0u16, 0u16); 513];
        let mut count = 0;
        let mut start = 0;
        while start < text.len() {
            let tail = &text[start..];
            let line = tail.split('\n').next().unwrap();
            let mut end = line.len();
            while end > 0 && self.text.width(Face::Body, px, &line[..end]) > width {
                end = line[..end].char_indices().next_back().unwrap().0;
            }
            if end < line.len() {
                if let Some(at) = line[..end].rfind(' ').filter(|&i| i > 0) {
                    end = at;
                }
            }
            lines[count] = (start as u16, (start + end) as u16);
            count += 1;
            start += end;
            if end == line.len() || tail.as_bytes().get(end) == Some(&b' ') {
                start += 1;
            } else if end == 0 {
                start += tail.chars().next().unwrap().len_utf8();
            }
        }
        *top = (*top).min(count.saturating_sub(page));
        for (i, &(a, b)) in lines[*top..count].iter().take(page).enumerate() {
            let y = self.s(142) + i as i32 * pitch;
            c.rect(x + pad, y + self.s(11), width, 1, p.band);
            self.text.draw(c, Face::Body, px, x + pad, y, p.text, &text[a as usize..b as usize]);
        }
        self.hints(c, &[("D-pad", t("Scroll")), ("Y", t("Back"))]);
    }
}
