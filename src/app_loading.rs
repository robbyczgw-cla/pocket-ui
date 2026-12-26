//! Loading feedback while pocket-core is still inside a slow game load. No extra work on ordinary starts.
use std::time::{Duration, Instant};
use pocket_ui::gfx::Canvas;
use pocket_ui::text::Face;
use pocket_ui::palette::*;
use super::App;
const SPIN_STEP: Duration = Duration::from_millis(125);
/// The "Loading the game…" gives up after this (a load that never ends is a hang, and pocket-ui's quit is there).
const LOAD_MAX: Duration = Duration::from_secs(600);

/// The slow-load note for the start under way (`loading_wake`).
#[derive(Default)]
pub(crate) struct Loading {
    /// Since when it is shown.
    pub since: Option<Instant>,
    /// Over for this start: loaded, or loaded quickly.
    pub done: bool,
    /// When the file is looked at next.
    pub next: Option<Instant>,
}

impl App {
    /// A game is starting: pocket-core's slow-load mark is looked for again (an old one from a game that crashed goes).
    pub(crate) fn loading_start(&mut self) {
        let _ = std::fs::remove_file(pocket_ui::startup::loading_path());
        self.loading = Loading::default();
    }

    /// While loading: while a pocket-core start is still in its core's load (`startup::loading_path`, written after 3 s), a
    /// spinner and "Loading the game…" over the launch, never a still screen. Looks twice a second for the first seconds of a
    /// start and while it loads, then not again until the next start.
    pub(crate) fn loading_wake(&mut self, now: Instant) -> Option<Instant> {
        let preparing = self.pending_launch.is_some();
        let hosted = preparing || self.running.as_ref().is_some_and(|r| r.hosted());
        let Some(at) = self.launch_at.filter(|_| hosted && !self.loading.done) else {
            self.loading.since = None;
            return None;
        };
        // The worker can start a transfer between two slow-load checks.
        let downloading = preparing && (self.java_fetch.is_some() || self.romm_downloading());
        if let Some(next) = self.loading.next.filter(|n| now < *n && (!downloading || self.loading.since.is_some())) {
            return Some(next);
        }
        let age = now.saturating_duration_since(at);
        let on = downloading || (preparing && age >= Duration::from_secs(3) || pocket_ui::startup::loading_path().exists()) && age < LOAD_MAX;
        match (on, self.loading.since) {
            (true, None) => {
                println!("launch: still loading after {age:?}, saying so");
                self.loading.since = Some(now);
                self.loading.next = None;
            }
            (false, Some(_)) => {
                self.loading = Loading { done: true, ..Loading::default() };
                self.request_redraw();
                return None;
            }
            // Loaded within the core's first seconds: nothing to say for this start.
            (false, None) if age > Duration::from_secs(8) => {
                self.loading.done = true;
                return None;
            }
            _ => {}
        }
        // Request the picture at the due tick, before advancing the deadline. The caller cannot infer
        // a due redraw from the returned *next* tick (125 ms away, always greater than FRAME).
        if self.loading.repaint_due(now) {
            self.request_redraw();
        }
        let next = match self.loading.since {
            Some(since) => since + SPIN_STEP * (now.duration_since(since).as_millis() / SPIN_STEP.as_millis() + 1) as u32,
            None => now + Duration::from_millis(500),
        };
        // The file is looked at twice a second; the spinner steps in between.
        let next = next.min(now + Duration::from_millis(500));
        self.loading.next = Some(next);
        Some(next)
    }

    pub(crate) fn paint_loading(&mut self, c: &mut Canvas) {
        if self.launch_at.is_none() { return; }
        // A phone game from RomM downloads the game before Java. The worker can
        // start either transfer after the last wake but before this frame.
        if let Some(fetch) = self.romm.loaded().and_then(|r| r.fetch.as_ref()).filter(|f| f.started.load(std::sync::atomic::Ordering::Relaxed)) {
            return self.paint_download(c, "Getting the game from RomM, once", &fetch.line(), fetch.progress.fraction());
        }
        if let Some(fetch) = &self.java_fetch {
            return self.paint_download(c, pocket_ui::j2me_java::TITLE, &fetch.line(), fetch.fraction());
        }
        let Some(since) = self.loading.since else { return };
        let turn = if pocket_ui::motion::level() == pocket_ui::motion::Motion::Off { 0 } else { (since.elapsed().as_millis() / SPIN_STEP.as_millis()) as i32 };
        let word = "Loading the game…";
        let w = self.text.width(Face::Body, 28, word);
        // Over the hint bar's top edge (the bar is at the bottom right and as tall on every screen).
        let (x, y) = ((c.w - w + 44) / 2, pocket_ui::kit::hint_bar_top(c.h) - 24);
        // The launch picture can be light or letterboxed, regardless of the menu appearance.
        // Keep the whole note readable over either, without changing the reminder card above it.
        pocket_ui::palette::scoped(0, || {
            let px = pocket_ui::type_scale::px(28) as i32;
            c.round_rect(x - 56, y - px * 4 / 5 - 6, w + 72, px + 12, 10, 0x161616);
            super::app_frozen::spinner(c, x - 28, y - 10, turn);
            self.text.draw(c, Face::Body, 28, x, y, pal().chalk, word);
        });
    }

