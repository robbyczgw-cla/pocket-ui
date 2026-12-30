//! Pixel-sharp renderer for [`crate::case_knows_card::ProgressCard`] on 2D and 3D box backs.
//!
//! Designed to stay legible and overlap-free across `640x480` through `2560x1600`, both `Normal`
//! and `Large` text sizes, and both `Retro` and `Barlow` fonts. All sprites and pixel glyphs scale
//! by integer multiples and every string is measured and fitted before painting.

use crate::case_knows_art::{self, Art};
use crate::case_knows_card::{CardSection, CheckItem, CheckStyle, PartyMember, ProgressCard};
use crate::gfx::{mix, Canvas};
use crate::text::{Face, Text};
use crate::type_scale;

/// 9x8 pixel-art heart bitmap (1 = interior, 2 = border outline).
const HEART_PIXELS: [[u8; 9]; 8] = [
    [0, 2, 2, 0, 0, 0, 2, 2, 0],
    [2, 1, 1, 2, 0, 2, 1, 1, 2],
    [2, 1, 1, 1, 2, 1, 1, 1, 2],
    [2, 1, 1, 1, 1, 1, 1, 1, 2],
    [0, 2, 1, 1, 1, 1, 1, 2, 0],
    [0, 0, 2, 1, 1, 1, 2, 0, 0],
    [0, 0, 0, 2, 1, 2, 0, 0, 0],
    [0, 0, 0, 0, 2, 0, 0, 0, 0],
];

/// Paints one crisp integer-scaled pixel heart (`fill`: 0 = empty, 1..=2 = half, 3..=4 = full).
#[allow(clippy::too_many_arguments)]
fn paint_heart(c: &mut Canvas, x: i32, y: i32, k: i32, fill: u8, full_col: u32, empty_col: u32, border_col: u32) {
    for (py, row) in HEART_PIXELS.iter().enumerate() {
        for (px, &cell) in row.iter().enumerate() {
            if cell == 0 {
                continue;
            }
            let col = if cell == 2 {
                border_col
            } else {
                let lit = match fill {
                    0 => false,
                    1..=2 => px < 4,
                    _ => true,
                };
                if lit { full_col } else { empty_col }
            };
            c.rect(x + px as i32 * k, y + py as i32 * k, k, k, col);
        }
    }
}

/// How large a card's rows are: on a box's back a size under its headline and drawn close, alone on the screen in the
/// headline's size, with the bars, marks and gaps grown to match.
#[derive(Clone, Copy, PartialEq)]
struct Rows {
    px: u32,
    alone: bool,
}

impl Rows {
    const BACK: Rows = Rows { px: 24, alone: false };

    /// A mark, bar or gap of `v` pixels on a box's back.
    fn at(self, v: i32) -> i32 {
        if self.alone { (v * type_scale::px(self.px) as i32 / 20).max(v) } else { v }
    }

    /// Rows of label and value pairs a card has at most.
    fn stat_rows(self) -> usize {
        if self.alone { 4 } else { 2 }
    }
}

