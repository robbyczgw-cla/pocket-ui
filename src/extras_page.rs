//! Settings-style painter for the existing Extras page (Settings › Games › Box art & downloads). Rows stay visible
//! offline and scroll at Large text.
use crate::{emu_menu::Row, gfx::{self, Canvas}, kit, palette::*, text::{Face, Text}, touch::HitMap, type_scale};

/// The page's title and its row's name in Settings › Games (it was "Extras" until the tree of 2026-11-13).
pub const TITLE: &str = "Box art & downloads";

/// A row's name and value: the Settings list's size (`kit::ROW_FONT`), smaller only where a long one doesn't fit.
const SIZES: [u32; 4] = [kit::ROW_FONT, 32, 28, 25];
/// The line under the title (offline: what needs Wi-Fi) and the way here beside the title.
const SUBTITLE: u32 = 24;
/// Status card heading and detail font sizes, shrinking cleanly on narrow screens or long translations.
const CARD_HEAD_SIZES: [u32; 3] = [28, 25, 22];
const CARD_BODY_SIZES: [u32; 3] = [24, 21, 19];

/// Visual tone for the highlighted ScreenScraper status card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Connected, signed in, or actively looking up games.
    Active,
    /// Paused, offline, or switched off.
    Muted,
    /// Sign-in refused, daily limit reached, or unreachable.
    Alert,
}

/// Highlighted ScreenScraper status card painted above the rows on Box art & downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusCard {
    /// Account / connection headline on the top left.
    pub badge: String,
    /// Compact counter on the top right (found count, today's lookups, or connection state).
    pub right: Option<String>,
    /// Live scraping progress or last run summary on the second line.
    pub detail: Option<String>,
    /// Progress bar `(done, total)` while a scraping run is active.
    pub progress: Option<(usize, usize)>,
    pub tone: Tone,
}

pub fn hints(action: Option<&str>) -> Vec<(&str, &str)> {
    let mut hints = Vec::new();
    if action == Some("Change") { hints.push(("< >", "Change")); }
    if let Some(action) = action { hints.push(("A", action)); }
    hints.push(("B", "Back"));
    hints
}

/// `north`: what X does on the selected row besides `remove` ("Sign in" on ScreenScraper's). `keep_to`: the rows down to
/// this one stay in view with the selected one where they fit (ScreenScraper and the four rows under it).
pub struct Footer<'a> {
    pub action: Option<&'a str>,
    pub alert: bool,
    pub remove: bool,
    pub north: Option<&'a str>,
    pub keep_to: Option<usize>,
    pub status: Option<StatusCard>,
}

