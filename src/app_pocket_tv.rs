//! Part of the pocket-ui binary: Pocket TV settings page (`Settings › Look › Cozy extras › Pocket TV`),
//! bounded slideshow artwork bridge, live `pocket-core --showcase` bridge with instant `A` handover,
//! and CRT stage painting (`B-020`).

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::Pic;
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::pocket_tv::{
    self, fallback_anchor, paint_stage, stage_glass_rect, Entry, Place, Playlist, SlideshowLoader,
    SlideshowMedia, SlideshowWant, StageSnapshot, StartBlocked,
};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// One selectable row of Settings › Look › Cozy extras › Pocket TV.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PocketTvRow {
    Mode,
    Delay,
    Pool,
    BatteryLimit,
    LiveDemos,
    StartNow,
}

impl PocketTvRow {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Mode => pocket_tv::TITLE,
            Self::Delay => pocket_tv::ROW_START_AFTER,
            Self::Pool => pocket_tv::ROW_GAME_POOL,
            Self::BatteryLimit => pocket_tv::ROW_BATTERY_LIMIT,
            Self::LiveDemos => pocket_tv::ROW_LIVE_DEMOS,
            Self::StartNow => pocket_tv::ROW_START_NOW,
        }
    }

    pub(crate) const fn is_action(self) -> bool {
        matches!(self, Self::StartNow)
    }
}

/// Visible rows of the Pocket TV settings page on this platform (`Live gameplay demos` is hidden on Android
/// via `device::ANDROID_HIDES` `"pocket_tv_live"` so Android never shows a dead switch).
pub(crate) fn pocket_tv_rows(android: bool) -> Vec<PocketTvRow> {
    let mut rows = vec![
        PocketTvRow::Mode,
        PocketTvRow::Delay,
        PocketTvRow::Pool,
        PocketTvRow::BatteryLimit,
    ];
    if !pocket_ui::device::hides_in("pocket_tv_live", true, false, android) {
        rows.push(PocketTvRow::LiveDemos);
    }
    rows.push(PocketTvRow::StartNow);
    rows
}

