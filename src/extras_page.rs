//! Settings-style painter for the existing Extras page (Settings › Games › Box art & downloads). Rows stay visible
//! offline and scroll at Large text.
use crate::{emu_menu::Row, gfx::Canvas, kit, palette::*, text::{Face, Text}, touch::HitMap};

/// The page's title and its row's name in Settings › Games (it was "Extras" until the tree of 2026-11-13).
pub const TITLE: &str = "Box art & downloads";

/// A row's name and value: the Settings list's size (`kit::ROW_FONT`), smaller only where a long one doesn't fit.
const SIZES: [u32; 4] = [kit::ROW_FONT, 32, 28, 25];
/// The line under the title (offline: what needs Wi-Fi) and the way here beside the title.
const SUBTITLE: u32 = 24;

pub fn hints(action: Option<&str>) -> Vec<(&str, &str)> {
    let mut hints = Vec::new();
    if action == Some("Change") { hints.push(("< >", "Change")); }
    if let Some(action) = action { hints.push(("A", action)); }
    hints.push(("B", "Back"));
    hints
}

/// `north`: what X does on the selected row besides `remove` ("Sign in" on ScreenScraper's). `keep_to`: the rows down to
/// this one stay in view with the selected one where they fit (ScreenScraper and the four rows under it).
pub struct Footer<'a> { pub action: Option<&'a str>, pub alert: bool, pub remove: bool, pub north: Option<&'a str>, pub keep_to: Option<usize> }

pub fn paint(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, rows: &[Row], sel: usize, subtitle: Option<&str>, footer: Footer<'_>) {
    hits.clear();
    c.clear(pal().void);
    let left = kit::PAD + kit::BTN_PAD;
    text.draw(c, Face::Title, 50, left, kit::header_title(c.h), pal().chalk, TITLE);
    text.draw_right(c, Face::Body, SUBTITLE, c.w - left, kit::PAD + 56, pal().dust, "Settings › Games");
    let selected = rows.get(sel);
    let mut hints = hints(footer.action);
    if footer.remove { hints.insert(hints.len() - 1, ("X", "Remove")); }
    if let Some(north) = footer.north { hints.insert(hints.len() - 1, ("X", north)); }
    let mut top = kit::PAD + 90;
    if let Some(subtitle) = subtitle {
        // A page-wide reason must stay whole when Pictures adds wide controls to the footer.
        let lines = text.wrap_prose(Face::Body, SUBTITLE, subtitle, c.w - 2 * left);
        let step = crate::type_scale::line(SUBTITLE, 8);
        let first = kit::PAD + 102 + crate::type_scale::grow(SUBTITLE);
        for (i, line) in lines.iter().enumerate() {
            text.draw(c, Face::Body, SUBTITLE, left, first + i as i32 * step, pal().dust, line);
        }
        top = first + 22 + lines.len().saturating_sub(1) as i32 * step;
    }
    // The rows of every Settings list (`kit::row`, `kit::ROW_FONT`): at 62 px around 32 px names and 28 px values the page
    // read a size smaller than the list it opens from, in Large text about as the list in Normal (a 4" 640x480 handheld).
    let row_h = kit::row();
    // The explanation stays whole (Box art's two paragraphs ended in "no account i…" beside the pill on the Brick's
    // 1024x768 with four lines): as many lines as leave two rows above it, never fewer than four; the rows scroll.
    let room = (kit::footer_baseline(c.h) - 12 - top - 2 * row_h) / crate::type_scale::line(kit::SMALL, 10);
    let bottom = kit::footer(c, text, hits, &hints, selected.map_or("", |r| r.desc.as_str()), (room.max(0) as usize).max(4),
        if footer.alert { pal().alert } else { pal().text });
    let visible = ((bottom - 12 - top) / row_h).max(1) as usize;
    let first = sel.saturating_add(1).saturating_sub(visible);
    let first = footer.keep_to.map_or(first, |to| first.max((to + 1).min(rows.len()).saturating_sub(visible)).min(sel));
    let width = c.w - 2 * kit::PAD;
    for (i, row) in rows.iter().enumerate().skip(first).take(visible) {
        let y = top + (i - first) as i32 * row_h;
        // Reserve the full status before fitting the name. Short values remain at the normal Settings size.
        let (value_px, value) = text.fit_sizes(Face::Body, &SIZES, &row.value, width * 3 / 5);
        let value_w = text.width(Face::Body, value_px, &value);
        let (name_px, name) = text.fit_sizes(Face::Body, &SIZES, &row.name, width - 2 * kit::BTN_PAD - value_w - 24);
        let base = kit::row_label(c, text, (kit::PAD, y, width, row_h - 4), name_px, &name, i == sel);
        kit::row_value(c, text, value_px, c.w - left, base, &value, i == sel);
        hits.row(crate::touch::Area::new(kit::PAD, y, width, row_h - 4), i);
    }
    hits.list(sel, rows.len(), 0.0, 0.0);
    kit::scrollbar(c, top, visible as i32 * row_h, first, visible, rows.len());
}