/// Paints the highlighted ScreenScraper status card at `y` and returns its height.
fn paint_status_card(c: &mut Canvas, text: &mut Text, x: i32, y: i32, w: i32, card: &StatusCard) -> i32 {
    let short = kit::short_screen(c.h);
    let pad_y = if short { 8 } else { 12 };
    let pad_x = kit::BTN_PAD;
    let inner_w = (w - 2 * pad_x).max(80);
    let head_h = type_scale::line(CARD_HEAD_SIZES[0], if short { 0 } else { 2 });
    let has_detail = card.detail.is_some();
    let detail_h = if has_detail { type_scale::line(CARD_BODY_SIZES[0], if short { 0 } else { 2 }) } else { 0 };
    let has_bar = card.progress.is_some_and(|(_, total)| total > 0);
    let bar_h = if has_bar { if crate::retro::on() { 6 } else { 8 } } else { 0 };
    let gap_detail = if has_detail { if short { 3 } else { 6 } } else { 0 };
    let gap_bar = if has_bar { if short { 5 } else { 8 } } else { 0 };
    let card_h = pad_y + head_h + gap_detail + detail_h + gap_bar + bar_h + pad_y;

    if !crate::retro::on() && pal().is_light() {
        c.round_rect(x, y, w, card_h, kit::PANEL_R, pal().band);
        c.round_rect(x + 1, y + 1, w - 2, card_h - 2, kit::PANEL_R - 1, pal().pill);
    } else {
        kit::panel(c, x, y, w, card_h);
    }

    let dot_s = if crate::retro::on() { 10 } else { 12 };
    let dot_gap = 14;
    let dot_color = match card.tone {
        Tone::Active => pal().amber,
        Tone::Muted => pal().dust,
        Tone::Alert => pal().alert,
    };

    // Reserve space for the top-right counter so headline and counter never touch.
    let (right_px, right_text, right_w) = match &card.right {
        Some(r) => {
            let (px, fitted) = text.fit_sizes(Face::Body, &CARD_BODY_SIZES, r, inner_w * 2 / 5);
            let rw = text.width(Face::Body, px, &fitted);
            (px, Some(fitted), rw + 20)
        }
        None => (CARD_BODY_SIZES[0], None, 0),
    };
    let badge_room = (inner_w - dot_s - dot_gap - right_w).max(60);
    let (badge_px, badge_text) = text.fit_sizes(Face::Body, &CARD_HEAD_SIZES, &card.badge, badge_room);

    let line1_base = y + pad_y + (type_scale::px(CARD_HEAD_SIZES[0]) as i32 * 4 / 5);
    let dot_y = line1_base - type_scale::mid(badge_px) - dot_s / 2;
    if crate::retro::on() {
        c.rect(x + pad_x, dot_y, dot_s, dot_s, dot_color);
    } else {
        c.round_rect(x + pad_x, dot_y, dot_s, dot_s, dot_s / 2, dot_color);
    }

    let badge_color = match card.tone {
        Tone::Active => pal().text,
        Tone::Muted => pal().chalk,
        Tone::Alert => pal().text,
    };
    text.draw(c, Face::Body, badge_px, x + pad_x + dot_s + dot_gap, line1_base, badge_color, &badge_text);
    if let Some(right) = right_text {
        let right_color = match card.tone {
            Tone::Active if has_bar => pal().amber,
            Tone::Active => pal().soft,
            Tone::Muted => pal().dust,
            Tone::Alert => pal().soft,
        };
        text.draw_right(c, Face::Body, right_px, x + w - pad_x, line1_base, right_color, &right);
    }

    let mut cur_y = y + pad_y + head_h;
    if let Some(detail) = &card.detail {
        cur_y += gap_detail;
        let (detail_px, detail_text) = text.fit_sizes(Face::Body, &CARD_BODY_SIZES, detail, inner_w);
        let detail_base = cur_y + (type_scale::px(CARD_BODY_SIZES[0]) as i32 * 4 / 5);
        let detail_color = match card.tone {
            Tone::Active => pal().chalk,
            Tone::Muted => pal().dust,
            Tone::Alert => pal().alert,
        };
        text.draw(c, Face::Body, detail_px, x + pad_x, detail_base, detail_color, &detail_text);
        cur_y += detail_h;
    }

    if let Some((done, total)) = card.progress.filter(|&(_, total)| total > 0) {
        let bar_y = cur_y + gap_bar;
        let track_color = gfx::mix(pal().pill, pal().band, 120);
        let fill_w = ((inner_w as u64 * (done.min(total) as u64)) / total as u64) as i32;
        let fill_w = if done > 0 { fill_w.max(bar_h) } else { 0 };
        if crate::retro::on() {
            c.rect(x + pad_x, bar_y, inner_w, bar_h, track_color);
            if fill_w > 0 {
                c.rect(x + pad_x, bar_y, fill_w.min(inner_w), bar_h, pal().amber);
            }
        } else {
            let r = bar_h / 2;
            c.round_rect(x + pad_x, bar_y, inner_w, bar_h, r, track_color);
            if fill_w > 0 {
                c.round_rect(x + pad_x, bar_y, fill_w.min(inner_w), bar_h, r, pal().amber);
            }
        }
    }

    card_h
}