/// Computes the vertical height of each section so the card plate can be drawn at its exact size first.
fn section_height(
    text: &mut Text,
    sec: &CardSection,
    art: Option<&Art>,
    inner_w: i32,
    k: i32,
    rows: Rows,
    used_team_art: bool,
    used_badge_art: bool,
) -> i32 {
    let body24 = type_scale::line(rows.px, 6);
    match sec {
        CardSection::Party(members) => {
            if members.is_empty() {
                return 0;
            }
            let mut h = 0;
            if !used_team_art {
                if let Some(a) = art.filter(|a| !a.team.is_empty()) {
                    let row_h = a.team.iter().map(|p| case_knows_art::bounds(p).3).max().unwrap_or(0) * k;
                    if row_h > 0 {
                        h += row_h + 6;
                    }
                }
            }
            let two_col = inner_w >= type_scale::wide(340, rows.px) && members.len() > 1;
            let shown = if two_col { members.len().min(6) } else { members.len().min(4) };
            let lines = if two_col { shown.div_ceil(2) } else { shown } as i32;
            h + lines * body24
        }
        CardSection::Hearts { max_hearts, .. } => {
            let count = (*max_hearts).clamp(1, 20) as i32;
            let per_row = count.min(10);
            let hk = heart_scale(inner_w, per_row, k, rows);
            let lines = if count > 10 { 2 } else { 1 };
            lines * (8 * hk) + (lines - 1) * (3 * hk)
        }
        CardSection::Checklist { title, items, style } => {
            if !used_badge_art {
                if let Some(a) = art.filter(|a| !a.badges.is_empty()) {
                    let bh = a.badges.iter().map(|(p, _)| p.h as i32).max().unwrap_or(16) * k;
                    let inset = if a.plate { 6 * k } else { 0 };
                    return bh + inset;
                }
            }
            if items.is_empty() {
                return 0;
            }
            let chip_h = checklist_chip_size(inner_w, items.len(), *style, k, rows).1;
            let title_h = title.map_or(0, |t| {
                let tw = text.width(Face::Body, rows.px, t);
                let pips_w = checklist_row_width(inner_w, items.len(), *style, k, rows);
                if tw + rows.at(12) + pips_w <= inner_w { 0 } else { body24 }
            });
            title_h + chip_h
        }
        CardSection::ProgressBar { .. } => {
            let bar_h = rows.at((5 * k).clamp(8, 16));
            body24.max(bar_h + 4)
        }
        CardSection::Stats(pairs) => {
            if pairs.is_empty() {
                return 0;
            }
            layout_stat_rows(text, pairs, inner_w, rows).len() as i32 * body24
        }
    }
}

fn heart_scale(inner_w: i32, per_row: i32, k: i32, rows: Rows) -> i32 {
    let want = rows.at(k.clamp(1, 3));
    for cand in (1..=want).rev() {
        let cell = 9 * cand + 2 * cand;
        if per_row * cell - 2 * cand <= inner_w {
            return cand;
        }
    }
    1
}

fn checklist_chip_size(inner_w: i32, count: usize, style: CheckStyle, k: i32, rows: Rows) -> (i32, i32) {
    let n = (count as i32).max(1);
    let base = match style {
        CheckStyle::Switches => (11 * k).clamp(14, 28),
        CheckStyle::Medallions => (10 * k).clamp(13, 24),
        CheckStyle::Badges | CheckStyle::Marks => (9 * k).clamp(11, 22),
    };
    let base = rows.at(base);
    let gap = rows.at((3 * k).clamp(3, 8));
    let max_chip = ((inner_w - (n - 1) * gap) / n).clamp(6, base);
    (max_chip, max_chip)
}

fn checklist_row_width(inner_w: i32, count: usize, style: CheckStyle, k: i32, rows: Rows) -> i32 {
    let n = (count as i32).max(1);
    let (cw, _) = checklist_chip_size(inner_w, count, style, k, rows);
    let gap = rows.at((3 * k).clamp(3, 8));
    n * cw + (n - 1) * gap
}