/// Every Android-visible line of the Pocket TV settings page and CRT overlay (checked by
/// `app_settings_groups::tests::android_pages_name_nothing_only_linux_has`).
#[cfg(test)]
pub(crate) fn android_lines() -> Vec<String> {
    [
        pocket_tv::TITLE,
        pocket_tv::BLURB,
        pocket_tv::ROW_START_AFTER,
        pocket_tv::ROW_GAME_POOL,
        pocket_tv::ROW_BATTERY_LIMIT,
        pocket_tv::ROW_START_NOW,
        pocket_tv::HELP_DELAY,
        pocket_tv::HELP_POOL,
        pocket_tv::HELP_BATTERY_LIMIT,
        pocket_tv::HELP_START_NOW,
        pocket_tv::BLOCKED_NO_GAMES,
        pocket_tv::BLOCKED_LOW_BATTERY,
        pocket_tv::OSD_FAV_ADDED,
        pocket_tv::OSD_FAV_REMOVED,
        pocket_tv::OSD_UNPLAYED_FALLBACK,
        pocket_tv::HINT_PLAY,
        pocket_tv::HINT_FAV,
        pocket_tv::HINT_FAVOURITE,
        pocket_tv::HINT_NEXT,
        pocket_tv::HINT_CHANNEL,
        pocket_tv::HINT_BACK,
        pocket_tv::HINT_START,
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

type StartedDemo = super::app_cabinet_tv::Started;

/// Running `pocket-core --showcase` child owned exclusively by Pocket TV (at most 1 at any time).
struct LiveDemo {
    system: String,
    rom: PathBuf,
    child: std::process::Child,
    core: PathBuf,
    /// What it plays, fixed before it started; None: a game that A starts the usual way.
    origin: Option<pocket_ui::showcase::Origin>,
    reader: pocket_ui::showcase::Reader,
    file: PathBuf,
    pic: Option<Rc<Pic>>,
}

/// Runtime UI & media state for Pocket TV (slideshow loader + max-1 live showcase child + zoom anchor).
#[derive(Default)]
pub(crate) struct PocketTvUi {
    loader: Option<SlideshowLoader>,
    live: Option<LiveDemo>,
    starting: Option<(String, PathBuf, PathBuf, Receiver<StartedDemo>)>,
    orphans: Vec<(PathBuf, Receiver<StartedDemo>)>,
    reap: Vec<(std::process::Child, PathBuf, Instant)>,
    pub(crate) failed_rom: Option<PathBuf>,
    pub(crate) last_anchor: Option<(i32, i32, i32, i32)>,
    last_glass: Option<(i32, i32, i32, i32)>,
    /// Synthetic demo override used only by `--snapshot pocket-tv...` visual QA renders.
    snapshot_override: Option<SnapshotOverride>,
}

struct SnapshotOverride {
    system: String,
    system_label: String,
    game_title: String,
    is_favourite: bool,
    is_live: bool,
    channel_number: u64,
    zoom: f32,
    osd_alpha: u32,
    static_alpha: Option<f32>,
    fav_osd: Option<pocket_tv::FavOsd>,
    unplayed_fallback: bool,
    primary: Option<pocket_ui::image::Image>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LiveTick {
    None,
    Redraw,
    Continue,
    ExitedFallback,
}

fn clear_run_files(file: &Path) {
    pocket_ui::showcase::clear(&[
        file,
        &pocket_ui::showcase::hand_state(file),
        &pocket_ui::showcase::hand_frame(file),
    ]);
}

impl PocketTvUi {
    /// Number of currently running or in-flight `pocket-showcase` children owned by Pocket TV (always 0 or 1).
    #[cfg(test)]
    pub(crate) fn active_child_count(&self) -> usize {
        usize::from(self.live.is_some()) + usize::from(self.starting.is_some())
    }

    /// True while a stopped or orphaned predecessor showcase process has not exited yet.
    /// Callers must wait for this to clear before spawning the next channel's demo.
    pub(crate) fn has_pending_cleanup(&self) -> bool {
        !self.orphans.is_empty() || !self.reap.is_empty()
    }

    /// True while Pocket TV owns any live, starting, orphaned, or unreaped showcase child.
    pub(crate) fn has_active_or_pending_showcase(&self) -> bool {
        self.starting.is_some() || self.live.is_some() || self.has_pending_cleanup()
    }

    /// Terminates any running or in-flight Pocket TV showcase child and cleans its unique run files.
    pub(crate) fn showcase_stop(&mut self) {
        if let Some((_, _, file, rx)) = self.starting.take() {
            clear_run_files(&file);
            self.orphans.push((file, rx));
        }
        let Some(live) = self.live.take() else { return };
        unsafe { libc::kill(live.child.id() as libc::pid_t, libc::SIGTERM) };
        clear_run_files(&live.file);
        self.reap.push((live.child, live.file, Instant::now()));
    }

    /// Polls the active showcase child: detects early process exit via `try_wait()` (reaping it,
    /// cleaning its files, and marking the ROM failed so Pocket TV falls back to slideshow) and
    /// otherwise reads new live frames.
    pub(crate) fn poll_live(&mut self) -> LiveTick {
        let Some(live) = self.live.as_mut() else {
            return LiveTick::None;
        };
        if matches!(live.child.try_wait(), Ok(Some(_)) | Err(_)) {
            let dead = self.live.take().unwrap();
            clear_run_files(&dead.file);
            self.failed_rom = Some(dead.rom);
            return LiveTick::ExitedFallback;
        }
        if let Some(pic) = live.reader.take() {
            live.pic = Some(Rc::new(pic));
            LiveTick::Redraw
        } else if live.reader.fresh() {
            LiveTick::Redraw
        } else {
            LiveTick::Continue
        }
    }

    fn poll_starting(&mut self) -> bool {
        let Some((_, _, _, rx)) = &self.starting else { return false };
        match rx.try_recv() {
            Ok(Some((child, core, origin))) => {
                let (system, rom, file, _) = self.starting.take().unwrap();
                self.live = Some(LiveDemo {
                    system,
                    rom,
                    child,
                    core,
                    origin,
                    reader: pocket_ui::showcase::Reader::new(&file),
                    file,
                    pic: None,
                });
                true
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let (_, rom, file, _) = self.starting.take().unwrap();
                clear_run_files(&file);
                self.failed_rom = Some(rom);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
        }
    }

    /// Non-blocking child reaper; kills stuck showcase children after 2 s and stops any late orphan spawns.
    pub(crate) fn reap_children(&mut self, now: Instant) {
        let mut late = Vec::new();
        self.orphans.retain(|(file, rx)| match rx.try_recv() {
            Ok(Some((child, ..))) => {
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                clear_run_files(file);
                late.push((child, file.clone(), now));
                false
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                clear_run_files(file);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
        });
        self.reap.extend(late);
        self.reap.retain_mut(|(child, file, since)| {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                clear_run_files(file);
                return false;
            }
            if now.duration_since(*since) > Duration::from_secs(2) {
                let _ = child.kill();
                let _ = child.wait();
                clear_run_files(file);
                return false;
            }
            true
        });
    }
}

impl Drop for PocketTvUi {
    fn drop(&mut self) {
        self.showcase_stop();
    }
}

impl App {
    pub(crate) fn open_pocket_tv_settings(&mut self) -> Option<SettingsPage> {
        Some(SettingsPage::PocketTv(0))
    }

    pub(crate) fn pocket_tv_settings_mark(&self) -> pocket_tv::PocketTvConfig {
        self.pocket_tv.config()
    }

    fn pocket_tv_row_desc(&self, row: PocketTvRow, android: bool) -> String {
        let cfg = self.pocket_tv.config();
        let warn = !android && cfg.screen_off_wins(self.sleep.config.screen_off);
        match row {
            PocketTvRow::Mode => {
                if warn {
                    format!("{}\n{}", pocket_tv::BLURB, pocket_tv::SCREEN_OFF_SHORTER_NOTE)
                } else {
                    pocket_tv::BLURB.to_string()
                }
            }
            PocketTvRow::Delay => {
                if warn {
                    format!("{}\n{}", pocket_tv::HELP_DELAY, pocket_tv::SCREEN_OFF_SHORTER_NOTE)
                } else {
                    pocket_tv::HELP_DELAY.to_string()
                }
            }
            PocketTvRow::Pool => pocket_tv::HELP_POOL.to_string(),
            PocketTvRow::BatteryLimit => pocket_tv::HELP_BATTERY_LIMIT.to_string(),
            PocketTvRow::LiveDemos => pocket_tv::HELP_LIVE_DEMOS.to_string(),
            PocketTvRow::StartNow => pocket_tv::HELP_START_NOW.to_string(),
        }
    }

    pub(crate) fn pocket_tv_settings_input(&mut self, sel: usize, b: Button) -> Option<SettingsPage> {
        let android = pocket_ui::device::android_profile();
        let rows = pocket_tv_rows(android);
        let len = rows.len();
        let sel = sel.min(len.saturating_sub(1));
        match b {
            Button::Up => return Some(SettingsPage::PocketTv((sel + len - 1) % len)),
            Button::Down => return Some(SettingsPage::PocketTv((sel + 1) % len)),
            b if b == CANCEL => {
                return Some(SettingsPage::CozyExtras(super::app_cozy_extras::pocket_tv_row_index()));
            }
            _ => {}
        }
        let row = rows[sel];
        if row == PocketTvRow::StartNow {
            if b == CONFIRM {
                let now = Instant::now();
                match self.start_pocket_tv_now(now) {
                    Ok(()) => return None,
                    Err(StartBlocked::LowBattery) => {
                        self.toast = Some((pocket_ui::i18n::tr(pocket_tv::BLOCKED_LOW_BATTERY), now));
                        self.toast_over_page = true;
                    }
                    Err(StartBlocked::NoGames) => {
                        self.toast = Some((pocket_ui::i18n::tr(pocket_tv::BLOCKED_NO_GAMES), now));
                        self.toast_over_page = true;
                    }
                }
            }
            return Some(SettingsPage::PocketTv(sel));
        }
        if b == CONFIRM || matches!(b, Button::Left | Button::Right) {
            let delta = if b == Button::Left { -1 } else { 1 };
            let round = b == CONFIRM;
            let mut cfg = self.pocket_tv.config();
            match row {
                PocketTvRow::Mode => {
                    cfg.mode = if b == Button::Left { cfg.mode.prev() } else { cfg.mode.next() };
                }
                PocketTvRow::Delay => cfg.step_delay(delta, round),
                PocketTvRow::Pool => cfg.pool = cfg.pool.toggled(),
                PocketTvRow::BatteryLimit => cfg.step_battery_cap(delta, round),
                PocketTvRow::LiveDemos => cfg.live_demos = !cfg.live_demos,
                PocketTvRow::StartNow => {}
            }
            self.pocket_tv.set_config(cfg, Instant::now());
            self.save_settings();
        }
        Some(SettingsPage::PocketTv(sel))
    }

    /// Launches Pocket TV immediately as a quick preview (from Settings › Look › Cozy extras › Pocket TV).
    /// Closes Settings on success and honours battery >= 20 %, Kids Mode filtering, and capped wake budget.
    pub(crate) fn start_pocket_tv_now(&mut self, now: Instant) -> Result<(), StartBlocked> {
        let kids = self.kids_live();
        let pool = self.pocket_tv.config().pool;
        let seed = pocket_ui::play_time::now_secs();
        let cands = self.pocket_tv_candidates();
        let battery = pocket_ui::status_corner::status().battery;
        let place = Place {
            charging: battery.is_some_and(|b| b.charging),
            battery_percent: battery.map(|b| b.percent),
            free_shelf: true,
            has_games: !cands.is_empty(),
            reduced_motion: pocket_ui::motion::level() != pocket_ui::motion::Motion::Full,
        };
        let _next = self.pocket_tv.start_now(now, place, || Playlist::build(&cands, kids, pool, seed))?;
        self.pocket_tv_ui.last_anchor = self.cabinet.tv.glass_rect();
        self.pocket_tv_ui.failed_rom = None;
        self.cabinet.tv.showcase_stop();
        self.desk_dock.exit(now);
        self.pocket_tv_awake.sync_platform(self.pocket_tv_holds_awake(now));
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn paint_pocket_tv_settings(&mut self, c: &mut Canvas, sel: usize) {
        c.clear(pal().void);
        let android = pocket_ui::device::android_profile();
        let rows = pocket_tv_rows(android);
        let len = rows.len();
        let sel = sel.min(len.saturating_sub(1));
        let (pad, row_h, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, pocket_tv::TITLE);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);

        let selected_row = rows[sel];
        let hints: &[(&str, &str)] = if selected_row.is_action() {
            &[("B", "Back"), ("A", pocket_tv::HINT_START)]
        } else {
            &[("B", "Back"), ("A", "Next"), ("< >", "Change")]
        };
        let desc = self.pocket_tv_row_desc(selected_row, android);
        let lines = 4usize;
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, &desc, lines, pal().text);

        let widest_hints: &[(&str, &str)] = &[("B", "Back"), ("A", "Next"), ("< >", "Change")];
        let pill_x = c.w - NU_PAD - pocket_ui::kit::pill_width(&mut self.text, (c.w, c.h), widest_hints);
        let all_descs: Vec<String> = rows.iter().map(|&r| self.pocket_tv_row_desc(r, android)).collect();
        let foot = pocket_ui::kit::footer_stable_top(
            &mut self.text,
            c.w,
            c.h,
            pill_x,
            lines,
            all_descs.iter().map(String::as_str),
        );
        let visible = (((foot - 12 - top) / row_h).max(1) as usize).min(len);
        let first = super::window_start(sel, visible, len);
        let cfg = self.pocket_tv.config();

        for i in first..(first + visible).min(len) {
            let y = top + (i - first) as i32 * row_h;
            self.hits.row(Area::new(pad, y, right - pad, row_h), i);
            let r = rows[i];
            let selected = i == sel;
            let value = match r {
                PocketTvRow::Mode => cfg.mode.label().to_string(),
                PocketTvRow::Delay => pocket_tv::delay_label(cfg.delay_secs),
                PocketTvRow::Pool => cfg.pool.label().to_string(),
                PocketTvRow::BatteryLimit => pocket_tv::battery_cap_label(cfg.battery_cap_mins),
                PocketTvRow::LiveDemos => pocket_ui::settings_values::on_off(cfg.live_demos).to_string(),
                PocketTvRow::StartNow => String::new(),
            };
            let shown = if r.is_action() {
                pocket_ui::settings_values::page("")
            } else if selected {
                format!("‹ {value} ›")
            } else {
                value
            };
            let vx = right - NU_BTN_PAD;
            let room = vx - self.text.width(Face::Body, font, &shown) - 16 - (pad + NU_BTN_PAD);
            let (name_px, name) = self.text.fit_sizes(Face::Body, &[font, 30], r.label(), room.max(40));
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row_h), name_px, &name, selected);
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &shown, selected);
            if selected && !r.is_action() {
                let vw = self.text.width(Face::Body, font, &shown);
                let aw = self.text.width(Face::Body, font, "‹ ") + 24;
                self.hits.button(Area::new(vx - vw - 24, y, aw, row_h), Button::Left);
                self.hits.button(Area::new(vx - aw + 24, y, aw, row_h), Button::Right);
            }
        }
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row_h, first, visible, len);
        self.hits.list(sel, len, 0.0, row_h as f32);
    }

    fn cover_for_entry(&self, entry: &Entry) -> Option<PathBuf> {
        let p = pocket_ui::covers::active_cover_path(&self.data_dir, &entry.system, &entry.path);
        p.is_file().then_some(p)
    }

    fn system_label_for(&self, system: &str) -> String {
        self.systems
            .iter()
            .find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system))
            .map(|s| s.fullname.clone())
            .unwrap_or_else(|| system.to_uppercase())
    }

    fn ensure_slideshow_loader(&mut self) -> &mut SlideshowLoader {
        let data_dir = self.data_dir.clone();
        let proxy = self.proxy.clone();
        self.pocket_tv_ui.loader.get_or_insert_with(|| {
            let wake = std::sync::Arc::new(move || {
                let _ = proxy.send_event(UserEvent::PocketTvArt);
            });
            SlideshowLoader::with_wake(&data_dir, wake)
        })
    }

    fn slideshow_media_for(&mut self, entry: &Entry, inline: bool) -> Option<SlideshowMedia> {
        let want = SlideshowWant {
            system: entry.system.clone(),
            rom: entry.path.clone(),
            cover: self.cover_for_entry(entry),
        };
        let loader = self.ensure_slideshow_loader();
        loader.poll();
        if inline {
            return loader.settle(&want);
        }
        loader.get(&want).flatten()
    }

    /// Drives the bounded slideshow loader and optional live `pocket-core --showcase` child while Pocket TV runs.
    /// Guarantees strictly at most 1 live `pocket-showcase` child at any moment and reaps immediately on channel change/stop.
    pub(crate) fn pocket_tv_media_tick(&mut self, now: Instant) -> Option<Instant> {
        self.pocket_tv_ui.reap_children(now);
        self.cabinet.tv.reap_children(now);
        if let Some(loader) = &mut self.pocket_tv_ui.loader {
            if loader.poll() && self.pocket_tv.is_visible() {
                self.request_redraw();
            }
        }
        if !self.pocket_tv.is_active() {
            self.pocket_tv_ui.showcase_stop();
            let reaping = self.pocket_tv_ui.has_pending_cleanup();
            return reaping.then(|| now + Duration::from_millis(100));
        }

        // Never run a Cabinet TV showcase beside Pocket TV: strictly max 1 `pocket-showcase` process.
        self.cabinet.tv.showcase_stop();
        self.cabinet.tv.reap_children(now);

        let Some(entry) = self.pocket_tv.current_game().cloned() else {
            self.pocket_tv_ui.showcase_stop();
            return None;
        };

        // Ensure slideshow fallback artwork is queued immediately so there is zero black flash while showcase boots.
        let _ = self.slideshow_media_for(&entry, false);

        let battery = pocket_ui::status_corner::status().battery;
        let android = pocket_ui::device::android_profile();
        let allow_live = self.pocket_tv.config().allows_live_demo(
            android,
            battery.is_some_and(|b| b.charging),
            battery.map(|b| b.percent),
        ) && pocket_ui::showcase::system_plays(&entry.system)
            && Path::new(super::host_bin()).is_file()
            && pocket_ui::showcase::core_for(&entry.system, &entry.path).is_some();

        if !allow_live {
            self.pocket_tv_ui.showcase_stop();
            return None;
        }

        // Stop stale child if the channel moved to another game.
        if self.pocket_tv_ui.live.as_ref().is_some_and(|l| l.rom != entry.path)
            || self.pocket_tv_ui.starting.as_ref().is_some_and(|(_, r, _, _)| *r != entry.path)
        {
            self.pocket_tv_ui.showcase_stop();
            self.pocket_tv_ui.failed_rom = None;
        }

        if self.pocket_tv_ui.starting.is_some() {
            if self.pocket_tv_ui.poll_starting() {
                self.request_redraw();
            }
            return Some(now + Duration::from_millis(16));
        }

        match self.pocket_tv_ui.poll_live() {
            LiveTick::Redraw => {
                self.request_redraw();
                return Some(now + Duration::from_millis(16));
            }
            LiveTick::Continue => {
                return Some(now + Duration::from_millis(16));
            }
            LiveTick::ExitedFallback => {
                self.request_redraw();
                return None;
            }
            LiveTick::None => {}
        }

        // Wait until any stopped/orphaned predecessor demo across BOTH Pocket TV and Cabinet TV
        // exits cleanly before starting the next one.
        if showcase_cleanup_pending(&self.pocket_tv_ui, &self.cabinet.tv) {
            return Some(now + Duration::from_millis(16));
        }

        if self.pocket_tv_ui.failed_rom.as_deref() == Some(entry.path.as_path()) {
            return None;
        }

        // Spawn one muted `pocket-core --showcase` child off the UI thread (isolated /tmp saves, nice 10).
        let Some(core) = pocket_ui::showcase::core_for(&entry.system, &entry.path) else {
            self.pocket_tv_ui.failed_rom = Some(entry.path);
            return None;
        };
        let file = pocket_ui::showcase::next_frame_file(std::process::id());
        clear_run_files(&file);
        let (tx, rx) = std::sync::mpsc::channel();
        let (data, bin, out, sys, rom) = (
            self.data_dir.clone(),
            PathBuf::from(super::host_bin()),
            file.clone(),
            entry.system.clone(),
            entry.path.clone(),
        );
        let (sw, sh) = if pocket_ui::device::small_memory() { (320, 240) } else { (384, 288) };
        let secs = u64::from(self.pocket_tv.config().interval_secs).clamp(10, 120) + 4;
        std::thread::spawn(move || {
            let origin = pocket_ui::showcase::Origin::of(&data, &out, &sys, &rom, &core).ok();
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(std::env::temp_dir().join("pocket-showcase.log"));
            let mut spawn = pocket_ui::showcase::command(&bin);
            let cmd = &mut spawn.cmd;
            cmd.arg("--showcase")
                .arg(&core)
                .arg(&rom)
                .arg("--system")
                .arg(&sys)
                .arg("--out")
                .arg(&out)
                .arg("--size")
                .arg(format!("{sw}x{sh}"))
                .arg("--seconds")
                .arg(format!("{secs}"));
            cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            cmd.stdout(log.map_or_else(|_| std::process::Stdio::null(), std::process::Stdio::from));
            cmd.env_remove("POCKETUI_TRACE").env_remove("POCKETUI_FRAME_DUMP");
            let child = cmd.spawn().map_err(|e| eprintln!("pocket-tv showcase: {e}")).ok();
            drop(spawn);
            let _ = tx.send(child.map(|c| (c, core, origin)));
        });
        self.pocket_tv_ui.starting = Some((entry.system, entry.path, file, rx));
        Some(now + Duration::from_millis(16))
    }

    /// Seamless `A` handover from a live Pocket TV `pocket-core --showcase` child:
    /// sends `SIGUSR1`, transfers state via `POCKET_CORE_SHOWCASE_STATE`, and fades audio in over 500 ms.
    /// Returns `false` (and cleanly stops any showcase child) when handover is not eligible.
    pub(crate) fn pocket_tv_hand_over(&mut self, path: &Path, core: &str) -> bool {
        let sealed = self.sealed(path);
        let can = self.pocket_tv_ui.live.as_ref().is_some_and(|live| {
            live.rom == path
                && live.pic.is_some()
                && {
                    let now = pocket_ui::showcase::Origin::of(&self.data_dir, &live.file, &live.system, path, &pocket_ui::store::core_path(core));
                    let why = pocket_ui::showcase::usual_way(live.origin.as_ref(), &now, sealed);
                    if let Some(why) = why {
                        println!("pocket-tv: A starts {} the usual way ({why})", path.display());
                    }
                    why.is_none()
                }
        });
        if !can {
            self.pocket_tv_ui.showcase_stop();
            return false;
        }
        let Some(LiveDemo { system, child, file, origin: Some(origin), pic: Some(pic), .. }) = self.pocket_tv_ui.live.take() else {
            return false;
        };
        let view = self.screen_size();
        let from = self
            .pocket_tv_ui
            .last_glass
            .unwrap_or_else(|| stage_glass_rect((0, 0, view.0 as i32, view.1 as i32)));
        // Already full screen inside the TV glass, so hand straight into the live game with 500 ms audio FadeIn.
        if !self.install_showcase_handover(system, path, child, file, origin, from, pic, Duration::ZERO) {
            self.pocket_tv_ui.failed_rom = Some(path.to_path_buf());
            return false;
        }
        println!("pocket-tv: A hands over {} directly from live demo", path.display());
        true
    }

    /// Paints the Pocket TV CRT overlay (full screen at rest, or smoothly zoomed from the Cabinet TV glass).
    pub(crate) fn paint_pocket_tv(&mut self, c: &mut Canvas) {
        let now = pocket_ui::frame_clock::now();
        let (confirm_key, cancel_key) = (
            pocket_ui::button_prompts::shown("A"),
            pocket_ui::button_prompts::shown("B"),
        );
        self.pocket_tv_ui.last_glass = Some(stage_glass_rect((0, 0, c.w, c.h)));

        if let Some(ov) = self.pocket_tv_ui.snapshot_override.as_ref() {
            let anchor = fallback_anchor(c.w, c.h);
            let snap = StageSnapshot {
                system: &ov.system,
                system_label: &ov.system_label,
                game_title: &ov.game_title,
                is_favourite: ov.is_favourite,
                is_live: ov.is_live,
                channel_number: ov.channel_number,
                anchor,
                zoom: ov.zoom,
                osd_alpha: ov.osd_alpha,
                osd_drift: (0, 0),
                static_alpha: ov.static_alpha,
                static_seed: 42,
                swap_alpha: 0.0,
                fav_osd: ov.fav_osd,
                unplayed_fallback: ov.unplayed_fallback,
                live_pic: None,
                primary_img: ov.primary.as_ref(),
                secondary_img: None,
                confirm_key,
                cancel_key,
            };
            paint_stage(c, &mut self.text, &snap);
            return;
        }

        let Some(entry) = self.pocket_tv.current_game().cloned() else {
            return;
        };
        let zoom = self.pocket_tv.zoom_progress(now);
        let anchor = self
            .pocket_tv_ui
            .last_anchor
            .or_else(|| self.cabinet.tv.glass_rect())
            .unwrap_or_else(|| fallback_anchor(c.w, c.h));
        let sys_label = self.system_label_for(&entry.system);
        let is_fav = self.favorites.contains(&entry.path);
        let media = self.slideshow_media_for(&entry, false);
        let live_pic = self
            .pocket_tv_ui
            .live
            .as_ref()
            .filter(|l| l.rom == entry.path)
            .and_then(|l| l.pic.clone());
        let snap = StageSnapshot {
            system: &entry.system,
            system_label: &sys_label,
            game_title: &entry.name,
            is_favourite: is_fav,
            is_live: live_pic.is_some(),
            channel_number: self.pocket_tv.channel_number(),
            anchor,
            zoom,
            osd_alpha: self.pocket_tv.osd_alpha(now),
            osd_drift: self.pocket_tv.osd_drift(),
            static_alpha: self.pocket_tv.static_crossfade(now),
            static_seed: self.pocket_tv.channel_number().wrapping_mul(97) ^ (now.elapsed().as_millis() as u64),
            swap_alpha: self.pocket_tv.slideshow_swap_alpha(now),
            fav_osd: self.pocket_tv.fav_osd(now),
            unplayed_fallback: self.pocket_tv.used_unplayed_fallback() && self.pocket_tv.channel_number() <= 1,
            live_pic: live_pic.as_deref(),
            primary_img: media.as_ref().map(|m| m.primary.as_ref()),
            secondary_img: media.as_ref().and_then(|m| m.secondary.as_deref()),
            confirm_key,
            cancel_key,
        };
        paint_stage(c, &mut self.text, &snap);
    }

    /// `--snapshot pocket-tv-settings[:<row>][:warn]` or `--snapshot pocket-tv[:live|:standby|:fav|:static|:faded|:zoom]`
    /// for deterministic visual QA across resolutions, text sizes, and Retro/Barlow styles.
    pub(crate) fn pocket_tv_snapshot(&mut self, state: &str) -> bool {
        if let Some(rest) = state.strip_prefix("pocket-tv-settings") {
            if !rest.is_empty() && !rest.starts_with(':') {
                return false;
            }
            let parts: Vec<&str> = rest.split(':').filter(|p| !p.is_empty()).collect();
            let row: usize = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut cfg = pocket_tv::PocketTvConfig {
                mode: pocket_tv::Mode::Always,
                delay_secs: 120,
                pool: pocket_tv::Pool::All,
                interval_secs: 20,
                battery_cap_mins: 10,
                live_demos: true,
            };
            if parts.contains(&"unplayed") {
                cfg.pool = pocket_tv::Pool::Unplayed;
            }
            if parts.contains(&"warn") {
                self.sleep.config.screen_off = Some(60);
            }
            self.pocket_tv.set_config(cfg, Instant::now());
            self.settings_page = Some(SettingsPage::PocketTv(row));
            return true;
        }
        let Some(rest) = state.strip_prefix("pocket-tv") else {
            return false;
        };
        if !rest.is_empty() && !rest.starts_with(':') {
            return false;
        }
        let parts: Vec<&str> = rest.split(':').filter(|p| !p.is_empty()).collect();
        let standby = parts.contains(&"standby");
        let is_live = parts.contains(&"live");
        let show_fav = parts.contains(&"fav");
        let show_static = parts.contains(&"static");
        let faded = parts.contains(&"faded");
        let zoom_mid = parts.contains(&"zoom");
        let fallback_note = parts.contains(&"fallback");
        let now = Instant::now();
        let primary = if standby {
            None
        } else {
            Some(synthetic_retro_scene(320, 240))
        };
        self.pocket_tv_ui.snapshot_override = Some(SnapshotOverride {
            system: if standby { "gba".into() } else { "snes".into() },
            system_label: if standby { "Game Boy Advance".into() } else { "Super Nintendo".into() },
            game_title: if standby {
                "Advance Wars 2: Black Hole Rising".into()
            } else {
                "Chrono Trigger".into()
            },
            is_favourite: show_fav || !standby,
            is_live,
            channel_number: if is_live { 4 } else { 2 },
            zoom: if zoom_mid { 0.62 } else { 1.0 },
            osd_alpha: if faded { 0 } else { 255 },
            static_alpha: show_static.then_some(0.65),
            fav_osd: show_fav.then_some(pocket_tv::FavOsd {
                starred: true,
                refused: false,
                until: now + Duration::from_secs(10),
            }),
            unplayed_fallback: fallback_note,
            primary,
        });
        // Put the state machine into Playing so `App::paint` enters `paint_pocket_tv`.
        let cands = vec![pocket_tv::Candidate {
            system: "snes".into(),
            name: "Chrono Trigger".into(),
            path: PathBuf::from("/roms/snes/Chrono Trigger.sfc"),
            played: false,
            kid_allowed: true,
            hidden: false,
        }];
        let place = Place {
            charging: true,
            battery_percent: Some(85),
            free_shelf: true,
            has_games: true,
            reduced_motion: true,
        };
        let _ = self.pocket_tv.start_now(now, place, || {
            Playlist::build(&cands, false, pocket_tv::Pool::All, 7)
        });
        self.settings_page = None;
        true
    }
}