pub fn paint(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, rows: &[Row], sel: usize, subtitle: Option<&str>, footer: Footer<'_>) {
    hits.clear();
    c.clear(pal().void);
    let left = kit::PAD + kit::BTN_PAD;
    text.draw(c, Face::Title, 50, left, kit::header_title(c.h), pal().chalk, TITLE);
    text.draw_right(c, Face::Body, SUBTITLE, c.w - left, kit::header_title(c.h) - 2, pal().dust, "Settings › Games");
    let selected = rows.get(sel);
    let mut hints = hints(footer.action);
    if footer.remove { hints.insert(hints.len() - 1, ("X", "Remove")); }
    if let Some(north) = footer.north { hints.insert(hints.len() - 1, ("X", north)); }
    let mut top = kit::header_bottom(c.h) + 4;
    if let Some(subtitle) = subtitle {
        // A page-wide reason must stay whole when Pictures adds wide controls to the footer.
        let lines = text.wrap_prose(Face::Body, SUBTITLE, subtitle, c.w - 2 * left);
        let step = type_scale::line(SUBTITLE, 8);
        let first = kit::header_bottom(c.h) + 12 + type_scale::grow(SUBTITLE);
        for (i, line) in lines.iter().enumerate() {
            text.draw(c, Face::Body, SUBTITLE, left, first + i as i32 * step, pal().dust, line);
        }
        top = first + 18 + lines.len().saturating_sub(1) as i32 * step;
    }
    let width = c.w - 2 * kit::PAD;
    if let Some(card) = &footer.status {
        let card_h = paint_status_card(c, text, kit::PAD, top, width, card);
        top += card_h + if kit::short_screen(c.h) { 6 } else { 12 };
    }
    // The rows of every Settings list (`kit::row`, `kit::ROW_FONT`): at 62 px around 32 px names and 28 px values the page
    // read a size smaller than the list it opens from, in Large text about as the list in Normal (a 4" 640x480 handheld).
    let row_h = kit::row();
    // Reserve the tallest description across all rows on the page under each row's possible hint bars
    // (narrow through wide, because a wider pill can shrink `kit::footer_px` while a narrower pill keeps
    // full `kit::SMALL` and sits higher on screen). Keeping the candidate set independent of `sel`
    // guarantees zero row-count jumping and zero text overlap whether or not the status card is shown.
    let room = (kit::footer_baseline(c.h) - 12 - top - 2 * row_h) / type_scale::line(kit::SMALL, 10);
    let max_lines = (room.max(0) as usize).max(4);
    let _ = kit::footer(c, text, hits, &hints, selected.map_or("", |r| r.desc.as_str()), max_lines,
        if footer.alert { pal().alert } else { pal().text });
    const ROW_HINTS: [&[(&str, &str)]; 7] = [
        &[("B", "Back")],
        &[("B", "Back"), ("A", "Switch")],
        &[("B", "Back"), ("A", "Browse")],
        &[("B", "Back"), ("X", "Remove"), ("A", "Download")],
        &[("B", "Back"), ("X", "Sign out"), ("A", "Download")],
        &[("B", "Back"), ("X", "Remove"), ("A", "Update")],
        &[("< >", "Change"), ("A", "Change"), ("B", "Back")],
    ];
    const SS_ACTIVE_HINTS: [&[(&str, &str)]; 2] = [
        &[("B", "Back"), ("X", "Sign in"), ("A", "Switch")],
        &[("B", "Back"), ("X", "Sign out"), ("A", "Switch")],
    ];
    const SS_OFF_HINTS: [&[(&str, &str)]; 2] = [
        &[("B", "Back"), ("A", "Switch")],
        &[("B", "Back"), ("X", "Sign out"), ("A", "Switch")],
    ];
    let ss_active = footer.status.as_ref().is_some_and(|card| card.badge != "ScreenScraper · Off");
    let mut bottom = kit::hint_bar_top(c.h);
    let mut pill_xs = |list: &[&[(&str, &str)]]| -> Vec<i32> {
        let mut xs = Vec::with_capacity(list.len());
        for cand in list {
            let px = c.w - kit::PAD - kit::pill_width(text, (c.w, c.h), cand);
            if !xs.contains(&px) {
                xs.push(px);
            }
        }
        xs
    };
    let row_xs = pill_xs(&ROW_HINTS);
    let ss_xs = pill_xs(if ss_active { &SS_ACTIVE_HINTS } else { &SS_OFF_HINTS });
    for row in rows {
        if row.desc.trim().is_empty() {
            continue;
        }
        let xs = if row.name == "ScreenScraper" { &ss_xs } else { &row_xs };
        for &px in xs {
            let (t, _) = kit::footer_top(text, &row.desc, c.w, c.h, px, max_lines);
            bottom = bottom.min(t);
        }
    }
    let visible = ((bottom - 12 - top) / row_h).max(1) as usize;
    let first = sel.saturating_add(1).saturating_sub(visible);
    let first = footer.keep_to.map_or(first, |to| first.max((to + 1).min(rows.len()).saturating_sub(visible)).min(sel));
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
    hits.list(sel, rows.len(), 0.0, row_h as f32);
    kit::scrollbar(c, top, visible as i32 * row_h, first, visible, rows.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rows() -> Vec<Row> {
        vec![
            Row { name: "Box art".into(), value: "Download".into(), desc: "Real box art for your games, fetched free online.".into() },
            Row { name: "Pictures".into(), value: "Box art + screenshots".into(), desc: "Box art and screenshots.".into() },
            Row { name: "ScreenScraper".into(), value: "‹ On ›".into(), desc: "Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0)".into() },
            Row { name: "Real spines".into(), value: "On".into(), desc: "Real spines.".into() },
            Row { name: "Real labels".into(), value: "On".into(), desc: "Real labels.".into() },
            Row { name: "Real box backs".into(), value: "Off".into(), desc: "Real box backs.".into() },
            Row { name: "Real manuals".into(), value: "On".into(), desc: "Real manuals.".into() },
        ]
    }

    #[test]
    fn status_card_paints_distinct_progress_and_status_across_themes_and_sizes() {
        let rows = sample_rows();
        let card = StatusCard {
            badge: "ScreenScraper · Signed in as player".into(),
            right: Some("Found 7".into()),
            detail: Some("Looking up 12 of 140 games…".into()),
            progress: Some((12, 140)),
            tone: Tone::Active,
        };
        let prev_font = crate::font_style::get();
        let prev_size = crate::type_scale::get();
        for &(w, h) in &[(1280, 960), (1440, 1440), (1024, 768), (1280, 720)] {
            for &light in &[false, true] {
                for &retro in &[false, true] {
                    for &large in &[false, true] {
                        crate::font_style::set(if retro { crate::font_style::FontStyle::Retro } else { crate::font_style::FontStyle::Barlow });
                        crate::type_scale::set(if large { crate::settings::TextSize::Large } else { crate::settings::TextSize::Normal });
                        crate::palette::scoped(if light { 255 } else { 0 }, || {
                            let mut text = Text::builtin();
                            let mut hits = HitMap::default();

                            let mut with_buf = vec![0u32; (w * h) as usize];
                            let mut c = Canvas::new(&mut with_buf, w, h);
                            paint(&mut c, &mut text, &mut hits, &rows, 2, None, Footer {
                                action: Some("Switch"),
                                alert: false,
                                remove: false,
                                north: Some("Sign out"),
                                keep_to: Some(6),
                                status: Some(card.clone()),
                            });

                            let mut without_buf = vec![0u32; (w * h) as usize];
                            let mut c2 = Canvas::new(&mut without_buf, w, h);
                            paint(&mut c2, &mut text, &mut hits, &rows, 2, None, Footer {
                                action: Some("Switch"),
                                alert: false,
                                remove: false,
                                north: Some("Sign out"),
                                keep_to: Some(6),
                                status: None,
                            });

                            // The highlighted status card and its amber progress accent must visibly change the rendered frame.
                            assert_ne!(with_buf, without_buf, "status card must render visibly at {w}x{h} light={light} retro={retro} large={large}");
                            let amber = pal().amber;
                            let amber_px = with_buf.iter().filter(|&&p| (p & 0x00ff_ffff) == amber).count();
                            assert!(amber_px >= 20, "expected visible amber dot + progress bar at {w}x{h} light={light} retro={retro} large={large}, got {amber_px} px");
                        });
                    }
                }
            }
        }
        crate::font_style::set(prev_font);
        crate::type_scale::set(prev_size);
    }

    #[test]
    fn extras_page_visible_row_count_is_invariant_across_descriptions() {
        let mut rows = sample_rows();
        rows[0].desc = "Real box art for your games, fetched free online.\nBox art downloads free online: no account, only game titles sent. Off skips auto downloads.".into();
        rows[1].desc = "Short.".into();
        rows[2].desc = "No account needed. Signing in (X) raises the daily limit.\nData and media: ScreenScraper.fr (CC BY-NC-SA 4.0)".into();
        rows[3].desc = "A much longer multi-sentence description that wraps across four or more lines on small screens in Large text so any dynamic footer calculation would shrink the visible list.".into();
        rows.push(Row { name: "Cheats".into(), value: "Get".into(), desc: "Optional cheat codes for supported consoles.".into() });
        rows.push(Row { name: "Starter pack".into(), value: "Browse".into(), desc: "Free games to jump right in. Grab one or take them all.".into() });
        let card = StatusCard {
            badge: "ScreenScraper · Signed in as player".into(),
            right: Some("Found 7".into()),
            detail: Some("Looking up 12 of 140 games…".into()),
            progress: Some((12, 140)),
            tone: Tone::Active,
        };
        let was_size = type_scale::get();
        let mut faults = Vec::new();
        for status in [None, Some(card)] {
            let status_tag = if status.is_some() { "status=Some" } else { "status=None" };
            for panel in [(640u32, 480u32), (720, 720), (1024, 768), (1920, 1080)] {
                let logical = crate::scaled_layout::logical_size_for(panel, false);
                crate::scaled_layout::set_step(logical, panel);
                let (w, h) = logical;
                for style in [crate::font_style::FontStyle::Barlow, crate::font_style::FontStyle::Retro] {
                    let _s = crate::font_style::for_this_thread(style, crate::font_style::RetroLetters::Departure);
                    let mut text = Text::new();
                    for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                        type_scale::set(size);
                        let mut counts = Vec::new();
                        let mut firsts = Vec::new();
                        for (sel, action, north, remove) in [
                            (0usize, Some("Download"), None, false),
                            (1, Some("Change"), None, false),
                            (2, Some("Switch"), Some("Sign out"), false),
                            (3, Some("Switch"), None, false),
                            (6, Some("Browse"), None, true),
                        ] {
                            let mut px = vec![0u32; (w * h) as usize];
                            let mut hits = HitMap::default();
                            paint(&mut Canvas::new(&mut px, w, h), &mut text, &mut hits, &rows, sel, None, Footer {
                                action,
                                alert: false,
                                remove,
                                north,
                                keep_to: None,
                                status: status.clone(),
                            });
                            let visible_rows: Vec<usize> = hits.targets().iter().filter_map(|(_, t)| match t {
                                crate::touch::Target::Row(i) => Some(*i),
                                _ => None,
                            }).collect();
                            counts.push((sel, visible_rows.len()));
                            if sel <= 2 {
                                firsts.push((sel, visible_rows.first().copied()));
                            }
                        }
                        if counts.iter().any(|&(_, v)| v != counts[0].1) {
                            faults.push(format!("{status_tag} {panel:?} {style:?} {size:?}: visible row count jumped: {counts:?}"));
                        }
                        if counts[0].1 >= 3 && firsts.iter().any(|&(_, f)| f != Some(0)) {
                            faults.push(format!("{status_tag} {panel:?} {style:?} {size:?}: first row drifted from 0 across sel 0..=2: {firsts:?}"));
                        }
                    }
                }
            }
        }
        crate::scaled_layout::set_step((1280, 720), (1280, 720));
        type_scale::set(was_size);
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }
}
