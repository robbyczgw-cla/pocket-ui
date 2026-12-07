//! Curator → History and the Year (or Month) in review: what a press does and how the pages look, painted from what
//! `play_history` worked out. Nothing here reads a file: the App (`app_history.rs`) opens the pages, gives them the
//! summary, system names, covers and the Echoes card, and acts on what a press asks for. The feature card's preview
//! paints the same functions with made-up history (`play_history::demo`).
//!
//! History: the period's title with Week · Month · Year beside it (L1/R1), one line of numbers, a quiet bar chart
//! of time per day (per week for a year), the most played games as spines (A opens a game's card) and, beside
//! them, the facts the period has: systems, what you leaned into, streaks, comebacks, completed games.
//! Full-screen cards, Left/Right between them, a dot per card; L1/R1 the review before or after.

use crate::gfx::{mix, Canvas};
use crate::pad::Button;
use crate::palette::{pal, MARGIN, STRIPE};
use crate::play_history::{self as ph, Card, GameTime, Period, Review, Span, Summary};
use crate::status_corner::{self, Corner};
use crate::text::{Face, Text};
use crate::touch::Area;

const CONFIRM: Button = Button::East;
const CANCEL: Button = Button::South;
/// Games listed on the History page.
pub const ROWS: usize = 5;

/// The Brick paints this short 4:3 canvas natively. The Plus uses a taller logical canvas, even at 640x480.
fn compact_history(c: &Canvas) -> bool {
    compact_history_wh(c.w, c.h)
}

fn compact_history_wh(w: i32, h: i32) -> bool {
    (740..900).contains(&h) && w * 3 == h * 4
}

/// A touch target a page painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Row(usize),
    Button(Button),
    /// That button pressed this many times: a tab two steps away goes straight there (Year from Week).
    Presses(Button, u8),
}

/// System names for a system id: (full, short), "Game Boy Advance", "GBA".
pub type Names<'a> = &'a dyn Fn(&str) -> (String, String);

fn stripe(system: &str) -> u32 {
    crate::bezel::system_colour(system)
}

// ---- History ---------------------------------------------------------------------------------------------------

/// What a press on History asks for.
#[derive(Debug, PartialEq)]
pub enum Out {
    None,
    Back,
    /// A: the card of this game (an entry of `summary.games`).
    Card(usize),
    /// Another period (L1/R1 another span, Left/Right the one before or after): work it out and `set` it.
    Period(Period),
    /// Y: this month's or year's review.
    Review,
}

#[derive(Clone, Debug)]
pub struct HistoryPage {
    /// The period asked for: its title shows at once.
    pub period: Period,
    /// The numbers, worked out on a thread (`app_history`): None until the first arrive; while another period is
    /// being counted, the last one's stay on screen (a few milliseconds) and A waits.
    pub summary: Option<Summary>,
    pub sel: usize,
    /// The local day now.
    pub today: i64,
}

impl HistoryPage {
    pub fn new(period: Period, today: i64) -> HistoryPage {
        HistoryPage { period, summary: None, sel: 0, today }
    }

    /// The numbers of a period arrived; false (and nothing changes) when another period was asked for since.
    pub fn set(&mut self, summary: Summary) -> bool {
        if summary.period != self.period {
            return false;
        }
        if self.summary.as_ref().is_none_or(|s| s.period != summary.period) {
            self.sel = 0;
        }
        self.summary = Some(summary);
        true
    }

    /// The numbers on screen are the ones of the period asked for.
    pub fn ready(&self) -> bool {
        self.summary.as_ref().is_some_and(|s| s.period == self.period)
    }

    fn rows(&self) -> usize {
        self.summary.as_ref().map_or(0, |s| s.games.len().min(ROWS))
    }

    /// Left goes back as far as the period the log began in; with nothing recorded, nowhere.
    pub fn can_go_back(&self) -> bool {
        self.summary.as_ref().and_then(|s| s.first_day).is_some_and(|d| self.period.first > d)
    }

    /// Right goes up to the period running now, never into the future.
    pub fn can_go_on(&self) -> bool {
        self.period.next().first <= self.today
    }

    /// The period of another span "around" this one: the running one when this one is running, else the one with
    /// this period's first day.
    pub fn span_period(&self, span: Span) -> Period {
        let p = self.period;
        Period::of(span, if p.contains(self.today) { self.today } else { p.first })
    }

    /// A press. Another period is asked for at once (`self.period`); the App counts it and `set`s it.
    pub fn press(&mut self, b: Button) -> Out {
        let p = self.period;
        let at = Span::ALL.iter().position(|s| *s == p.span).unwrap_or(0);
        let wanted = match b {
            Button::Up => {
                self.sel = self.sel.saturating_sub(1);
                None
            }
            Button::Down => {
                self.sel = (self.sel + 1).min(self.rows().saturating_sub(1));
                None
            }
            Button::L1 if at > 0 => Some(self.span_period(Span::ALL[at - 1])),
            Button::R1 if at + 1 < Span::ALL.len() => Some(self.span_period(Span::ALL[at + 1])),
            Button::Left if self.can_go_back() => Some(p.prev()),
            Button::Right if self.can_go_on() => Some(p.next()),
            b if b == CONFIRM && self.ready() && self.rows() > 0 => return Out::Card(self.sel),
            Button::West if p.span != Span::Week => return Out::Review,
            b if b == CANCEL => return Out::Back,
            _ => None,
        };
        match wanted {
            Some(next) => {
                self.period = next;
                Out::Period(next)
            }
            None => Out::None,
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut h = Vec::new();
        if self.ready() && self.rows() > 0 {
            h.push(("A", "Details"));
        }
        // "Period": the tabs at the top name week, month and year; three words here pushed Earlier, later out of the
        // Brick's bar.
        h.push(("L1 R1", "Period"));
        // Y Review before Earlier, later: it is the one way to the month's or year's review, while the title's period
        // shows where Left and Right lead (before 0.9: last of five, a bar with four places never showed it).
        if self.period.span != Span::Week {
            h.push(("Y", "Review"));
        }
        if self.can_go_back() || self.can_go_on() {
            // The span it steps by, one word: the Brick's English bar has room for it next to Y Review ("Earlier, later"
            // never fitted there), and it says what Left and Right do ("Browse" read as the list's).
            h.push(("< >", match self.period.span {
                Span::Week => "Week",
                Span::Month => "Month",
                Span::Year => "Year",
            }));
        }
        h.push(("B", "Back"));
        h
    }
}

/// The line of numbers under the title.
pub fn numbers(s: &Summary, today: i64) -> String {
    if s.is_empty() {
        return match s.first_day {
            Some(d) if s.before_log() => format!("Not recorded: History counts from {}.", ph::date_year(d)),
            _ => format!("Nothing played {}.", s.period.phrase(today)),
        };
    }
    // A session whose end was never recorded has an unknown time, not "under a minute" (`ph::sessions_text`).
    let mut parts = Vec::new();
    if s.secs > 0 || s.untimed == 0 {
        parts.push(format!("{} played", ph::duration(s.secs)));
    }
    parts.push(ph::sessions_text(s.sessions, s.untimed, s.secs));
    parts.push(match s.period.span {
        Span::Week | Span::Month => format!("{} of {} days", s.days_played, s.period.days),
        Span::Year => ph::count(s.days_played as usize, "day", "days"),
    });
    parts.join(" · ")
}

/// The line in the empty chart of a period without play.
pub fn empty_chart(s: &Summary) -> &'static str {
    match s.first_day {
        None => "Games you play show up here, day by day.",
        Some(_) if s.before_log() => "Play from before then isn't in History.",
        Some(_) => "No sessions in these days.",
    }
}