/// True while ANY showcase child across either Pocket TV or Cabinet TV is still running, starting,
/// orphaned, or waiting to be reaped. Pocket TV must wait until both cleanup queues are empty before
/// spawning a new demo so two showcase processes never run at the same time.
pub(crate) fn showcase_cleanup_pending(
    pocket_tv: &PocketTvUi,
    cabinet_tv: &super::app_cabinet_tv::TvState,
) -> bool {
    pocket_tv.has_pending_cleanup() || cabinet_tv.has_pending_cleanup()
}

/// Crisp synthetic pixel-art RPG landscape used for deterministic visual QA snapshots when no ROM snaps exist.
pub(crate) fn synthetic_retro_scene(w: u32, h: u32) -> pocket_ui::image::Image {
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        let fy = y as f32 / h as f32;
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let col = if fy < 0.56 {
                // Warm twilight sky with distant pixel clouds and glowing moon.
                let t = (fy / 0.56 * 255.0) as u32;
                let sky = pocket_ui::gfx::mix(0x1b2448, 0x7b4e6e, t);
                let mx = (x as i32) - (w as i32 * 76 / 100);
                let my = (y as i32) - (h as i32 * 22 / 100);
                let sx = x / 4;
                let sy = y / 4;
                let star_hash = sx.wrapping_mul(374_761_393) ^ sy.wrapping_mul(668_265_263);
                if mx * mx + my * my <= ((h as i32 / 11) * (h as i32 / 11)) {
                    0xf7e4a4
                } else if (star_hash % 67) == 0 && (x % 4 < 2) && (y % 4 < 2) && fy < 0.42 {
                    0xe9e4cf
                } else {
                    sky
                }
            } else if fy < 0.72 {
                // Layered pixel mountains and pine silhouettes.
                let ridge = 0.56 + 0.08 * ((fx * 9.0).sin().abs()) + 0.03 * ((fx * 23.0).cos());
                if fy < ridge {
                    0x3a3254
                } else {
                    0x263840
                }
            } else {
                // Warm meadow & cobblestone path with glowing campfire glow in center.
                let dx = fx - 0.50;
                let dy = fy - 0.84;
                let d2 = dx * dx + dy * dy;
                if d2 < 0.0045 {
                    0xffc84a
                } else if d2 < 0.015 {
                    pocket_ui::gfx::mix(0xd86b28, 0x3b4d2b, ((d2 / 0.015) * 255.0) as u32)
                } else if (x / 8 + y / 6) % 2 == 0 {
                    0x36522e
                } else {
                    0x2d4627
                }
            };
            px[(y * w + x) as usize] = col;
        }
    }
    pocket_ui::image::Image { w, h, px }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_rows_enforce_linux_brick_and_android_parity() {
        let linux = pocket_tv_rows(false);
        assert_eq!(
            linux,
            vec![
                PocketTvRow::Mode,
                PocketTvRow::Delay,
                PocketTvRow::Pool,
                PocketTvRow::BatteryLimit,
                PocketTvRow::LiveDemos,
                PocketTvRow::StartNow,
            ]
        );
        let android = pocket_tv_rows(true);
        assert_eq!(
            android,
            vec![
                PocketTvRow::Mode,
                PocketTvRow::Delay,
                PocketTvRow::Pool,
                PocketTvRow::BatteryLimit,
                PocketTvRow::StartNow,
            ]
        );
        assert!(
            pocket_ui::device::ANDROID_HIDES.contains(&"pocket_tv_live"),
            "Android parity ledger must explicitly track pocket_tv_live"
        );
    }

    #[test]
    fn showcase_child_stops_and_reaps_cleanly_with_at_most_one_active() {
        let mut ui = PocketTvUi::default();
        assert_eq!(ui.active_child_count(), 0);
        let dir = tempfile::Builder::new()
            .prefix("pocket-tv-reap-test-")
            .tempdir()
            .expect("create temp dir");
        let frame = dir.path().join("test.frame");
        let _ = std::fs::write(&frame, b"PSHW");
        let child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        ui.live = Some(LiveDemo {
            system: "snes".into(),
            rom: PathBuf::from("/roms/snes/Test.sfc"),
            child,
            core: PathBuf::from("/cores/snes9x_libretro.so"),
            origin: None,
            reader: pocket_ui::showcase::Reader::new(&frame),
            file: frame.clone(),
            pic: None,
        });
        assert_eq!(ui.active_child_count(), 1);
        ui.showcase_stop();
        assert_eq!(ui.active_child_count(), 0);
        assert!(!frame.exists(), "frame file must be removed immediately on stop");

        // Reap until the terminated child exits cleanly (typically < 50 ms).
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ui.reap.is_empty() && Instant::now() < deadline {
            ui.reap_children(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ui.reap.is_empty(), "terminated showcase child must be reaped cleanly");
    }

    #[test]
    fn early_showcase_exit_falls_back_to_slideshow_and_waits_before_next_spawn() {
        let mut ui = PocketTvUi::default();
        let file1 = pocket_ui::showcase::next_frame_file(std::process::id());
        let file2 = pocket_ui::showcase::next_frame_file(std::process::id());
        assert_ne!(file1, file2, "each demo run must get a unique frame file");
        std::fs::write(&file1, b"PSHW").unwrap();
        std::fs::write(&file2, b"PSHW").unwrap();

        // 1. An active live child that exits early is detected by poll_live() via try_wait() -> ExitedFallback.
        let mut exiting = std::process::Command::new("/bin/true").spawn().expect("spawn true");
        let _ = exiting.wait(); // ensure it has exited before poll_live runs
        ui.live = Some(LiveDemo {
            system: "snes".into(),
            rom: PathBuf::from("/roms/snes/Crash.sfc"),
            child: exiting,
            core: PathBuf::from("/cores/snes9x_libretro.so"),
            origin: None,
            reader: pocket_ui::showcase::Reader::new(&file1),
            file: file1.clone(),
            pic: Some(Rc::new(pocket_ui::cabinet_art::Pic::new(4, 4, 0xff112233))),
        });
        assert_eq!(ui.poll_live(), LiveTick::ExitedFallback, "early exit must fall back to slideshow");
        assert!(ui.live.is_none(), "dead child must be cleared from live slot");
        assert_eq!(ui.failed_rom.as_deref(), Some(Path::new("/roms/snes/Crash.sfc")));
        assert!(!file1.exists(), "dead run's frame file must be cleaned up");
        assert!(file2.exists(), "cleaning run 1 must never remove run 2's unique frame file");

        // 2. While a stopped predecessor is still being reaped, has_pending_cleanup() blocks spawning the next demo.
        let sleeper = std::process::Command::new("/bin/sleep").arg("30").spawn().expect("spawn sleep");
        ui.live = Some(LiveDemo {
            system: "gb".into(),
            rom: PathBuf::from("/roms/gb/First.gb"),
            child: sleeper,
            core: PathBuf::from("/cores/gambatte_libretro.so"),
            origin: None,
            reader: pocket_ui::showcase::Reader::new(&file2),
            file: file2.clone(),
            pic: None,
        });
        ui.showcase_stop();
        assert!(ui.has_pending_cleanup(), "stopped predecessor must block next spawn until reaped");
        let deadline = Instant::now() + Duration::from_secs(2);
        while ui.has_pending_cleanup() && Instant::now() < deadline {
            ui.reap_children(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!ui.has_pending_cleanup(), "once reaped, next demo may spawn cleanly");
        assert!(!file2.exists());
    }

    #[test]
    fn cabinet_tv_to_pocket_tv_transition_waits_for_cabinet_reap_and_orphans() {
        let ui = PocketTvUi::default();
        let mut cab = super::super::app_cabinet_tv::TvState::default();

        // Case 1: Cabinet TV has a live showcase child; stopping it moves the child into Cabinet TV's reap list.
        // Pocket TV's own lists are empty, yet `showcase_cleanup_pending` MUST block spawning a second demo
        // until the stopped Cabinet TV child has actually exited and been reaped.
        let file1 = pocket_ui::showcase::next_frame_file(std::process::id());
        std::fs::write(&file1, b"PSHW").unwrap();
        let sleeper = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        cab.install_test_live_child(sleeper, file1.clone());
        cab.showcase_stop();
        assert!(!ui.has_pending_cleanup(), "Pocket TV's own queues are empty");
        assert!(
            showcase_cleanup_pending(&ui, &cab),
            "Pocket TV must wait for Cabinet TV's stopped child in reap list before spawning"
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while showcase_cleanup_pending(&ui, &cab) && Instant::now() < deadline {
            cab.reap_children(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !showcase_cleanup_pending(&ui, &cab),
            "once Cabinet TV's stopped child exits and is reaped, Pocket TV may start"
        );

        // Case 2: Cabinet TV has an in-flight starting thread; stopping it moves the receiver into Cabinet TV's
        // orphans list. Pocket TV must wait while the starter is in flight AND while the late-arriving child
        // is SIGTERMed and reaped.
        let file2 = pocket_ui::showcase::next_frame_file(std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        cab.install_test_starting_rx(rx, file2);
        cab.showcase_stop();
        assert!(
            showcase_cleanup_pending(&ui, &cab),
            "in-flight Cabinet TV starter in orphans must block Pocket TV spawn"
        );
        let late_child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn late sleep");
        tx.send(Some((late_child, PathBuf::from("/cores/snes9x_libretro.so"), None)))
            .unwrap();
        cab.reap_children(Instant::now());
        // The late child was just SIGTERMed and moved into `cab.reap`; wait until it exits cleanly.
        let deadline = Instant::now() + Duration::from_secs(2);
        while showcase_cleanup_pending(&ui, &cab) && Instant::now() < deadline {
            cab.reap_children(Instant::now());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !showcase_cleanup_pending(&ui, &cab),
            "late-arriving Cabinet TV orphan must be terminated and reaped before Pocket TV spawns"
        );
    }
}
