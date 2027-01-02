//! Part of the pocket-ui binary: the status corner's App side (`pocket_ui::status_corner` has the logic).
//! - Painting: `paint_top_line` puts a page's place at the left and the corner (time, Wi-Fi while connected,
//!   battery) at the right of the top line, the place cut short before it meets the corner; `status_corner` is the
//!   corner for the pages that paint their own top line (game card, console page, History). Either marks the frame
//!   as one with the corner (`corner_minute`). Settings, its pages and the pause menu's pages show the corner in a
//!   pill (`App::status_pill`), the quick settings in theirs (`quick_paint`); those frames count too.
//! - The minute: a frame with the corner asks for one wake-up just after the next minute begins
//!   (`status_corner_tick` from `about_to_wait`); nothing in between, and none while asleep, in a game or on a page
//!   without the corner.
//! - Wi-Fi and the battery come from the corner's thread (`status_corner::start`), which reads them every 3 s only
//!   while the corner is on screen and wakes the UI (`UserEvent::StatusCorner`) when they change: no file is read
//!   on this thread.
//! - `--snapshot`: `POCKETUI_SNAPSHOT_WIFI=1` paints the corner as if Wi-Fi were connected, `0` as if not;
//!   `POCKETUI_SNAPSHOT_BATTERY=<percent>[c]` with that battery (`c`: charging).

use std::time::Instant;

use pocket_ui::gfx::Canvas;
use pocket_ui::palette::MARGIN;
use pocket_ui::status_corner::{self, Corner};
use pocket_ui::text::Face;

use crate::{App, UserEvent};

/// The top line's baseline on Home and the pages over it, at 960 lines and more.
pub(crate) const TOP_LINE: i32 = 72;

/// The top line's baseline on a screen `h` lines high: `TOP_LINE`, in 960's share of a shorter screen (the Brick's 768,
/// `kit::chrome`).
pub(crate) fn top_line(h: i32) -> i32 {
    pocket_ui::kit::chrome(TOP_LINE, h)
}

/// The lowest pixel the top line's type reaches on a screen `h` lines high: its baseline and the descent of the size it
/// is painted at now (Large, the Brick's floors). What stands under the top line starts below this (`app_big_shelf`'s case).
pub(crate) fn top_line_bottom(h: i32) -> i32 {
    top_line(h) + pocket_ui::type_scale::px(status_corner::PX) as i32 * 3 / 10
}

impl App {
    /// The corner now (no file read: memory and the clock), and this frame counts as one with the corner.
    pub(crate) fn status_corner(&mut self) -> Corner {
        if self.corner_minute.is_none() {
            self.corner_minute = Some(Instant::now() + status_corner::next_minute_in());
        }
        Corner::now()
    }

    /// The top line: `place` at the left (cut short before the corner), the corner at the right in `colour`.
    /// Returns the corner's left edge, for a note to stand left of it.
    pub(crate) fn paint_top_line(&mut self, c: &mut Canvas, place: Option<&str>, colour: u32) -> i32 {
        let corner = self.status_corner();
        let left = corner.paint(c, &mut self.text, c.w - MARGIN, top_line(c.h), colour);
        // For tests/brick_proportions.rs: the top line, from the top edge to its type's lowest pixel.
        pocket_ui::shares::mark("header", 0, 0, c.w, top_line_bottom(c.h));
        if let Some(place) = place {
            let room = status_corner::room_left_of(left, c.w - MARGIN) - MARGIN;
            let place = self.text.fit(Face::Body, status_corner::PX, place, room);
            self.text.draw(c, Face::Body, status_corner::PX, MARGIN, top_line(c.h), colour, &place);
        }
        left
    }

    /// From `about_to_wait`: the wake-up for the next minute while the corner is on screen and the device awake
    /// outside a game; tells the corner's thread whether to read at all.
    pub(crate) fn status_corner_tick(&mut self, now: Instant) -> Option<Instant> {
        let shown = self.status_corner_shown();
        // Linux keeps reading under the Desk charge clock, which paints no corner: it has to see the cable pulled.
        status_corner::set_shown(shown || cfg!(not(target_os = "android")) && self.desk_dock.is_active());
        let at = self.corner_minute.filter(|_| shown)?;
        if now >= at {
            // The frame this asks for paints the new minute and sets the next wake-up (`paint` clears this one).
            self.request_redraw();
            if pocket_ui::palette::era_now() == Some(pocket_ui::era_room::Era::NightExpress)
                && pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::Decorations)
                && self.second_lit_at_rest()
            {
                self.second_redraw();
            }
            return None;
        }
        Some(at)
    }

    /// Whether the corner is on screen: a change its thread read (`UserEvent::StatusCorner`) is worth a frame. In a
    /// game only while the pause menu or the quick settings are up over it (their pill is the corner too).
    pub(crate) fn status_corner_shown(&self) -> bool {
        let over_game = self.menu.is_some() || self.sys.is_open();
        self.corner_minute.is_some() && (self.running.is_none() || over_game) && self.sleep.state() == pocket_ui::sleep::State::Awake
    }

    /// Starts the corner's thread (after `--snapshot` has had its chance: snapshots read once, on this thread).
    pub(crate) fn status_corner_start(&self) {
        let proxy = self.proxy.clone();
        status_corner::start(move || {
            let _ = proxy.send_event(UserEvent::StatusCorner);
        });
    }
}

/// `--snapshot`: POCKETUI_SNAPSHOT_WIFI=1 shows the Wi-Fi symbol, 0 leaves it out, whatever this computer has.
pub(crate) fn snapshot_knobs() {
    // POCKETUI_SNAPSHOT_GAMES_CARD=1: Add games as with a games card in (`games_card`).
    if std::env::var_os("POCKETUI_SNAPSHOT_GAMES_CARD").is_some() {
        pocket_ui::games_card::set_in_use(true);
    }
    // POCKETUI_SNAPSHOT_IMAGE_CARD=1: Add games and Home as with a flashed system image in the second slot.
    if std::env::var_os("POCKETUI_SNAPSHOT_IMAGE_CARD").is_some() {
        pocket_ui::card_health::set_image_card(true);
    }
    // POCKETUI_SNAPSHOT_RESTART=<letter>: a "Last restart" code of that cause from today (`restart_code`), as after a restart.
    if let Some(cause) = std::env::var("POCKETUI_SNAPSHOT_RESTART").ok().and_then(|c| c.chars().next()).and_then(pocket_ui::restart_code::Cause::from_letter) {
        let now = pocket_ui::recents::now_secs();
        pocket_ui::restart_code::set_shown(Some(pocket_ui::restart_code::Restart { at: now, cause, version: pocket_ui::update::app_version().to_string() }));
    }
    match std::env::var("POCKETUI_SNAPSHOT_WIFI").as_deref() {
        Ok("1") => status_corner::force_wifi(true),
        Ok("0") => status_corner::force_wifi(false),
        _ => {}
    }
    // POCKETUI_SNAPSHOT_BATTERY=<percent>[c]: the corner's battery at that level, charging with `c` ("100c" is the widest).
    if let Ok(v) = std::env::var("POCKETUI_SNAPSHOT_BATTERY") {
        let charging = v.ends_with('c');
        if let Ok(percent) = v.trim_end_matches('c').parse::<u8>() {
            status_corner::force_battery(status_corner::Battery { percent: percent.min(100), charging });
        }
    }
}