/// A round top for the chart's scale, in seconds: the smallest step at or above the highest bar.
fn scale_top(max: u64) -> u64 {
    const MINUTES: [u64; 18] = [15, 30, 60, 120, 180, 240, 360, 480, 720, 960, 1440, 2160, 2880, 4320, 5760, 7200, 8640, 10_080];
    MINUTES.iter().map(|m| m * 60).find(|s| *s >= max).unwrap_or(max.max(1))
}

fn scale_label(secs: u64) -> String {
    if secs < 3600 {
        format!("{} min", secs / 60)
    } else {
        format!("{} h", secs / 3600)
    }
}

/// The bar chart: time per bar, the scale's top and zero at the left, the days (or months) under it.
pub fn paint_chart(c: &mut Canvas, text: &mut Text, s: &Summary, today: i64, (x, y, w, h): (i32, i32, i32, i32)) {
    let p = pal();
    let grid = p.pick(0x26262a, 0xdcd6ca);
    let n = s.bars.len().max(1) as i32;
    let max = s.bars.iter().map(|b| b.secs).max().unwrap_or(0);
    let top = scale_top(max);
    c.rect(x, y + h, w, 2, grid);
    c.rect(x, y, w, 1, grid);
    if max > 0 {
        // No scale for a chart without a known time (only sessions without an end): nothing to measure.
        text.draw_right(c, Face::Body, 21, x - 14, y + 8, p.dust, &scale_label(top));
    }
    text.draw_right(c, Face::Body, 21, x - 14, y + h + 7, p.dust, "0");
    let slot = w as f32 / n as f32;
    let bar_w = ((slot * 0.62).round() as i32).max(3);
    for (i, b) in s.bars.iter().enumerate() {
        let bx = x + (slot * i as f32 + (slot - bar_w as f32) / 2.0).round() as i32;
        let now = (b.first..b.first + b.days).contains(&today);
        if b.first > today || s.first_day.is_none_or(|d| b.first + b.days <= d) {
            // Days still to come, or from before the log began (not recorded, not "no play"): nothing to mark.
            continue;
        }
        if b.secs == 0 && b.untimed > 0 {
            // Played, but no end was recorded (pocket-ui or the Pocket stopped): a ring over the line, no height to
            // pretend a time.
            let r = (bar_w / 4).clamp(4, 9);
            let (cx, cy) = (bx + bar_w / 2, y + h - r - 8);
            c.disc(cx, cy, r, if now { p.chalk } else { mix(p.dust, p.chalk, 70) });
            c.disc(cx, cy, (r - 3).max(1), p.void);
            continue;
        }
        if b.secs == 0 {
            // A day without play: a small mark on the line, so the days stay countable.
            c.rect(bx, y + h - 4, bar_w, 4, mix(p.spine, p.dust, 60));
            continue;
        }
        let bh = ((b.secs as f64 / top as f64) * h as f64).round().max(3.0) as i32;
        let colour = if now { p.chalk } else { mix(p.dust, p.chalk, 70) };
        c.rect(bx, y + h - bh, bar_w, bh, colour);
    }
    // Under the bars: the weekdays, every seventh day of a month, the months of a year.
    let label_y = y + h + 36;
    // The labels' ink from their letters' top to their descenders (tests/brick_proportions.rs).
    let px21 = crate::type_scale::px(21) as i32;
    crate::shares::mark("history-days", x, label_y - px21 * 3 / 4, w, px21 * 3 / 4 + px21 / 3);
    let label_at = |i: usize, label: &str, text: &mut Text, c: &mut Canvas| {
        let cx = x + (slot * (i as f32 + 0.5)).round() as i32;
        let lw = text.width(Face::Body, 21, label);
        text.draw(c, Face::Body, 21, (cx - lw / 2).clamp(x - 8, x + w - lw), label_y, p.dust, label);
    };
    match s.period.span {
        Span::Week => {
            for (i, d) in ph::WEEKDAYS.iter().enumerate() {
                label_at(i, d, text, c);
            }
        }
        Span::Month => {
            for i in (0..s.bars.len()).step_by(7) {
                label_at(i, &(i + 1).to_string(), text, c);
            }
        }
        Span::Year => {
            // Each month under the week its first day falls in.
            for (i, b) in s.bars.iter().enumerate() {
                if let Some(first) = (b.first..b.first + b.days).find(|d| ph::civil(*d).2 == 1) {
                    label_at(i, &ph::MONTHS[ph::civil(first).1 as usize - 1][..3], text, c);
                }
            }
        }
    }
}

/// The streak fact: the period's longest run of days and the one running now. When the longest is the one running
/// (it began before the period, so the period sees only its end), one figure: the run as it is.
pub fn streak_line(s: &Summary, today: i64) -> Option<String> {
    let longest = s.longest_streak.filter(|st| st.days >= 2);
    let running = (s.current_streak >= 2).then_some(s.current_streak);
    let up_to = |st: &ph::Streak| if st.to == today { "up to today" } else { "up to yesterday" };
    match (longest, running) {
        (Some(st), Some(n)) if st.to >= today - 1 => Some(format!("{n} days in a row, {}", up_to(&st))),
        (Some(st), Some(n)) => Some(format!("Longest {} days; now {n} days in a row", st.days)),
        (Some(st), None) => Some(format!("Longest {} days in a row", st.days)),
        (None, Some(n)) => Some(format!("{n} days in a row")),
        (None, None) => None,
    }
}

/// The facts beside the games, as (heading, line) pairs, the most telling first.
pub fn facts(s: &Summary, today: i64, names: Names) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // First what the numbers leave out: it qualifies all of them, so it is never the line that doesn't fit.
    if let Some(d) = s.counting_since {
        let line = if s.set_aside {
            format!("{}: an older history file could not be read", ph::date(d))
        } else {
            format!("{}: play before that is not in these numbers", ph::date(d))
        };
        out.push(("Counted since".to_string(), line));
    }
    if s.damaged {
        out.push(("Not counted".to_string(), "Part of the history file could not be read".to_string()));
    }
    if !s.systems.is_empty() {
        let line = s.systems.iter().take(3).map(|x| format!("{} {}", names(&x.system).1, ph::time_text(x.secs, x.untimed, false))).collect::<Vec<_>>().join(" · ");
        out.push(("Systems".to_string(), line));
    }
    if !s.leaned_into.is_empty() {
        out.push(("Mostly".to_string(), crate::curator::features::capitalise(&s.leaned_into)));
    }
    out.extend(streak_line(s, today).map(|l| ("Streak".to_string(), l)));
    if let Some(cb) = s.comebacks.first() {
        out.push(("Back after a long break".to_string(), format!("{}, after {}", cb.game.name, ph::gap(cb.gap_days))));
    }
    if !s.completed.is_empty() {
        let names: Vec<&str> = s.completed.iter().map(|(g, _)| g.name.as_str()).collect();
        out.push(("Completed".to_string(), names.join(" · ")));
    }
    if s.new_games > 0 {
        out.push(("New to you".to_string(), format!("{} played for the first time", ph::count(s.new_games as usize, "game", "games"))));
    }
    out
}