    pub(crate) fn download_press(&mut self, b: pocket_ui::pad::Button) -> bool {
        if b != super::CANCEL { return false; }
        let message = if self.romm_downloading() {
            pocket_ui::romm::Failure::Stopped.words()
        } else if self.java_fetch.is_some() {
            pocket_ui::j2me_java::Failure::Stopped.message()
        } else {
            return false;
        };
        let Some(pending) = self.pending_launch.as_mut() else { return false };
        pending.cancelled = Some(message);
        // Cancel both stages, even if the worker has just handed off from RomM to Java.
        if let Some(fetch) = self.romm.loaded().and_then(|r| r.fetch.as_ref()) {
            fetch.progress.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(fetch) = &self.java_fetch {
            fetch.stop();
        }
        self.request_redraw();
        true
    }

    /// The launch worker downloads through the same transport as a normal start. The
    /// snapshot keeps the origin, the half-way frame and the view after B.
    pub(crate) fn romm_launch_snapshot(&mut self, page: &str, out: &str) {
        use super::{CONFIRM, CANCEL};
        self.shelf_snapshot("gb:split:games:0");
        let Some((system, name, path)) = self.card_game(self.items[self.sel]) else { return };
        match page {
            "search" => { self.find_snapshot("search:results:racer"); }
            "card" => self.curator_snapshot("card:gb:racer"),
            "series" => self.series_snapshot("split:made-up:card"),
            "switcher" => {
                let entry = self.switcher_entry(&system, &name, &path, String::new());
                self.switcher = Some(pocket_ui::switcher::Switcher::new(vec![entry], false));
            }
            _ => {}
        }
        let (before, w, h) = self.paint_headless(Instant::now());
        super::write_png(&before, w, h, &format!("{out}.before"));
        let origin = self.painted;
        match page {
            "search" => self.search_input(CONFIRM),
            "card" => {
                self.card_input(CONFIRM); // Play & options
                self.card_input(CONFIRM); // Play
            }
            "switcher" => self.switcher_input(CONFIRM),
            // Series normally opens a list first. Exercise a direct start over its panel too.
            _ => self.launch(system, name, path),
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut stopped = false;
        while self.pending_launch.is_some() && Instant::now() < deadline {
            self.loading_wake(Instant::now());
            // Asked before the frame is painted: a download that gets there meanwhile is not in this picture yet.
            let half = self.loading.since.is_some() && self.romm.loaded().and_then(|r| r.fetch.as_ref()).is_some_and(|f| f.progress.fraction() >= 0.5);
            let (frame, w, h) = self.paint_headless(Instant::now());
            self.launch_response_painted();
            if !stopped && half {
                super::write_png(&frame, w, h, out);
                stopped = self.download_press(CANCEL);
            }
            std::thread::sleep(Duration::from_millis(16));
            self.launch_poll();
        }
        self.loading_wake(Instant::now());
        self.paint_headless(Instant::now());
        println!("romm-stop {origin:?} -> {:?} stopped={stopped} pending={} running={} notice={}",
            self.painted, self.pending_launch.is_some(), self.running.is_some(), self.notice.is_some());
    }

    fn paint_download(&mut self, c: &mut Canvas, title: &str, line: &str, fraction: f32) {
        let limit = c.w - 2 * pocket_ui::kit::PAD;
        let (size, title) = self.text.fit_sizes(Face::Body, &[28, 26, 24, 22], title, limit);
        let tw = self.text.width(Face::Body, size, &title);
        let percent = format!("{}%", (fraction * 100.0) as u32);
        let pw = self.text.width(Face::Body, 24, &percent);
        let lw = self.text.width(Face::Body, 24, line);
        let w = tw.max(lw + 24 + pw).max(360).min(limit);
        let (px, small) = (pocket_ui::type_scale::px(size) as i32, pocket_ui::type_scale::px(24) as i32);
        let h = px + 22 + 12 + 20 + small + 20;
        let x = (c.w - w) / 2;
        let y = pocket_ui::kit::hint_bar_top(c.h) - 24 - h;
        pocket_ui::palette::scoped(0, || {
            c.round_rect(x - 24, y, w + 48, h + 16, 12, 0x161616);
            let mut at = y + 12 + px * 4 / 5;
            self.text.draw(c, Face::Body, size, x, at, pal().chalk, &title);
            at += 22;
            c.round_rect(x, at, w, 12, 6, 0x3a3a3a);
            let filled = (w as f32 * fraction) as i32;
            if filled > 0 { c.round_rect(x, at, filled.max(12), 12, 6, pal().chalk); }
            at += 12 + 20 + small * 4 / 5;
            let line = self.text.fit(Face::Body, 24, line, w - pw - 24);
            self.text.draw(c, Face::Body, 24, x, at, pal().dust, &line);
            self.text.draw(c, Face::Body, 24, x + w - pw, at, pal().chalk, &percent);
            // Replace the previous page's entire hint bar, including wider pills.
            let top = pocket_ui::kit::hint_bar_top(c.h);
            c.rect(0, top, c.w, c.h - top, pal().void);
            pocket_ui::kit::page_hints(c, &mut self.text, &[("B", "Stop")]);
        });
    }
}

impl Loading {
    /// A due tick must repaint while loading, even though its next wake is more than one frame away.
    fn repaint_due(&self, now: Instant) -> bool {
        self.since.is_some() && self.next.is_none_or(|next| now >= next)
    }
}

#[cfg(test)]
mod loading_tests {
    use super::*;

    #[test]
    fn a_slow_launch_paints_on_each_due_tick_after_the_launch_fade_has_ended() {
        let now = Instant::now();
        let mut loading = Loading { since: Some(now), ..Default::default() };
        assert!(loading.repaint_due(now), "the first loading message reaches the screen");
        loading.next = Some(now + SPIN_STEP);
        assert!(!loading.repaint_due(now + SPIN_STEP / 2), "no busy redraw loop between ticks");
        assert!(loading.repaint_due(now + SPIN_STEP), "spinner advances on its own after the fade");
        assert!(loading.next.unwrap().saturating_duration_since(now) > super::super::FRAME, "the next deadline cannot be used to decide if this tick needs painting");
    }
}