/// Groups `(label, value)` stat pairs into at most [`Rows::stat_rows`] non-overlapping rows within `inner_w`.
fn layout_stat_rows(text: &mut Text, pairs: &[(&'static str, String)], inner_w: i32, rows: Rows) -> Vec<Vec<(String, String, i32)>> {
    let gap = rows.at(18);
    let mut out: Vec<Vec<(String, String, i32)>> = Vec::new();
    let mut cur: Vec<(String, String, i32)> = Vec::new();
    let mut cur_w = 0;
    for (k, v) in pairs {
        let tr_k = crate::i18n::tr(k);
        let tr_v = if matches!(
            *k,
            "Difficulty" | "Armor" | "Save" | "Status" | "Mode" | "Health" | "Quest" | "Campaign" | "Sword" | "Gear"
        ) {
            crate::i18n::tr(v)
        } else {
            v.clone()
        };
        let kw = text.width_plain(Face::Body, rows.px, &tr_k);
        let vw = text.width_plain(Face::Body, rows.px, &tr_v);
        let item_w = (kw + stat_gap(rows) + vw).min(inner_w);
        let need = if cur.is_empty() { item_w } else { gap + item_w };
        if !cur.is_empty() && cur_w + need > inner_w {
            out.push(std::mem::take(&mut cur));
            if out.len() >= rows.stat_rows() {
                break;
            }
            cur_w = 0;
        }
        cur_w += if cur.is_empty() { item_w } else { gap + item_w };
        cur.push((tr_k, tr_v, item_w));
    }
    if !cur.is_empty() && out.len() < rows.stat_rows() {
        out.push(cur);
    }
    out
}

/// Paints `card` at `(x, top)` across `w` pixels on a box back; returns the Y coordinate where
/// the screenshots/description below the card should begin.
#[allow(clippy::too_many_arguments)]
pub fn paint_card(
    c: &mut Canvas,
    text: &mut Text,
    card: &ProgressCard,
    art: Option<&Art>,
    (x, top, w): (i32, i32, i32),
    (ink, soft, paper): (u32, u32, u32),
) -> i32 {
    paint_at(c, text, card, art, (x, w), (ink, soft, paper), None, |_, _, _| top)
}

/// The loose save insert uses the same measured card as a generated back.
/// Centre it above the hint bar and keep its title and values at native resolution. It has the screen to itself, so its rows
/// are as large as its headline and spread over a part of the free height.
pub fn paint_insert(c: &mut Canvas, text: &mut Text, card: &ProgressCard, art: Option<&Art>, title: &str) {
    let p = crate::palette::pal();
    c.clear(p.void);
    let w = (c.w - c.w / 9).min(type_scale::wide(900, 28));
    let x = (c.w - w) / 2;
    let gap = type_scale::line(24, 8) / 2;
    let band = type_scale::line(36, 28);
    let soft = mix(p.chalk, p.spine, 60);
    let room = crate::kit::content_bottom(c.h) - band - gap;
    paint_at(c, text, card, art, (x, w), (p.chalk, soft, p.spine), Some(room), |c, text, height| {
        let y = ((room - height) / 2).max(0);
        if crate::retro::on() {
            crate::retro::plain_bar(c, x, y, w, band, p.select);
        } else {
            c.round_rect(x, y, w, band, 8, p.select);
        }
        let label = "Save card";
        let lw = text.width(Face::Body, 24, label);
        let name = text.fit_name(Face::Title, 36, title, w - lw - 4 * gap);
        let mid = y + band / 2;
        text.draw_name(c, Face::Title, 36, x + gap, mid + type_scale::mid(36), p.ink, &name);
        text.draw_right(c, Face::Body, 24, x + w - gap, mid + type_scale::mid(24), p.ink, label);
        y + band + gap
    });
}

/// A card's lines and sections measured in a width, before anything is painted.
struct Measured {
    pad: i32,
    sec_gap: i32,
    head_lines: Vec<String>,
    slot_text: Option<String>,
    show_slot: bool,
    sec_heights: Vec<i32>,
    extra_art_h: i32,
    /// Everything but the paddings and the gaps over the sections.
    content_h: i32,
}

impl Measured {
    /// The sections with something to show, the game's own art under them counted as one.
    fn sections(&self) -> i32 {
        self.sec_heights.iter().filter(|&&h| h > 0).count() as i32 + (self.extra_art_h > 0) as i32
    }

    fn height(&self) -> i32 {
        2 * self.pad + self.content_h + self.sections() * self.sec_gap
    }

    fn of(text: &mut Text, card: &ProgressCard, art: Option<&Art>, w: i32, rows: Rows) -> Measured {
        let pad = rows.at((w / 32).clamp(8, 16));
        let inner_w = (w - 2 * pad).max(40);
        let k = case_knows_art::scale();
        let line28 = type_scale::line(28, 6);
        let sec_gap = if rows.alone { pad * 2 / 3 } else { (pad * 2 / 3).clamp(6, 12) };

        // Prepare header lines (with optional quiet slot label on line 1 when room allows).
        let headline = card.header_line();
        let slot_text = card.slot_label.as_deref().map(crate::i18n::tr);
        let slot_w = slot_text.as_deref().map_or(0, |s| text.width_plain(Face::Body, rows.px, s) + 12);
        let show_slot = slot_w > 0 && inner_w - slot_w >= type_scale::wide(160, 28);
        let head_w = if show_slot { inner_w - slot_w } else { inner_w };
        let head_lines = crate::case_knows_read::lines(text, Face::Body, 28, &headline, head_w);

        // Measure total card height before painting so the recessed plate and border frame it cleanly.
        let mut content_h = (head_lines.len() as i32).max(1) * line28;
        let mut used_team_art = false;
        let mut used_badge_art = false;
        let mut sec_heights = Vec::with_capacity(card.sections.len());
        for sec in &card.sections {
            let sh = section_height(text, sec, art, inner_w, k, rows, used_team_art, used_badge_art);
            if matches!(sec, CardSection::Party(_)) && art.is_some_and(|a| !a.team.is_empty()) {
                used_team_art = true;
            }
            if matches!(sec, CardSection::Checklist { .. }) && art.is_some_and(|a| !a.badges.is_empty()) {
                used_badge_art = true;
            }
            content_h += sh;
            sec_heights.push(sh);
        }
        // If ROM art was provided for a card without Party/Checklist sections, show it cleanly underneath.
        let extra_art = art.filter(|a| (!used_team_art && !a.team.is_empty()) || (!used_badge_art && !a.badges.is_empty()));
        let extra_art_h = extra_art.map_or(0, |a| {
            let team_h = if !used_team_art { a.team.iter().map(|p| case_knows_art::bounds(p).3).max().unwrap_or(0) * k } else { 0 };
            let badge_h = if !used_badge_art { a.badges.iter().map(|(p, _)| p.h as i32).max().unwrap_or(0) * k } else { 0 };
            team_h.max(badge_h) + if a.plate && !used_badge_art { 6 * k } else { 0 }
        });
        content_h += extra_art_h;
        Measured { pad, sec_gap, head_lines, slot_text, show_slot, sec_heights, extra_art_h, content_h }
    }
}

fn paint_at(
    c: &mut Canvas,
    text: &mut Text,
    card: &ProgressCard,
    art: Option<&Art>,
    (x, w): (i32, i32),
    (ink, soft, paper): (u32, u32, u32),
    alone: Option<i32>,
    place: impl FnOnce(&mut Canvas, &mut Text, i32) -> i32,
) -> i32 {
    if w < 80 {
        return place(c, text, 0);
    }
    // Alone in `room` pixels of height: as large as the headline, a size smaller where that is too high.
    let rows = match alone {
        Some(room) => {
            let large = Rows { px: 28, alone: true };
            if Measured::of(text, card, art, w, large).height() <= room { large } else { Rows { px: 24, alone: true } }
        }
        None => Rows::BACK,
    };
    let mut m = Measured::of(text, card, art, w, rows);
    if let Some(room) = alone {
        // Half of the free height goes between the sections, up to one more line each; the rest stays round the card.
        let gaps = m.sections() + 1;
        m.sec_gap += ((room - m.height()) / 2 / gaps).clamp(0, type_scale::line(28, 6));
    }
    let card_h = m.height();
    let Measured { pad, sec_gap, head_lines, slot_text, show_slot, sec_heights, extra_art_h, .. } = m;
    let inner_x = x + pad;
    let inner_w = (w - 2 * pad).max(40);
    let k = case_knows_art::scale();
    let line28 = type_scale::line(28, 6);
    let body24 = type_scale::line(rows.px, 6);
    let extra_art = art.filter(|_| extra_art_h > 0);
    let top = place(c, text, card_h);
    let plate = mix(paper, 0x0000_0000, 48);
    let border = mix(paper, ink, 56);
    if crate::retro::on() {
        c.rect(x, top, w, card_h, border);
        c.rect(x + 2, top + 2, (w - 4).max(0), (card_h - 4).max(0), plate);
    } else {
        let r = 8.min(card_h / 4);
        c.round_rect(x, top, w, card_h, r, border);
        c.round_rect(x + 1, top + 1, (w - 2).max(0), (card_h - 2).max(0), (r - 1).max(0), plate);
    }

    // Paint headline and optional slot tag.
    let mut y = top + pad;
    let base28 = (type_scale::px(28) as i32 * 4 / 5).max(12);
    let base24 = (type_scale::px(rows.px) as i32 * 4 / 5).max(10);
    for (i, hl) in head_lines.iter().enumerate() {
        let ly = y + base28;
        text.draw_name(c, Face::Body, 28, inner_x, ly, ink, hl);
        if i == 0 && show_slot {
            if let Some(slot) = &slot_text {
                let sw = text.width_plain(Face::Body, rows.px, slot);
                text.draw_name(c, Face::Body, rows.px, inner_x + inner_w - sw, ly, soft, slot);
            }
        }
        y += line28;
    }

    // Subtle divider under header when sections follow.
    if sec_heights.iter().any(|&h| h > 0) || extra_art_h > 0 {
        c.rect(inner_x, y + sec_gap / 2 - 1, inner_w, 1, mix(plate, ink, 38));
    }

    let mut painted_team_art = false;
    let mut painted_badge_art = false;
    for (sec, &sh) in card.sections.iter().zip(&sec_heights) {
        if sh == 0 {
            continue;
        }
        y += sec_gap;
        match sec {
            CardSection::Party(members) => {
                let mut py = y;
                if !painted_team_art {
                    if let Some(a) = art.filter(|a| !a.team.is_empty()) {
                        let team_only = Art { team: a.team.clone(), badges: Vec::new(), plate: false };
                        let ah = case_knows_art::paint_strip(c, Some(&team_only), None, (inner_x, py, inner_w), k, (ink, soft, plate));
                        if ah > 0 {
                            py += ah + 6;
                        }
                        painted_team_art = true;
                    }
                }
                paint_party(c, text, members, (inner_x, py, inner_w), rows, body24, base24, (ink, soft, plate));
            }
            CardSection::Hearts { current_quarters, max_hearts, .. } => {
                paint_hearts_row(c, *current_quarters, *max_hearts, (inner_x, y, inner_w), k, rows, plate, soft);
            }
            CardSection::Checklist { title, items, style } => {
                if !painted_badge_art {
                    if let Some(a) = art.filter(|a| !a.badges.is_empty()) {
                        let badges_only = Art { team: Vec::new(), badges: a.badges.clone(), plate: a.plate };
                        let _ = case_knows_art::paint_strip(c, Some(&badges_only), None, (inner_x, y, inner_w), k, (ink, soft, plate));
                        painted_badge_art = true;
                        y += sh;
                        continue;
                    }
                }
                paint_checklist(c, text, *title, items, *style, (inner_x, y, inner_w), k, rows, body24, base24, (ink, soft, plate));
            }
            CardSection::ProgressBar { label, done, of, detail } => {
                paint_progress_bar(c, text, label, *done, *of, detail.as_deref(), (inner_x, y, inner_w), k, rows, sh, base24, (ink, soft, plate));
            }
            CardSection::Stats(pairs) => {
                paint_stats(c, text, pairs, (inner_x, y, inner_w), rows, body24, base24, (ink, soft));
            }
        }
        y += sh;
    }

    if let Some(a) = extra_art.filter(|_| extra_art_h > 0) {
        y += sec_gap;
        let rem = Art {
            team: if painted_team_art { Vec::new() } else { a.team.clone() },
            badges: if painted_badge_art { Vec::new() } else { a.badges.clone() },
            plate: a.plate,
        };
        let _ = case_knows_art::paint_strip(c, Some(&rem), None, (inner_x, y, inner_w), k, (ink, soft, plate));
    }

    top + card_h + (pad * 3 / 4).clamp(8, 16)
}

#[allow(clippy::too_many_arguments)]
fn paint_party(
    c: &mut Canvas,
    text: &mut Text,
    members: &[PartyMember],
    (x, y, w): (i32, i32, i32),
    rows: Rows,
    row_h: i32,
    base24: i32,
    (ink, soft, plate): (u32, u32, u32),
) {
    let two_col = w >= type_scale::wide(340, rows.px) && members.len() > 1;
    let col_gap = (w / 24).clamp(12, 26);
    let col_w = if two_col { (w - col_gap) / 2 } else { w };
    let limit = if two_col { 6 } else { 4 };
    let shown = members.len().min(limit);
    let lines = if two_col { shown.div_ceil(2) } else { shown } as i32;
    if two_col && lines > 0 {
        let div_x = x + col_w + col_gap / 2;
        c.rect(div_x, y + 2, 1, (lines * row_h - 6).max(8), mix(plate, ink, 34));
    }
    let show_hp = members.iter().take(limit).filter(|m| !m.is_egg).all(|m| {
        let Some((cur, max)) = m.hp else { return true };
        let lvl = crate::i18n::tr(&format!("Lv. {}", m.level));
        let suffix = format!("{lvl} · {cur}/{max}");
        text.width_plain(Face::Body, rows.px, &m.name) + 10 + text.width_plain(Face::Body, rows.px, &suffix) <= col_w
    });
    for (idx, m) in members.iter().take(limit).enumerate() {
        let col = if two_col { (idx % 2) as i32 } else { 0 };
        let row = if two_col { (idx / 2) as i32 } else { idx as i32 };
        let cx = x + col * (col_w + col_gap);
        let cy = y + row * row_h + base24;
        if m.is_egg {
            let egg = text.fit(Face::Body, rows.px, "Egg", col_w);
            text.draw(c, Face::Body, rows.px, cx, cy, soft, &egg);
            continue;
        }
        let lvl = crate::i18n::tr(&format!("Lv. {}", m.level));
        let suffix = match (show_hp, m.hp) {
            (true, Some((cur, max))) => format!("{lvl} · {cur}/{max}"),
            _ => lvl,
        };
        let sw = text.width_plain(Face::Body, rows.px, &suffix);
        if sw + 12 < col_w {
            let name_w = col_w - sw - 6;
            let fitted = text.fit_name(Face::Body, rows.px, &m.name, name_w);
            text.draw_name(c, Face::Body, rows.px, cx, cy, ink, &fitted);
            text.draw_name(c, Face::Body, rows.px, cx + col_w - sw, cy, soft, &suffix);
        } else {
            let combined = text.fit_name(Face::Body, rows.px, &format!("{} {suffix}", m.name), col_w);
            text.draw_name(c, Face::Body, rows.px, cx, cy, ink, &combined);
        }
    }
}

fn paint_hearts_row(
    c: &mut Canvas,
    current_quarters: Option<u8>,
    max_hearts: u8,
    (x, y, w): (i32, i32, i32),
    k: i32,
    rows: Rows,
    plate: u32,
    soft: u32,
) {
    let count = max_hearts.clamp(1, 20) as i32;
    let per_row = count.min(10);
    let hk = heart_scale(w, per_row, k, rows);
    let step_x = 11 * hk;
    let step_y = 11 * hk;
    let full_col = 0xE048_58;
    let empty_col = mix(plate, soft, 55);
    let border_col = mix(plate, 0x0000_0000, 140);
    for i in 0..count {
        let row = i / 10;
        let col = i % 10;
        let fill = match current_quarters {
            Some(q) => q.saturating_sub((i * 4) as u8).min(4),
            None => 4,
        };
        paint_heart(c, x + col * step_x, y + row * step_y, hk, fill, full_col, empty_col, border_col);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_checklist(
    c: &mut Canvas,
    text: &mut Text,
    title: Option<&'static str>,
    items: &[CheckItem],
    style: CheckStyle,
    (x, y, w): (i32, i32, i32),
    k: i32,
    rows: Rows,
    row_h: i32,
    base24: i32,
    (ink, soft, plate): (u32, u32, u32),
) {
    let (cw, ch) = checklist_chip_size(w, items.len(), style, k, rows);
    let gap = rows.at((3 * k).clamp(3, 8));
    let pips_w = checklist_row_width(w, items.len(), style, k, rows);
    let (mut px, py) = match title {
        Some(t) => {
            let tw = text.width(Face::Body, rows.px, t);
            if tw + rows.at(12) + pips_w <= w {
                text.draw(c, Face::Body, rows.px, x, y + (ch + base24) / 2 - base24 / 6, soft, t);
                (x + tw + rows.at(12), y)
            } else {
                let fitted = text.fit(Face::Body, rows.px, t, w);
                text.draw(c, Face::Body, rows.px, x, y + base24, soft, &fitted);
                (x, y + row_h)
            }
        }
        None => (x, y),
    };
    let retro = crate::retro::on();
    let off_border = mix(plate, soft, 105);
    let off_fill = mix(plate, soft, 28);
    for item in items {
        let on_col = item.color.unwrap_or(ink);
        let radius = match style {
            CheckStyle::Medallions if !retro => cw / 2,
            CheckStyle::Badges if !retro => (cw / 3).max(2),
            _ if !retro => (cw / 5).max(2),
            _ => 0,
        };
        if item.got {
            if radius > 0 {
                c.round_rect(px, py, cw, ch, radius, on_col);
            } else {
                c.rect(px, py, cw, ch, on_col);
            }
        } else if radius > 0 {
            c.round_rect(px, py, cw, ch, radius, off_border);
            if cw > 4 && ch > 4 {
                c.round_rect(px + 2, py + 2, cw - 4, ch - 4, (radius - 1).max(0), off_fill);
            }
        } else {
            c.rect(px, py, cw, ch, off_border);
            if cw > 4 && ch > 4 {
                c.rect(px + 2, py + 2, cw - 4, ch - 4, off_fill);
            }
        }
        px += cw + gap;
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_progress_bar(
    c: &mut Canvas,
    text: &mut Text,
    label: &'static str,
    done: u16,
    of: u16,
    detail: Option<&str>,
    (x, y, w): (i32, i32, i32),
    k: i32,
    rows: Rows,
    row_h: i32,
    base24: i32,
    (ink, soft, plate): (u32, u32, u32),
) {
    let raw_value = match detail {
        Some(d) => d.to_string(),
        None if of == 100 => format!("{done}%"),
        None => format!("{done}/{of}"),
    };
    let value = text.fit_name(Face::Body, rows.px, &raw_value, w);
    let vw = text.width_plain(Face::Body, rows.px, &value);
    let lbl = crate::i18n::tr(label);
    let lw = text.width_plain(Face::Body, rows.px, &lbl);
    let show_label = lw + vw + 48 <= w;
    let text_y = y + (row_h + base24) / 2 - base24 / 6;
    let bar_x = if show_label {
        text.draw_name(c, Face::Body, rows.px, x, text_y, soft, &lbl);
        x + lw + rows.at(10)
    } else {
        x
    };
    let bar_w = (x + w - vw - rows.at(10) - bar_x).max(0);
    if bar_w >= 24 {
        let bar_h = rows.at((5 * k).clamp(7, 14));
        let bar_y = y + (row_h - bar_h) / 2;
        let track = mix(plate, soft, 95);
        let r = if crate::retro::on() { 0 } else { bar_h / 2 };
        if r > 0 {
            c.round_rect(bar_x, bar_y, bar_w, bar_h, r, track);
        } else {
            c.rect(bar_x, bar_y, bar_w, bar_h, track);
        }
        if of > 0 && done > 0 {
            let fill = ((bar_w as i64 * done.min(of) as i64) / of as i64) as i32;
            let fill = fill.clamp(bar_h.min(bar_w), bar_w);
            if r > 0 {
                c.round_rect(bar_x, bar_y, fill, bar_h, r, ink);
            } else {
                c.rect(bar_x, bar_y, fill, bar_h, ink);
            }
        }
    }
    text.draw_name(c, Face::Body, rows.px, x + w - vw, text_y, ink, &value);
}

fn stat_gap(rows: Rows) -> i32 {
    (type_scale::px(rows.px) as i32 / 2).max(8)
}

fn paint_stats(
    c: &mut Canvas,
    text: &mut Text,
    pairs: &[(&'static str, String)],
    (x, y, w): (i32, i32, i32),
    rows: Rows,
    row_h: i32,
    base24: i32,
    (ink, soft): (u32, u32),
) {
    let gap = rows.at(18);
    for (r, row) in layout_stat_rows(text, pairs, w, rows).iter().enumerate() {
        let mut cx = x;
        let cy = y + r as i32 * row_h + base24;
        for (k_tr, v_tr, item_w) in row {
            let avail = (x + w - cx).max(0);
            if avail < 24 {
                break;
            }
            let kw = text.width_plain(Face::Body, rows.px, k_tr);
            if kw + stat_gap(rows) + 4 < avail {
                text.draw_name(c, Face::Body, rows.px, cx, cy, soft, k_tr);
                let vf = text.fit_name(Face::Body, rows.px, v_tr, avail - kw - stat_gap(rows));
                text.draw_name(c, Face::Body, rows.px, cx + kw + stat_gap(rows), cy, ink, &vf);
            } else {
                let both = text.fit_name(Face::Body, rows.px, &format!("{k_tr} {v_tr}"), avail);
                text.draw_name(c, Face::Body, rows.px, cx, cy, ink, &both);
            }
            cx += *item_w + gap;
        }
    }
}