/// A spine or, selected, the paper label; returns the (text, secondary) colours.
fn row_back(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), stripe_colour: u32, selected: bool) -> (u32, u32) {
    let p = pal();
    c.rect(x, y, w, h, if selected { p.label } else { p.spine });
    if selected {
        crate::game_card::lift_shadow(c, x, y + h, w, p.t);
    }
    c.rect(x, y, STRIPE, h, if selected { stripe_colour } else { mix(stripe_colour, p.spine, 150) });
    if selected {
        (p.ink, p.label_dust)
    } else {
        (p.chalk, p.dust)
    }
}

/// The top line: the page's place, left (cut short before the corner); the status corner, right.
fn top_line(c: &mut Canvas, text: &mut Text, place: &str, corner: Option<&Corner>) {
    let right = c.w - MARGIN;
    let left = corner.map_or(right, |k| k.paint(c, text, right, 72, pal().dust));
    let place = text.fit(Face::Body, 28, place, status_corner::room_left_of(left, right) - MARGIN);
    text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, &place);
}

/// Paints History; returns its touch targets. `corner`: the status corner for the top right.
pub fn paint_history(c: &mut Canvas, text: &mut Text, page: &HistoryPage, names: Names, corner: Option<&Corner>) -> Vec<(Area, Hit)> {
    let p = pal();
    let period = page.period;
    let mut hits = Vec::new();
    c.clear(p.void);
    top_line(c, text, "Curator · History", corner);
    // Week · Month · Year, right; the selected one in chalk with a rule under it.
    let mut tx = c.w - MARGIN;
    let at = Span::ALL.iter().position(|x| *x == period.span).unwrap_or(0);
    for (i, span) in Span::ALL.iter().enumerate().rev() {
        let lw = text.width(Face::Body, 28, span.label());
        tx -= lw;
        let on = *span == period.span;
        text.draw(c, Face::Body, 28, tx, 156, if on { p.chalk } else { p.dust }, span.label());
        if on {
            c.rect(tx, 168, lw, 3, p.chalk);
        } else {
            // As many steps as the tab is away: a tap on Year from Week opens Year, not Month.
            hits.push((Area::new(tx - 12, 112, lw + 24, 72), Hit::Presses(if i < at { Button::L1 } else { Button::R1 }, at.abs_diff(i) as u8)));
        }
        tx -= 36;
    }
    // The title is the period asked for at once; the numbers follow from the thread a moment later.
    let title = text.fit(Face::Title, 67, &period.label(page.today), tx - MARGIN - 24);
    // The line under it (208) is known now: the title stands higher by as much as their letters would meet (Large on the
    // 720x720 square in Vietnamese, "Tuần này" over "Không chơi game nào tuần này.").
    let under = page.summary.as_ref().map_or_else(|| "Counting…".to_string(), |s| text.fit(Face::Body, 28, &numbers(s, page.today), c.w - 2 * MARGIN));
    let lift = text.lower_under((Face::Title, 67, &title), (Face::Body, 28, &under), 48);
    text.draw(c, Face::Title, 67, MARGIN, 160 - lift, p.chalk, &title);
    // On a screen with fewer than 1080 lines (the Mini V1's 960) the chart gives up most of the difference, so the
    // five most played games still end above the hints (docs/DEVICES.md).
    // On 768 lines (the Brick, painted natively) and the Smart Pro's 720 the chart keeps the RG35XX Plus's share of the
    // height (116 of 960 lines) where the five slimmer rows still end above the hints: they get what they need first,
    // the chart the rest, at least 54 px. The day labels under the chart keep clear of "Most played" and "Systems"
    // (on the Brick they ran into each other, 20.11.2026).
    let on_768 = crate::kit::short_screen(c.h);
    let label_gap = 44 + crate::type_scale::px(21) as i32 * 4 / 3;
    let (gap_768, least_768) = if c.h < 768 { (4, 40) } else { (6, 46) };
    // 14 px between the fifth row and the hints, as a breath (the Plus has more).
    let ch_768 = (crate::kit::content_bottom(c.h) - 14 - 240 - label_gap - (20 + ROWS as i32 * (least_768 + gap_768) - gap_768)).clamp(54, c.h * 116 / 960);
    let short = if on_768 { 0 } else { (1080 - c.h).max(0) * 2 / 3 };
    let (cx, cy, cw, ch) = if on_768 { (MARGIN + 72, 240, c.w - 2 * MARGIN - 72, ch_768) } else { (MARGIN + 72, 256, c.w - 2 * MARGIN - 72, 196 - short) };
    let Some(s) = page.summary.as_ref() else {
        text.draw(c, Face::Body, 28, MARGIN, 208, p.dust, "Counting…");
        c.rect(cx, cy + ch, cw, 2, p.pick(0x26262a, 0xdcd6ca));
        return hits;
    };
    let line = text.fit(Face::Body, 28, &numbers(s, page.today), c.w - 2 * MARGIN);
    text.draw(c, Face::Body, 28, MARGIN, 208, p.dust, &line);

    let ch = if s.is_empty() {
        paint_empty_chart(c, text, empty_chart(s), (cx, cy, cw, ch))
    } else {
        paint_chart(c, text, s, page.today, (cx, cy, cw, ch));
        crate::shares::mark("history-chart", cx, cy, cw, ch);
        ch
    };
    for (b, x0, x1) in [(Button::Left, 0, c.w / 2), (Button::Right, c.w / 2, c.w)] {
        hits.push((Area::new(x0, cy, x1 - x0, ch + 50), Hit::Button(b)));
    }

    // The most played games, left.
    let compact = compact_history(c);
    let (lw, column_gap) = if compact {
        ((c.w - 2 * MARGIN) * 620 / (1280 - 2 * MARGIN), c.w * 44 / 1280)
    } else {
        (620, 44)
    };
    let lx = MARGIN;
    let top = if on_768 { cy + ch + label_gap } else { 548 - short };
    if !s.games.is_empty() {
        text.draw(c, Face::Body, 21, lx, top, p.dust, "Most played");
        crate::shares::mark("history-below", lx, top - crate::type_scale::px(21) as i32 * 3 / 4, c.w - 2 * MARGIN, 1);
        let (row, gap) = (crate::type_scale::row(64, 37), 8);
        let (row, gap) = if on_768 { (row * 3 / 4, 6) } else { (row, gap) };
        // Under 768 lines (1280x720) the gaps are 4 px and a row may go down to 36: at 44 the fifth row ran under the bar.
        let (gap, least) = if c.h < 768 { (4, 36) } else { (gap, 44) };
        // The five rows end over the hint bar with a breath, whatever the text size makes of a row (the RG35XX Plus's
        // rows, at the Brick's millimetres, shrank to end 11 px over it).
        let bottom = crate::kit::content_bottom(c.h) - if on_768 { 14 } else { 6 };
        let row = row.min(((bottom - (top + 20) + gap) / ROWS as i32 - gap).max(least));
        for (i, g) in s.games.iter().take(ROWS).enumerate() {
            let y = top + 20 + i as i32 * (row + gap);
            crate::shares::mark("history-row", lx, y, lw, row);
            let selected = i == page.sel;
            let (fg, dim) = row_back(c, (lx, y, lw, row), stripe(&g.system), selected);
            let side = format!("{} · {}", names(&g.system).1, ph::time_text(g.secs, g.untimed, false));
            let sw = text.width(Face::Body, 24, &side);
            // A game without a name in the log (an old file's record): its file name.
            let fallback;
            let name = if g.name.is_empty() {
                fallback = std::path::Path::new(&g.path).file_stem().map_or_else(|| "Unknown game".to_string(), |n| n.to_string_lossy().into_owned());
                fallback.as_str()
            } else {
                g.name.as_str()
            };
            let name = text.fit(Face::Title, 37, name, lw - STRIPE - 24 - sw - 40);
            text.draw(c, Face::Title, 37, lx + STRIPE + 20, y + row / 2 + crate::type_scale::base(13, 37), fg, &name);
            text.draw_right(c, Face::Body, 24, lx + lw - 20, y + row / 2 + crate::type_scale::base(9, 24), dim, &side);
            hits.push((Area::new(lx, y, lw, row), Hit::Row(i)));
        }
    }
    // The facts, right (or across, when nothing was played).
    let fx = if s.games.is_empty() { MARGIN } else { lx + lw + column_gap };
    let fw = c.w - MARGIN - fx;
    let bottom = crate::kit::content_bottom(c.h);
    let (step, tail, fact_gap) = if compact {
        let gap = c.h / 192;
        (crate::type_scale::line(28, gap), c.h / 80, crate::type_scale::line(21, gap))
    } else {
        (crate::type_scale::line(28, 10), 30, 56)
    };
    let mut entries = facts(s, page.today, names);
    if compact {
        // On the Brick, the streak gets room before the genre summary.
        if let Some(i) = entries.windows(2).position(|pair| pair[0].0 == "Mostly" && pair[1].0 == "Streak") {
            entries.swap(i, i + 1);
        }
    }
    let mut y = top;
    for (head, line) in entries {
        let max_lines = if compact && head == "Systems" { 3 } else { 2 };
        let lines = fact_lines(text, &line, fw);
        let height = lines.len().min(max_lines) as i32 * step;
        if y + height + tail > bottom {
            break;
        }
        text.draw(c, Face::Body, 21, fx, y, p.dust, &head);
        for (k, l) in lines.iter().take(max_lines).enumerate() {
            text.draw(c, Face::Body, 28, fx, y + step + k as i32 * step, p.chalk, l);
        }
        y += height + fact_gap;
    }
    hits
}

/// The empty chart fits the notebook and its sentence together. On the Brick the empty chart can borrow space
/// from the missing game rows, so the notebook stays whole even with large text.
fn paint_empty_chart(c: &mut Canvas, text: &mut Text, msg: &str, chart: (i32, i32, i32, i32)) -> i32 {
    let p = pal();
    let (cx, cy, cw, _) = chart;
    let lw = text.width(Face::Body, 28, msg);
    let l = empty_chart_layout(c.w, c.h, chart, lw);
    if let Some((k, x, y)) = l.art {
        crate::ui_art::paint(c, crate::ui_art::Art::History, x, y, k);
    }
    c.rect(cx, cy + l.ch, cw, 2, p.pick(0x26262a, 0xdcd6ca));
    text.draw(c, Face::Body, 28, l.text_x, l.baseline, p.dust, msg);
    l.ch
}

/// Where the empty chart puts its notebook and its sentence.
#[derive(Debug)]
struct EmptyChart {
    /// The notebook's scale and top left corner, if it is drawn.
    art: Option<(i32, i32, i32)>,
    /// The sentence's left end and baseline (body text, 28 px design size).
    text_x: i32,
    baseline: i32,
    /// The chart's height, the line under it at `cy + ch`.
    ch: i32,
}

fn empty_chart_layout(w: i32, h: i32, (cx, cy, cw, ch): (i32, i32, i32, i32), lw: i32) -> EmptyChart {
    let art = crate::ui_art::Art::History;
    let mid = cx + cw / 2;
    let centred = mid - lw / 2;
    if compact_history_wh(w, h) {
        let (aw, ah) = crate::ui_art::size(art, 1);
        let gap = h / 80;
        let baseline = cy + 2 * gap + ah + crate::type_scale::px(28) as i32;
        return EmptyChart { art: Some((1, mid - aw / 2, cy + gap)), text_x: centred, baseline, ch: ch.max(baseline - cy + gap) };
    }
    // The notebook above the sentence, 28 px above its capitals as `ui_art::above_words` places an empty page's
    // picture, the two as one stack in the chart's middle. A short chart (640x480 painted at 1280x960) has no room for
    // the stack: the notebook stands beside the sentence; where even that doesn't fit (1280x720's band is lower than
    // the notebook), it is left out. Before 05.12.2026 the words were moved down under the picture and then pulled back
    // up into the band, onto it.
    let base = cy + ch / 2 + crate::type_scale::base(10, 28);
    let cap_h = crate::type_scale::px(28) as i32 * 3 / 4;
    let desc = crate::type_scale::px(28) as i32 / 4;
    let big = crate::ui_art::empty_scale(h);
    for k in [big, 1] {
        // The notebook, 28 px, then the sentence, as one stack in the band's middle.
        let (aw, ah) = crate::ui_art::size(art, k);
        let stack = ah + 28 + cap_h + desc;
        let y = cy + (ch - stack) / 2;
        if ah > 0 && y >= cy + 4 && y + stack <= cy + ch - 4 {
            return EmptyChart { art: Some((k, mid - aw / 2, y)), text_x: centred, baseline: y + ah + 28 + cap_h, ch };
        }
    }
    const BESIDE: i32 = 24;
    for k in [big, 1] {
        let (aw, ah) = crate::ui_art::size(art, k);
        if ah > 0 && ah + 8 <= ch && aw + BESIDE + lw <= cw {
            let x = mid - (aw + BESIDE + lw) / 2;
            return EmptyChart { art: Some((k, x, cy + (ch - ah) / 2)), text_x: x + aw + BESIDE, baseline: base, ch };
        }
    }
    EmptyChart { art: None, text_x: centred, baseline: base, ch }
}

/// A fact's lines in a column `fw` wide: a list ("SNES 3 h 39 min · N64 1 h 36 min", "Futuristic racing · score chasing")
/// breaks between its items, so a line never starts or ends with the dot and an item stays whole where it fits (the
/// Brick's former narrow column put a lone "·" on the second line, 20.11.2026); a single item wider than the column wraps.
fn fact_lines(text: &mut Text, line: &str, fw: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for item in line.split(" · ").map(str::trim).filter(|i| !i.is_empty()) {
        let joined = if cur.is_empty() { item.to_string() } else { format!("{cur} · {item}") };
        if text.width(Face::Body, 28, &joined) <= fw {
            cur = joined;
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if text.width(Face::Body, 28, item) <= fw {
            cur = item.to_string();
        } else {
            out.extend(text.wrap_prose(Face::Body, 28, item, fw));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---- the review --------------------------------------------------------------------------------------------------

/// What a press on the review asks for.
#[derive(Debug, PartialEq)]
pub enum ReviewOut {
    None,
    Back,
    /// A on a card about one game: its card.
    Card(GameTime),
    /// L1/R1: the review of the period before or after.
    Period(Period),
    /// Y on the last card: the two posters are made and saved (`year_shelf::poster`).
    Posters,
}

#[derive(Clone, Debug)]
pub struct ReviewPage {
    /// The year or month asked for.
    pub period: Period,
    /// Its cards, worked out on a thread (`app_history`); the last period's while another is counted.
    pub review: Option<Review>,
    pub card: usize,
    pub today: i64,
    /// When the card on screen came up: its animation runs from then (`year_shelf::ANIM`). None: at rest.
    pub since: Option<std::time::Instant>,
    /// The day the log's first dated session was on, from the last cards counted: L1 keeps working while another
    /// period is counted.
    pub first_day: Option<i64>,
}

/// The game a card is about, if it is about one (A opens its card).
pub fn card_game(card: &Card) -> Option<GameTime> {
    match card {
        Card::TopGame { game, .. } => Some(game.clone()),
        Card::First { moment, .. } => Some(moment.game.clone()),
        Card::Sittings { longest: Some(m), back: None } => Some(m.game.clone()),
        Card::Sittings { longest: None, back: Some(b) } => Some(b.game.clone()),
        Card::Trophies { games, .. } if games.len() == 1 => Some(games[0].0.clone()),
        _ => None,
    }
}

impl ReviewPage {
    pub fn new(period: Period, today: i64) -> ReviewPage {
        ReviewPage { period, review: None, card: 0, today, since: Some(std::time::Instant::now()), first_day: None }
    }

    /// The cards of a period arrived; false when another period was asked for since.
    pub fn set(&mut self, review: Review) -> bool {
        if review.period != self.period {
            return false;
        }
        self.first_day = review.summary.first_day;
        self.review = Some(review);
        self.card = 0;
        self.since = Some(std::time::Instant::now());
        true
    }

    pub fn ready(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.period == self.period)
    }

    /// The card on screen, once its period's cards are there.
    pub fn current(&self) -> Option<&Card> {
        self.review.as_ref().filter(|_| self.ready()).and_then(|r| r.cards.get(self.card))
    }

    /// The last card, with something played: Y saves the posters.
    pub fn on_finale(&self) -> bool {
        matches!(self.current(), Some(Card::Finale { .. }))
    }

    /// L1 goes back as far as the year (or month) the log began in.
    pub fn can_go_back(&self) -> bool {
        self.review.as_ref().and_then(|r| r.summary.first_day).or(self.first_day).is_some_and(|d| self.period.first > d)
    }

    pub fn can_go_on(&self) -> bool {
        self.period.next().first <= self.today
    }

    pub fn press(&mut self, b: Button) -> ReviewOut {
        let n = self.review.as_ref().filter(|_| self.ready()).map_or(0, |r| r.cards.len());
        let p = self.period;
        let was = self.card;
        let wanted = match b {
            Button::Left => {
                self.card = self.card.saturating_sub(1);
                None
            }
            Button::Right => {
                self.card = (self.card + 1).min(n.saturating_sub(1));
                None
            }
            Button::L1 if self.can_go_back() => Some(p.prev()),
            Button::R1 if self.can_go_on() => Some(p.next()),
            Button::West if self.on_finale() => return ReviewOut::Posters,
            b if b == CONFIRM => return self.current().and_then(card_game).map_or(ReviewOut::None, ReviewOut::Card),
            b if b == CANCEL => return ReviewOut::Back,
            _ => None,
        };
        if self.card != was {
            self.since = Some(std::time::Instant::now());
        }
        match wanted {
            Some(next) => {
                // The other period's cards come from the thread; until then "Counting…", never the cards of a period
                // seen before (they would show at the card left there, then jump back to the first).
                self.period = next;
                self.review = None;
                self.card = 0;
                self.since = Some(std::time::Instant::now());
                ReviewOut::Period(next)
            }
            None => ReviewOut::None,
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let mut h = Vec::new();
        if self.on_finale() {
            h.push(("Y", "Save poster"));
        }
        if self.review.as_ref().is_some_and(|r| r.cards.len() > 1) {
            h.push(("< >", "Cards"));
        }
        if self.current().and_then(card_game).is_some() {
            h.push(("A", "Details"));
        }
        if self.can_go_back() || self.can_go_on() {
            h.push(("L1 R1", if self.period.span == Span::Year { "Year" } else { "Month" }));
        }
        h.push(("B", "Back"));
        h
    }
}

/// Paints the review's current card (`year_shelf`) `t` seconds after it came up; `stage`: its games' cases, the TV, the
/// photos. Returns its touch targets: the left and right thirds step through the cards, the middle is A.
pub fn paint_review(c: &mut Canvas, text: &mut Text, page: &ReviewPage, names: Names, corner: Option<&Corner>, stage: &crate::year_shelf::Stage, t: f32) -> Vec<(Area, Hit)> {
    let p = pal();
    let mut header = |c: &mut Canvas, text: &mut Text, place: &str| top_line(c, text, place, corner);
    let Some(r) = page.review.as_ref().filter(|_| page.ready()) else {
        // The title is the period asked for at once; its cards follow from the thread a moment later.
        c.clear(p.void);
        let title = page.period.label(page.today);
        let place = match page.period.span {
            Span::Year => format!("Your {} on pocket-ui", page.period.year()),
            _ => format!("Month in review · {title}"),
        };
        header(c, text, &place);
        text.draw(c, Face::Body, 28, MARGIN, 330, p.dust, "Counting…");
        return Vec::new();
    };
    crate::year_shelf::paint_card(c, text, r, page.card, stage, names, t, &mut header);
    vec![(Area::new(0, 100, c.w / 3, c.h - 220), Hit::Button(Button::Left)), (Area::new(c.w * 2 / 3, 100, c.w / 3, c.h - 220), Hit::Button(Button::Right)), (Area::new(c.w / 3, 260, c.w / 3, 500), Hit::Button(CONFIRM))]
}

#[cfg(test)]
mod tests {

    /// 05.12.2026: on 640x480 (painted at 1280x960) and 1280x720 the empty week's notebook stood on its own sentence
    /// ("Games you play show up here, day by day."): the picture was placed above the words and the words were then
    /// pulled back up into the chart's short band. Every screen: the notebook ends above the sentence's capitals, and
    /// the sentence stays inside the chart.
    #[test]
    fn the_empty_charts_notebook_never_stands_on_its_sentence() {
        for (w, h) in [(1280, 960), (1280, 720), (1024, 768), (1240, 1080), (1920, 1080), (1440, 1440), (720, 720)] {
            let on_768 = crate::kit::short_screen(h);
            let label_gap = 44 + crate::type_scale::px(21) as i32 * 4 / 3;
            let (gap_768, least_768) = if h < 768 { (4, 40) } else { (6, 46) };
            let ch_768 = (crate::kit::content_bottom(h) - 14 - 240 - label_gap - (20 + ROWS as i32 * (least_768 + gap_768) - gap_768)).clamp(54, h * 116 / 960);
            let short = if on_768 { 0 } else { (1080 - h).max(0) * 2 / 3 };
            let chart = if on_768 { (MARGIN + 72, 240, w - 2 * MARGIN - 72, ch_768) } else { (MARGIN + 72, 256, w - 2 * MARGIN - 72, 196 - short) };
            // The English sentence and a longer translation.
            for lw in [520, 760] {
            let l = empty_chart_layout(w, h, chart, lw);
            let caps = l.baseline - crate::type_scale::px(28) as i32 * 3 / 4;
            let desc = l.baseline + crate::type_scale::px(28) as i32 / 4;
            if let Some((k, x, y)) = l.art {
                let (aw, ah) = crate::ui_art::size(crate::ui_art::Art::History, k);
                let apart = y + ah + 8 <= caps || x + aw + 8 <= l.text_x || l.text_x + lw + 8 <= x || desc + 8 <= y;
                assert!(apart, "{w}x{h}: notebook ({x},{y} {aw}x{ah}) on the sentence (x {} from {caps} to {desc})", l.text_x);
                assert!(y >= chart.1, "{w}x{h}: notebook above the chart");
            }
            assert!(desc <= chart.1 + l.ch, "{w}x{h}: the sentence runs into the chart's line");
            // Where the chart is tall enough the notebook is there (only 1280x720's short band leaves it out).
            if chart.3 >= 110 {
                assert!(l.art.is_some(), "{w}x{h}: room for the notebook but none drawn");
            }
            // A full-height chart (196 px) stacks the notebook above the sentence.
            if chart.3 >= 196 {
                let (k, _, y) = l.art.unwrap();
                let (_, ah) = crate::ui_art::size(crate::ui_art::Art::History, k);
                assert!(y + ah + 8 <= caps && l.text_x == chart.0 + chart.2 / 2 - lw / 2, "{w}x{h}: notebook not above the sentence");
            }
            }
        }
    }
    use super::*;
    use crate::play_history::{day_of, review, summarise, Plain};
    use crate::play_log::{build, Game, Log, Session};

    fn demo_log(today: i64) -> Log {
        crate::play_history::demo(&crate::play_history::demo_games(), today, 3600)
    }

    /// A page as the App keeps it: asked for, then the thread's numbers set.
    fn page(log: &Log, span: Span, today: i64) -> HistoryPage {
        let mut p = HistoryPage::new(Period::of(span, today), today);
        assert!(p.set(summarise(log, p.period, today, &Plain)));
        p
    }

    #[test]
    fn brick_empty_history_keeps_the_notebook_clear_of_the_sentence() {
        let today = day_of(2026, 10, 23);
        let page = page(&Log::default(), Span::Week, today);
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        for size in [crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
            crate::type_scale::set(size);
            let mut pixels = vec![0; 1024 * 768];
            let mut c = Canvas::new(&mut pixels, 1024, 768);
            paint_history(&mut c, &mut Text::new(), &page, &names, None);
            let rows = || pixels.chunks_exact(1024).enumerate().skip(240);
            let art_bottom = rows().filter(|(_, row)| row[494..602].contains(&0xfdf6ec)).map(|(y, _)| y).last()
                .expect("notebook paper is visible");
            let first_word = rows().find(|(_, row)| row[320..480].iter().any(|&px| px != pal().void))
                .expect("sentence is visible").0;
            assert!(art_bottom < first_word, "{size:?}: notebook ends at {art_bottom}, sentence starts at {first_word}");
        }
    }

    #[test]
    fn brick_history_shows_whole_system_times_and_the_streak() {
        let today = day_of(2026, 10, 23);
        let mut page = page(&demo_log(today), Span::Week, today);
        let summary = page.summary.as_mut().unwrap();
        summary.systems.truncate(3);
        for (system, (id, mins)) in summary.systems.iter_mut().zip([("snes", 219), ("n64", 96), ("gba", 90)]) {
            system.system = id.into();
            system.secs = mins * 60;
        }
        summary.leaned_into = "Japanese RPG · score chasing".into();
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        for size in [crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
            crate::type_scale::set(size);
            let mut pixels = vec![0; 1024 * 768];
            let mut c = Canvas::new(&mut pixels, 1024, 768);
            let mut text = Text::new();
            let hits = paint_history(&mut c, &mut text, &page, &names, None);
            let row = hits.iter().find(|(_, hit)| *hit == Hit::Row(0)).expect("first game").0;
            assert!((row.w as f32 / 1024.0 - 620.0 / 1280.0).abs() <= 0.05, "games column: {row:?}");
            let systems = "SNES 3 h 39 min · N64 1 h 36 min · GBA 1 h 30 min";
            let facts_width = 1024 - MARGIN - row.x - row.w - 44 * 1024 / 1280;
            let lines = fact_lines(&mut text, systems, facts_width);
            for system in systems.split(" · ") {
                assert!(lines.iter().any(|line| line.contains(system)), "{size:?}: {system} in {lines:?}");
            }

            let p = pal();
            // Look for the heading's raster in the facts column. Paint the reference with the same font and colours.
            let mut reference = [p.void; 128 * 32];
            let mut c = Canvas::new(&mut reference, 128, 32);
            text.draw(&mut c, Face::Body, 21, 0, 26, p.dust, "Streak");
            let ink = reference.chunks_exact(128).position(|line| line.iter().any(|&px| px != p.void)).unwrap();
            let x_start = (row.x + row.w) as usize;
            let x_end = (1024 - MARGIN) as usize - 128;
            let bottom = crate::kit::content_bottom(768) as usize;
            assert!((row.y as usize..bottom).any(|y| {
                (x_start..=x_end).any(|x| pixels[y * 1024 + x..y * 1024 + x + 128] == reference[ink * 128..(ink + 1) * 128])
            }), "{size:?}: the Streak heading should be visible above the hints");
        }
    }

    /// A list of facts breaks between its items in a narrow column (the Brick's, 264 px): no line is a lone dot or
    /// starts or ends with one, and an item that fits stays on one line.
    #[test]
    fn a_fact_list_breaks_between_its_items() {
        let mut text = Text::new();
        for fw in [180, 264, 320, 420] {
            for line in ["SNES 3 h 39 min · N64 1 h 36 min · GBA 1 h 30 min", "Futuristic racing · score chasing", "GBA 13 min · PS1 1 min · GB under 1 min"] {
                let lines = fact_lines(&mut text, line, fw);
                for l in &lines {
                    assert!(!l.trim().is_empty() && !l.trim_start().starts_with('·') && !l.trim_end().ends_with('·'), "{fw}: {lines:?}");
                }
                for item in line.split(" · ") {
                    if text.width(Face::Body, 28, item) <= fw {
                        assert!(lines.iter().any(|l| l.contains(item)), "{fw}: {item} whole in {lines:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn history_moves_through_games_spans_and_periods() {
        let today = day_of(2026, 10, 23);
        let log = demo_log(today);
        let mut p = page(&log, Span::Month, today);
        assert!(p.summary.as_ref().unwrap().games.len() >= ROWS);
        for _ in 0..10 {
            p.press(Button::Down);
        }
        assert_eq!(p.sel, ROWS - 1, "the list stops at its last row");
        assert_eq!(p.press(CONFIRM), Out::Card(ROWS - 1));
        assert_eq!(p.press(Button::R1), Out::Period(Period::of(Span::Year, today)));
        assert_eq!(p.period, Period::of(Span::Year, today), "the period asked for is the page's at once");
        assert!(!p.ready());
        assert_eq!(p.press(CONFIRM), Out::None, "A waits for the numbers");
        assert!(!p.set(summarise(&log, Period::of(Span::Month, today), today, &Plain)), "numbers of a period no longer asked for are dropped");
        assert_eq!(p.press(Button::L1), Out::Period(Period::of(Span::Month, today)));
        assert_eq!(p.press(Button::L1), Out::Period(Period::of(Span::Week, today)));
        assert_eq!(p.press(Button::Right), Out::None, "no week after this one yet");
        p.set(summarise(&log, p.period, today, &Plain));
        assert_eq!(p.press(Button::R1), Out::Period(Period::of(Span::Month, today)));
        p.set(summarise(&log, p.period, today, &Plain));
        assert_eq!(p.press(Button::Left), Out::Period(Period::of(Span::Month, today).prev()));
        p.set(summarise(&log, p.period, today, &Plain));
        assert_eq!(p.sel, 0);
        assert_eq!(p.press(Button::West), Out::Review);
        assert_eq!(p.press(CANCEL), Out::Back);
        // A past month: L1 takes the week it began with, Right the month after.
        assert_eq!(p.press(Button::Right), Out::Period(Period::of(Span::Month, today)));
        p.set(summarise(&log, p.period, today, &Plain));
        p.press(Button::Left);
        p.set(summarise(&log, p.period, today, &Plain));
        assert_eq!(p.press(Button::L1), Out::Period(Period::of(Span::Week, day_of(2026, 9, 1))));
        // A week has no review.
        let mut w = page(&log, Span::Week, today);
        assert_eq!(w.press(Button::West), Out::None);
        assert!(!w.hints().iter().any(|h| h.0 == "Y"));
        // Since 0.9: on the Brick's 1024-px bar in English, "< > Month" fits beside Y Review ("Earlier, later" never did).
        {
            let _en = crate::i18n::for_this_thread(crate::i18n::Lang::En);
            let p = page(&log, Span::Month, today);
            let shown = crate::kit::shown_hints(&mut crate::text::Text::new(), (1024, 768), &p.hints());
            assert!(p.hints().contains(&("< >", "Month")), "a month with one before it steps by a month: {:?}", p.hints());
            assert!(shown.contains(&("< >", "Month")) && shown.contains(&("Y", "Review")), "{shown:?}");
        }
        // Found in the 0.9 hint-bar check: on a month or a year a bar with four places names Y Review.
        for span in [Span::Month, Span::Year] {
            let p = page(&log, span, today);
            assert!(crate::kit::top_hints(&p.hints(), crate::kit::MAX_HINTS).iter().any(|h| *h == ("Y", "Review")), "{:?}", p.hints());
        }
    }

    #[test]
    fn left_stops_at_the_period_the_log_began_in() {
        let today = day_of(2026, 10, 23);
        let games = vec![Game { path: "/storage/roms/gb/Tetris.gb".into(), name: "Tetris".into(), system: "gb".into() }];
        let start = (day_of(2026, 9, 20) * ph::DAY + 18 * 3600) as u64;
        let log = build(games, vec![Session { game: 0, start, tz: 0, secs: 1800, ended: true, emulator: String::new(), ..Default::default() }], Vec::new(), Vec::new());
        let mut p = page(&log, Span::Month, today);
        assert_eq!(p.press(Button::Left), Out::Period(Period::of(Span::Month, day_of(2026, 9, 1))));
        p.set(summarise(&log, p.period, today, &Plain));
        assert_eq!(p.press(Button::Left), Out::None, "September is where it began");
        assert!(p.hints().iter().any(|h| h.0 == "< >"), "Right still goes on");
        // Nothing recorded at all: neither way, and the hint says so by not being there.
        let empty = Log::default();
        let mut e = page(&empty, Span::Week, today);
        assert_eq!((e.press(Button::Left), e.press(Button::Right)), (Out::None, Out::None));
        assert!(!e.hints().iter().any(|h| h.0 == "< >" || h.0 == "A"));
    }

    #[test]
    fn missing_data_says_what_it_is() {
        let today = day_of(2026, 10, 23);
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        // An empty log: the first start, or Play history just switched on.
        let empty = summarise(&Log::default(), Period::of(Span::Week, today), today, &Plain);
        assert_eq!(numbers(&empty, today), "Nothing played this week.");
        assert_eq!(empty_chart(&empty), "Games you play show up here, day by day.");
        // A month before the log began (the update with History came in September).
        let games = vec![Game { path: "/storage/roms/gb/Tetris.gb".into(), name: "Tetris".into(), system: "gb".into() }];
        let start = (day_of(2026, 9, 20) * ph::DAY + 18 * 3600) as u64;
        let mut log = build(games, vec![Session { game: 0, start, tz: 0, secs: 1800, ended: true, emulator: String::new(), ..Default::default() }], Vec::new(), Vec::new());
        let before = summarise(&log, Period::of(Span::Month, day_of(2026, 3, 1)), today, &Plain);
        assert_eq!(numbers(&before, today), "Not recorded: History counts from 20 September 2026.");
        assert_eq!(empty_chart(&before), "Play from before then isn't in History.");
        // A quiet week after it began.
        let quiet = summarise(&log, Period::of(Span::Week, today), today, &Plain);
        assert_eq!(numbers(&quiet, today), "Nothing played this week.");
        assert_eq!(empty_chart(&quiet), "No sessions in these days.");
        // A damaged file: said, not hidden.
        log.damaged = 2;
        let month = summarise(&log, Period::of(Span::Month, day_of(2026, 9, 1)), today, &Plain);
        assert!(facts(&month, today, &names).iter().any(|(h, l)| h == "Not counted" && l.contains("could not be read")));
        log.damaged = 0;
        log.set_aside = true;
        let month = summarise(&log, Period::of(Span::Month, day_of(2026, 9, 1)), today, &Plain);
        assert!(facts(&month, today, &names).iter().any(|(h, l)| h == "Counted since" && l == "20 September: an older history file could not be read"));
        // The review says the same.
        let r = review(&log, Period::of(Span::Year, day_of(2025, 6, 1)), today, &Plain);
        let (big, detail) = crate::year_shelf::empty_words(&r, 12);
        assert_eq!((big.as_str(), detail.as_str()), ("Not recorded", "History counts from 20 September 2026."));
        let r = review(&Log::default(), Period::of(Span::Year, today), today, &Plain);
        let (big, detail) = crate::year_shelf::empty_words(&r, 12);
        assert_eq!((big.as_str(), detail.as_str()), ("The shelf is warm and ready", "12 games are waiting for their first turn."));
    }

    #[test]
    fn every_state_paints_something() {
        let today = day_of(2026, 10, 23);
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        let mut text = Text::new();
        let mut buf = vec![0u32; 1240 * 1080];
        let mut c = Canvas::new(&mut buf, 1240, 1080);
        // Before the numbers came: the title and "Counting…", no rows to touch.
        let waiting = HistoryPage::new(Period::of(Span::Week, today), today);
        let hits = paint_history(&mut c, &mut text, &waiting, &names, None);
        assert!(!hits.iter().any(|(_, h)| matches!(h, Hit::Row(_))));
        let review_waiting = ReviewPage::new(Period::of(Span::Year, today), today);
        assert!(paint_review(&mut c, &mut text, &review_waiting, &names, None, &crate::year_shelf::Stage::default(), 9.0).is_empty());
        assert_eq!(review_waiting.hints(), [("B", "Back")]);
        // A game whose name the log lost: its file name.
        let games = vec![Game { path: "/storage/roms/gb/Lost Game (Europe).gb".into(), name: String::new(), system: "gb".into() }];
        let start = (today * ph::DAY + 10 * 3600) as u64;
        let log = build(games, vec![Session { game: 0, start, tz: 0, secs: 1800, ended: true, emulator: String::new(), ..Default::default() }], Vec::new(), Vec::new());
        let p = page(&log, Span::Week, today);
        let hits = paint_history(&mut c, &mut text, &p, &names, Some(&crate::status_corner::Corner::battery_only("50%")));
        assert!(hits.iter().any(|(_, h)| *h == Hit::Row(0)));
    }

    /// A tap on a tab opens that span, also the one two steps away.
    #[test]
    fn a_tap_on_a_tab_opens_that_span() {
        let today = day_of(2026, 10, 23);
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        let mut text = Text::new();
        let mut buf = vec![0u32; 1240 * 1080];
        let mut c = Canvas::new(&mut buf, 1240, 1080);
        let log = demo_log(today);
        for from in Span::ALL {
            let p = page(&log, from, today);
            let mut reached = Vec::new();
            for (_, hit) in paint_history(&mut c, &mut text, &p, &names, None) {
                let (b, n) = match hit {
                    Hit::Presses(b @ (Button::L1 | Button::R1), n) => (b, n),
                    Hit::Button(b @ (Button::L1 | Button::R1)) => (b, 1),
                    _ => continue,
                };
                let mut tapped = p.clone();
                for _ in 0..n {
                    tapped.press(b);
                }
                reached.push(tapped.period.span);
            }
            reached.sort_by_key(|s| s.label());
            let mut others: Vec<Span> = Span::ALL.into_iter().filter(|s| *s != from).collect();
            others.sort_by_key(|s| s.label());
            assert_eq!(reached, others, "from {from:?} each other tab opens its own span");
        }
    }

    #[test]
    fn the_review_goes_card_by_card_and_names_its_games() {
        let today = day_of(2026, 12, 20);
        let log = demo_log(today);
        let mut p = ReviewPage::new(Period::of(Span::Year, today), today);
        assert!(p.set(review(&log, p.period, today, &Plain)));
        let n = p.review.as_ref().unwrap().cards.len();
        assert!(n >= 6, "{n} cards");
        assert_eq!(p.press(CONFIRM), ReviewOut::None, "the overview is about no one game");
        p.press(Button::Right);
        assert!(matches!(p.press(CONFIRM), ReviewOut::Card(g) if !g.path.is_empty()), "the top game opens its card");
        for _ in 0..20 {
            p.press(Button::Right);
        }
        assert_eq!(p.card, n - 1);
        assert_eq!(p.press(Button::R1), ReviewOut::None, "no review of next year yet");
        assert_eq!(p.press(Button::L1), ReviewOut::Period(Period::of(Span::Year, today).prev()));
        assert_eq!(p.press(CONFIRM), ReviewOut::None, "A waits for the year's cards");
        assert!(p.set(review(&log, p.period, today, &Plain)));
        assert_eq!(p.card, 0);
    }

    #[test]
    fn a_streak_reads_as_one_figure_when_it_is_the_one_running() {
        let today = day_of(2026, 10, 23);
        let log = demo_log(today);
        let w = summarise(&log, Period::of(Span::Week, today), today, &Plain);
        assert!(w.current_streak >= 4);
        assert_eq!(streak_line(&w, today), Some(format!("{} days in a row, up to today", w.current_streak)));
        let earlier = summarise(&log, Period::of(Span::Month, today).prev(), today, &Plain);
        assert!(streak_line(&earlier, today).is_some_and(|l| l.starts_with("Longest ") && !l.contains("now")));
    }

    #[test]
    fn a_session_cut_off_reads_as_time_not_recorded() {
        let today = day_of(2026, 10, 23);
        let names = |id: &str| (id.to_uppercase(), id.to_uppercase());
        let games = vec![Game { path: "/storage/roms/gbc/uCity.gbc".into(), name: "uCity".into(), system: "gbc".into() }, Game { path: "/storage/roms/gb/Tetris.gb".into(), name: "Tetris".into(), system: "gb".into() }];
        let cut = Session { game: 0, start: (today * ph::DAY + 10 * 3600) as u64, tz: 0, secs: 0, ended: false, emulator: String::new(), ..Default::default() };
        let log = build(games.clone(), vec![cut.clone()], Vec::new(), Vec::new());
        let p = page(&log, Span::Week, today);
        let s = p.summary.as_ref().unwrap();
        assert_eq!(numbers(s, today), "1 session, time not recorded · 1 of 7 days");
        assert!(facts(s, today, &names).iter().any(|(h, l)| h == "Systems" && l == "GBC time not recorded"));
        let r = review(&log, Period::of(Span::Year, today), today, &Plain);
        let Card::Overview { secs, sessions, untimed, days, games: n, .. } = r.cards[0] else { panic!("{:?}", r.cards[0]) };
        let (big, detail, quiet) = crate::year_shelf::overview_words(secs, sessions, untimed, days, n);
        assert_eq!((big.as_str(), detail.as_str()), ("1 session", "time not recorded · 1 day · 1 game"));
        assert!(quiet.contains("stopped while the game ran"), "{quiet}");
        assert!(!r.cards.iter().any(|c| matches!(c, Card::TopGame { .. } | Card::TopSystem { .. } | Card::Sittings { .. })), "no time to rank by");
        // Mixed with timed play: the known time, and how many have none.
        let timed = Session { game: 1, start: ((today - 1) * ph::DAY + 10 * 3600) as u64, tz: 0, secs: 3900, ended: true, emulator: String::new(), ..Default::default() };
        let log = build(games, vec![timed, cut], Vec::new(), Vec::new());
        let p = page(&log, Span::Week, today);
        let s = p.summary.as_ref().unwrap();
        assert_eq!(numbers(s, today), "1 h 05 min played · 2 sessions, 1 without time · 2 of 7 days");
        let r = review(&log, Period::of(Span::Year, today), today, &Plain);
        let Card::Overview { secs, sessions, untimed, days, games: n, .. } = r.cards[0] else { panic!("{:?}", r.cards[0]) };
        let (big, detail, _) = crate::year_shelf::overview_words(secs, sessions, untimed, days, n);
        assert_eq!((big.as_str(), detail.as_str()), ("1 h 05 min", "2 sessions, 1 without time · 2 days · 2 games"));
        let mut buf = vec![0u32; 1240 * 1080];
        let mut text = Text::new();
        paint_history(&mut Canvas::new(&mut buf, 1240, 1080), &mut text, &p, &names, None);
    }

    #[test]
    fn the_scale_is_round() {
        assert_eq!(scale_top(50 * 60), 3600);
        assert_eq!(scale_top(61 * 60), 7200);
        assert_eq!(scale_top(0), 900);
        assert_eq!(scale_label(7200), "2 h");
        assert_eq!(scale_label(1800), "30 min");
    }
}
