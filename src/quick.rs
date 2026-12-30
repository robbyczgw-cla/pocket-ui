//! System controls of pocket-ui: the volume keys and their combos, the on-screen display, the quick
//! settings panel (HOME on the shelf) and the time page of Settings.
//!
//! `Sys` owns all of it, so `main.rs` only forwards pad events (`pad`), a timer (`tick`, `next_wake`) and
//! painting (`paint`). The system itself is behind `system_ctl::Hw`; nothing here touches sysfs or runs a tool.
//!
//! Keys (pocket-ui sees the same events as ROCKNIX's `input_sense`, see `fn_keys.rs`):
//! - Vol+/Vol-: `input_sense` changes the volume, we draw the OSD from what it did. Without `input_sense`
//!   (virtual device) we change the volume ourselves.
//! - START + Vol: brightness. SELECT + Vol: colour temperature, the one way left to change it (the panel has no
//!   rows for temperature or contrast; `display.json` is still applied at start). HOME + Vol: ROCKNIX does brightness.
//! - HOME alone on the shelf: the quick settings. Their Performance and Fan rows are `quick_profiles`; "Power…" opens
//!   the power menu.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::audio_route::Sound;
use crate::control;
use crate::display::{Backend, Look};
use crate::keyboard::{Keyboard, Outcome};
use crate::net_state::{HwNet, NetState, Notice, Snapshot};
use crate::manual_time::Picker;
use crate::osd::{Data, Shown};
use crate::pad::{Button, PadEvent};
use crate::perf_fan::Prefs;
use crate::power_menu::{BatteryLine, Choice};
use crate::quick_profiles::{GameView, Profiles, Which};
use crate::touch::HitMap;
use crate::system_ctl::{ClockSet, NtpState, PowerAction, SharedHw, Worker, MIN_BRIGHTNESS, STEP};
use crate::timezone;

/// A and B as the Retroid prints them (see main.rs).
pub const CONFIRM: Button = Button::East;
pub const CANCEL: Button = Button::South;

const REPEAT_DELAY: Duration = Duration::from_millis(320);
const REPEAT_EVERY: Duration = Duration::from_millis(75);
/// How often the OSD looks at what `input_sense` did to the volume.
const OBSERVE_EVERY: Duration = Duration::from_millis(90);
const OBSERVE_AFTER_RELEASE: Duration = Duration::from_millis(450);
/// Brightness is stored (a shell script) once it hasn't moved for this long.
const PERSIST_AFTER: Duration = Duration::from_millis(700);
const REFRESH_EVERY: Duration = Duration::from_millis(2000);
/// How long after the start the first background look at the levels and radios runs (`Sys::tick`), so the panel has
/// them in memory when it first opens: after the first frames, never before them.
const WARM_AFTER: Duration = Duration::from_millis(1500);
/// How long the OSD of a step taken before its level was known waits for the worker's answer.
const PENDING_FOR: Duration = Duration::from_millis(1500);
/// The levels a key set to Brightness goes round (`Sys::cycle_brightness`): few enough to reach any with a few presses.
const BRIGHTNESS_STOPS: [u8; 5] = [MIN_BRIGHTNESS, 25, 50, 75, 100];

/// The stop after level `v`: the next brighter one, from full on the lowest.
fn next_brightness_stop(v: u8) -> u8 {
    BRIGHTNESS_STOPS.into_iter().find(|s| *s > v).unwrap_or(BRIGHTNESS_STOPS[0])
}
pub const TOAST_FOR: Duration = Duration::from_millis(2200);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Game {
    None,
    /// A game of our own host: the OSD can be drawn into it.
    PocketCore,
    /// RetroArch or a standalone emulator.
    Other,
}

/// What `main.rs` knows and `Sys` needs.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    /// The shelf (or a game list) is showing: no setup, no settings page, no pause menu, no game.
    pub shelf: bool,
    pub game: Game,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Out {
    /// Main must not treat this event as its own.
    pub consumed: bool,
    /// SELECT was used with a volume key: releasing it must not switch the look of the shelf.
    pub select_used: bool,
    /// A volume key went down and changes the volume (not brightness or colour): the UI ticks.
    pub volume_step: bool,
    /// The power menu was closed without choosing anything (B, or the power button again).
    pub power_cancelled: bool,
    /// "Back to EmulationStation" was chosen (dArkOS): main saves a game and returns directly.
    pub leave: bool,
    /// "All apps" was chosen (Android, on the shelf): main opens the drawer of every app (`app_android_apps`).
    pub apps: bool,
    /// "Download this shelf" was chosen (RomM, on a console or Favourites shelf): main opens the shelf download sheet.
    pub romm_download: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row {
    Brightness,
    Volume,
    /// Warmer, low-blue screen colours in the evening (`night_light::Prefs`).
    NightLight,
    Wifi,
    Bluetooth,
    /// Games: performance (`quick_profiles`).
    Performance,
    /// Fan outside games on the shelf, Games: fan over a game; not on a device without a fan.
    Fan,
    /// A paired RomM's games on the shelf: All or Downloaded (Settings → Games → RomM → Show games, `romm_shelf`). Only
    /// while paired, on the shelf (`Sys::set_romm_games`).
    RommGames,
    /// Download every undownloaded RomM game on the current console or Favourites shelf (or view an active download).
    RommDownload,
    /// Opens the power menu (Sleep, Restart, Power off, Restart pocket-ui, Restart to boot menu), which comes back
    /// here on B.
    Power,
    /// dArkOS only, on the shelf: direct return to EmulationStation (`Out::leave`).
    BackToEs,
    /// Android only, on the shelf: All apps, the drawer of every app (`Out::apps`, `app_android_apps`).
    Apps,
}

impl Row {
    /// Every row in panel order, as on a device with all of them (docs/user/quick-settings.md, "Quick settings").
    pub const ALL: [Row; 12] = [Row::Brightness, Row::Volume, Row::NightLight, Row::Wifi, Row::Bluetooth, Row::Performance, Row::Fan, Row::RommGames, Row::RommDownload, Row::Power, Row::BackToEs, Row::Apps];

    pub fn label(self) -> &'static str {
        match self {
            Row::Brightness => "Brightness",
            Row::Volume => "Volume",
            Row::NightLight => "Night light",
            Row::Wifi => "Wi-Fi",
            Row::Bluetooth => "Bluetooth",
            Row::Performance => "Performance",
            Row::Fan => "Fan",
            Row::RommGames => "RomM games",
            Row::RommDownload => "Download this shelf",
            Row::Power => "Power…",
            Row::BackToEs => crate::rescue::BACK_ROW,
            Row::Apps => "All apps",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum What {
    Volume,
    Brightness,
    Warmth,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// We change it.
    Act(What),
    /// ROCKNIX changes it; we only show the result.
    Observe(What),
}

#[derive(Default, Clone, Debug)]
pub(crate) struct Polled {
    /// Goes up with every look; 0: nothing looked at yet (rows show a neutral "…", never a read on the UI thread).
    pub seq: u64,
    /// Monotonic generation bumped by every player brightness step so a stale background poll never overwrites it.
    pub brightness_gen: u64,
    /// Monotonic generation bumped by every player volume step so a stale background poll never overwrites it.
    pub volume_gen: u64,
    /// The backlight in percent (`Hw::brightness`), read with the rest.
    pub brightness: Option<u8>,
    /// `Hw::ram_booted` and `Hw::boot_menu_supported` (/proc/cmdline, sysfs): read once, by the first look.
    pub ram_booted: Option<bool>,
    pub boot_menu: Option<bool>,
    pub volume: Option<u8>,
    /// Android media volume steps (`Hw::volume_levels`), read with the volume.
    pub volume_levels: Option<crate::volume_steps::Levels>,
    /// Sub-floor night step reported back by an async volume worker (`step_volume`).
    pub night_volume: Option<u8>,
    /// The output is muted (`Hw::muted`), read with the volume.
    pub muted: Option<bool>,
    /// Where the sound goes (`Hw::sound`), read with the volume: the Volume row's note. None: not looked at yet ("…");
    /// `Sound::Unknown`: asked, PipeWire didn't say.
    pub sound: Option<Sound>,
    /// The Wi-Fi radio as the shared picture has it (`net_state`): `None` where there is none.
    pub wifi: Option<bool>,
    /// A Wi-Fi switch that did not work, until the next one (said once, `Sys::tick`).
    pub wifi_notice: Option<Notice>,
    pub bluetooth: Option<bool>,
    pub ntp: Option<NtpState>,
    pub busy_wifi: bool,
    pub busy_bt: bool,
    pub busy_sync: bool,
    /// Date and time set by hand is being written (`Hw::set_clock` on the worker).
    pub busy_clock: bool,
    /// Its answer, taken once by `take_clock_done` (the toast, the page).
    pub clock_done: Option<(i64, Result<ClockSet, String>)>,
    pub power_error: Option<String>,
    /// The time page's facts, read by the worker (`poll_all` with `time`, `load_zones`): `/etc/localtime`, the zone's
    /// offset from UTC now, and the list of zones (a walk of the zoneinfo tree, once). None: not looked at yet; the
    /// page says "…" (it read all of them on the UI thread, in every frame).
    pub timezone: Option<Option<String>>,
    pub zone_offset: Option<Option<i32>>,
    pub zones: Option<Arc<Vec<String>>>,
}

pub(crate) enum TimePage {
    Summary { sel: usize },
    Regions { sel: usize },
    Zones { heading: String, zones: Vec<String>, sel: usize },
    Search(Box<Keyboard>),
    /// Date and time, set by hand (`manual_time`).
    SetClock(Picker),
}

/// The Time page's rows, top to bottom: Time zone, Network time (1), Date and time.
pub(crate) const TIME_ZONE_ROW: usize = 0;
pub(crate) const BY_HAND_ROW: usize = 2;

/// How many of those rows this system has, from the top: without a way to set the clock by hand no Date and time, and
/// then without Wi-Fi no Network time either.
pub(crate) fn time_rows() -> usize {
    match crate::device::hides_here("set_clock") {
        false => 3,
        true if crate::device::no_wifi_chip() => 1,
        true => 2,
    }
}

/// The power menu (long press of the power button), over whatever was open.
pub(crate) struct PowerMenu {
    pub sel: usize,
    pub choices: Vec<Choice>,
    /// What was open when the menu came up; comes back when it closes.
    pub under: Box<Screen>,
    /// A game is saved first; a restart goes back to Android: the lines under the entries (`Choice::hint`).
    pub ctx: crate::power_menu::Context,
    /// The battery at the top, as it was when the menu opened (`power_menu::battery_now`, from memory).
    pub battery: BatteryLine,
    /// The power key has been held long enough: letting go runs the selected entry (`power_key`).
    pub armed: bool,
}

pub(crate) enum Screen {
    Closed,
    Quick { sel: usize },
    Time(TimePage),
    Power(PowerMenu),
}

#[derive(Default, Debug, Clone, Copy)]
struct Mods {
    home: bool,
    start: bool,
    select: bool,
}

struct Observe {
    what: What,
    next: Instant,
    until: Instant,
    /// What was last shown, so an unchanged level does not redraw.
    last: Option<u32>,
}

pub struct Sys {
    pub(crate) hw: SharedHw,
    /// Android: a game moved the brightness (`brightness_changed_elsewhere`): the level shown may be old, so the next step reads
    /// the window's level first. The row stays meanwhile (an empty panel crashed the view, device test 29.11.2026).
    brightness_stale: bool,
    /// The Wi-Fi as every screen sees it (`net_state`): the Wi-Fi row reads it, the Settings page reads it too.
    net: Arc<NetState>,
    /// Keeps the subscription to `net` alive; it copies the radio into `polled` after every change.
    net_sub: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The newest Wi-Fi switch failure already said.
    seen_notice: u64,
    /// A Wi-Fi switch did not work (what was asked for): the line under the rows says it while the panel stays open.
    pub(crate) wifi_failed: Option<Notice>,
    worker: Worker,
    data_dir: PathBuf,
    /// A test's scratch folder (its `data_dir`): removed with the `Sys`, also when the test panics.
    #[cfg(test)]
    scratch: Option<crate::testutil::TestDir>,
    inline: bool,
    pub(crate) screen: Screen,
    pub(crate) osd: Option<Shown>,
    pub(crate) look: Look,
    pub(crate) backend: Backend,
    #[cfg(target_os = "linux")]
    gamma: Option<crate::gamma::Gamma>,
    #[cfg(target_os = "linux")]
    gamma_touched: bool,
    /// `display.json` says `soft` (pocket-core reads it at its start, and tints only then): written once when the
    /// night light needs the Soft backend and the user never changed the look.
    soft_saved: bool,
    mods: Mods,
    home_tap: bool,
    rocknix_keys: bool,
    /// H700: leave the game/compositor alone during level-key activity (diagnostic override for A/B).
    quiet_game_osd: bool,
    #[cfg(feature = "brick")]
    brick_slider: bool,
    vol_held: Option<(Button, Instant, Mode)>,
    /// Vol+ and Vol- as down/up, so a key reported by two input devices counts once.
    vol_down: [bool; 2],
    held: Option<(Button, Instant)>,
    /// The quick settings were opened from the pause menu: drawn over the paused game, dark in both appearances.
    pub(crate) over_game: bool,
    observe: Option<Observe>,
    /// Detected handheld model (`device::current().model`), overridable in tests.
    model: Option<crate::device::Model>,
    /// Levels we set ourselves, trusted for a moment (a read right after a write can lag).
    pub(crate) levels: Levels,
    /// Sub-floor software attenuation step below the lowest hardware volume step (`0..=volume_steps::NIGHT_STEPS`).
    pub(crate) night_volume: u8,
    /// Suppresses external-poll night-step reconciliation briefly while a ROCKNIX `input_sense` floor restore settles.
    night_lock_until: Option<Instant>,
    /// Kids Mode's ceiling for the volume keys.
    volume_cap: Option<u8>,
    /// Kids Mode: what `rocknix_keys` is outside it, and with Some, the mode is on (`kids_enter`).
    kids_rocknix_keys: Option<bool>,
    persist_at: Option<Instant>,
    pub(crate) polled: Arc<Mutex<Polled>>,
    pub(crate) view: Polled,
    seen: u64,
    next_refresh: Option<Instant>,
    /// When Settings last asked for a look at the levels (`watch_levels`).
    levels_watch: Option<Instant>,
    /// When the first look in the background is due (`WARM_AFTER` after the start); None once it ran.
    warm_at: Option<Instant>,
    /// A step of a level asked before the level was known: the worker took it, the OSD shows when its answer is in
    /// (given up after `PENDING_FOR`).
    pending_osd: Option<(What, Instant)>,
    pub(crate) toast: Option<(String, Instant)>,
    /// Power actions are only recorded (virtual device).
    pub(crate) power_is_mock: bool,
    pub(crate) message: Option<(String, Instant)>,
    /// The sleep module's entry points: Sleep and Power off go through them so the game is saved
    /// and the volume is repaired after waking. Without them, plain `systemctl`.
    sleep: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Where an OSD over a pocket-core game goes: pocket-core's command FIFO (`control::pocket_core`); true when it
    /// was taken. Tests record the lines instead.
    game_osd: std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// An H700 volume key over a pocket-core game: hands the bar's painter to the volume worker, which reads the level
    /// after the key anyway (`h700_volume::key_activity_shown`); false when no worker reads it. Tests feed levels instead.
    volume_feed: std::sync::Arc<dyn Fn(Box<dyn Fn(u8) + Send>) -> bool + Send + Sync>,
    /// An OSD pocket-core didn't take was reported in the log already (once per run of failures).
    osd_lost: bool,
    shutdown: Option<std::sync::Arc<dyn Fn(PowerAction) + Send + Sync>>,
    /// The power menu was closed by B or the power button (reported once through `Out`).
    power_cancelled: bool,
    /// pocket-ui has the power key (`Sleep::power_key_ours`): in the power menu a short press is the next entry, a long one
    /// runs it, and the hint bar says so. The app keeps it current while the menu is open.
    pub power_key_steps: bool,
    /// "Back to EmulationStation" was chosen, reported once through `Out`.
    leave_asked: bool,
    /// "All apps" was chosen; main takes it (`Out::apps`).
    apps_asked: bool,
    /// "Download this shelf" was chosen; main opens the shelf download sheet (`Out::romm_download`).
    romm_download_asked: bool,
    /// The UTC offsets of the zones the time page lists, filled by the worker (`load_offsets`); painting only looks.
    pub(crate) offsets: Arc<Mutex<HashMap<String, Option<i32>>>>,
    pub(crate) now_unix: i64,
    /// A snapshot of the Time page with a made-up clock (`time-wrong`, `time-unsynced`): painted instead of the real
    /// time, never set in the running app.
    pub(crate) clock_fake: Option<i64>,
    /// The clock was set by hand since the start (Date and time): an offline Pocket's clock is then not "may be a
    /// little off" (`clock_check::check`). Memory only.
    pub(crate) clock_by_hand: bool,
    /// The local zone's offset from UTC at a moment (libc's, the chosen zone): what Date and time's picker shows and
    /// sets. Tests give a fixed one.
    pub(crate) offset_at: fn(i64) -> i32,
    /// The Performance and Fan rows: the choices, the device, the game under the panel (all in memory, set by the
    /// App: `set_profile_prefs`, `set_profile_game`).
    pub(crate) profiles: Profiles,
    /// A change of those rows the App has not taken yet (`take_profile_change`).
    profile_change: Option<Prefs>,
    /// The Night light row: Off, On or Scheduled (all in memory, synced with `App::night` via
    /// `set_night_prefs` / `take_night_change`).
    pub(crate) night_prefs: crate::night_light::Prefs,
    /// A change of the Night light row the App has not taken yet (`take_night_change`).
    night_change: Option<crate::night_light::Prefs>,
    /// RomM's Show games while a server is paired (None: no RomM games row), and a change of the row the App has not
    /// taken yet (`set_romm_games` / `take_romm_change`).
    pub(crate) romm_games: Option<crate::romm_shelf::Games>,
    romm_change: Option<crate::romm_shelf::Games>,
    /// Current shelf's RomM batch download offer: `(value_label, running)`. None when nothing to download on this shelf.
    pub(crate) romm_download: Option<(String, bool)>,
    /// Where a finger can tap on the quick settings (filled while painting them).
    pub hits: HitMap,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Levels {
    brightness: Option<(u8, Instant)>,
    volume: Option<(u8, Instant)>,
    android_volume: Option<(crate::volume_steps::Levels, Instant)>,
}

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Sys {
    /// `power_is_mock`: the power actions of `hw` are not real (virtual device).
    pub fn new(hw: SharedHw, data_dir: PathBuf, power_is_mock: bool) -> Sys {
        let mut look = Look::load(&data_dir);
        #[cfg(target_os = "linux")]
        // The card's own screen bridge (`pocket-fb`, `BRICK_FB`: the Brick, dArkOS, BaseOS) has no gamma control: asking it
        // cost a second Wayland connection and a registry round trip before the first frame, for the software tint anyway.
        let (gamma, backend) = if std::env::var_os("POCKETUI_MOCK").is_some() || std::env::var_os("BRICK_FB").is_some() {
            (None, Backend::Soft)
        } else {
            match crate::gamma::Gamma::connect() {
                Ok(g) => {
                    let size = g.size();
                    println!("display look: gamma ramps of {size} entries");
                    (Some(g), Backend::Gamma(size))
                }
                Err(why) => {
                    println!("display look: software tint ({why})");
                    (None, Backend::Soft)
                }
            }
        };
        #[cfg(not(target_os = "linux"))]
        let backend = Backend::Soft;
        look.soft = backend == Backend::Soft;
        if !backend.can_contrast() {
            look.contrast = 0;
        }
        // The night light by the clock, in the very first look: no flash of the plain colours at night, no fade.
        let night_prefs = crate::night_light::Prefs::load(&data_dir);
        look.night = crate::night_light::level_now(&night_prefs);
        let night_volume = crate::volume_steps::load_night_step(&crate::volume_steps::night_volume_dir(&data_dir));
        if night_volume != 0 {
            crate::audio::set_night_step(night_volume);
        }
        let mut sys = Sys {
            net: NetState::new(Arc::new(HwNet::new(hw.clone()))),
            net_sub: None,
            seen_notice: 0,
            wifi_failed: None,
            hw,
            worker: Worker::new(),
            data_dir,
            #[cfg(test)]
            scratch: None,
            inline: false,
            screen: Screen::Closed,
            osd: None,
            look,
            backend,
            #[cfg(target_os = "linux")]
            gamma,
            #[cfg(target_os = "linux")]
            gamma_touched: false,
            soft_saved: false,
            mods: Mods::default(),
            home_tap: false,
            rocknix_keys: crate::fn_keys::rocknix_handles_volume(std::path::Path::new("/")) || host_keys_volume(),
            quiet_game_osd: crate::mako_osd::quiet_h700_games(),
            #[cfg(feature = "brick")]
            brick_slider: crate::brick_profile::board().is_some_and(|b| b.slider()),
            vol_held: None,
            vol_down: [false; 2],
            held: None,
            over_game: false,
            observe: None,
            model: crate::device::current().model,
            levels: Levels::default(),
            night_volume,
            night_lock_until: None,
            brightness_stale: false,
            volume_cap: None,
            kids_rocknix_keys: None,
            persist_at: None,
            polled: Arc::new(Mutex::new(Polled::default())),
            view: Polled::default(),
            seen: 0,
            next_refresh: None,
            levels_watch: None,
            warm_at: Some(Instant::now() + WARM_AFTER),
            pending_osd: None,
            toast: None,
            power_is_mock,
            message: None,
            sleep: None,
            game_osd: std::sync::Arc::new(|line: &str| control::pocket_core(line)),
            volume_feed: std::sync::Arc::new(|show| crate::h700_volume::key_activity_shown(show)),
            osd_lost: false,
            shutdown: None,
            power_cancelled: false,
            power_key_steps: !cfg!(target_os = "android"),
            leave_asked: false,
            apps_asked: false,
            romm_download_asked: false,
            offsets: Arc::new(Mutex::new(HashMap::new())),
            now_unix: unix_now(),
            clock_fake: None,
            clock_by_hand: false,
            offset_at: crate::appearance::utc_offset_now,
            profiles: Profiles::default(),
            profile_change: None,
            night_prefs,
            night_change: None,
            romm_games: None,
            romm_change: None,
            romm_download: None,
            hits: HitMap::default(),
        };
        // Applied, not saved: nothing changed, and the atomic write (fsync on the card) cost ~35 ms of the first frame.
        sys.apply_look(Game::None);
        sys.save_soft_for_night();
        sys.wire_net();
        sys
    }

    /// The picture of the Wi-Fi this panel and Settings → Wi-Fi share (`net_state`).
    pub fn net(&self) -> Arc<NetState> {
        self.net.clone()
    }

    /// On another picture of the Wi-Fi (tests: a stand-in system).
    pub fn with_net(mut self, net: Arc<NetState>) -> Sys {
        self.net = net;
        self.wire_net();
        self
    }

    /// After every change of the shared picture the Wi-Fi row's facts are copied into `polled` (under its lock, so a
    /// later copy is always of a later picture), and the next `tick` shows them.
    fn wire_net(&mut self) {
        let (net, polled) = (self.net.clone(), self.polled.clone());
        self.seen_notice = net.snapshot().notice.map_or(0, |n| n.id);
        let sub: Arc<dyn Fn() + Send + Sync> = Arc::new(move || apply_net(&net, &polled));
        self.net.subscribe(&sub);
        self.net_sub = Some(sub);
    }

    /// For tests: jobs run on the calling thread, and key handling is ours (no `input_sense`).
    pub fn for_test(hw: SharedHw, data_dir: PathBuf) -> Sys {
        let mut sys = Sys::new(hw.clone(), data_dir, true);
        sys.inline = true;
        // The Wi-Fi's worker runs where it is asked, too.
        sys.net = NetState::inline(Arc::new(HwNet::new(hw)));
        sys.wire_net();
        // Tests open the panel themselves; the look at the start is tested on its own.
        sys.warm_at = None;
        sys.rocknix_keys = false;
        sys.backend = Backend::Soft;
        #[cfg(feature = "brick")]
        { sys.brick_slider = false; }
        sys.game_osd = std::sync::Arc::new(|_: &str| false);
        sys.volume_feed = std::sync::Arc::new(|_| false);
        sys
    }

    /// `input_sense` handles Vol+/Vol-, so we only show what it did.
    pub fn set_rocknix_keys(&mut self, on: bool) {
        self.rocknix_keys = on;
    }

    #[cfg(test)]
    pub fn set_model_for_test(&mut self, model: Option<crate::device::Model>) {
        self.model = model;
    }

    /// The sleep module's entry point; without one Sleep calls `systemctl suspend`.
    pub fn set_sleep_handler(&mut self, f: impl Fn() + Send + Sync + 'static) {
        self.sleep = Some(std::sync::Arc::new(f));
    }

    /// Power off and restart (also to the boot menu) through the sleep module: it saves the running game first.
    pub fn set_shutdown_handler(&mut self, f: impl Fn(PowerAction) + Send + Sync + 'static) {
        self.shutdown = Some(std::sync::Arc::new(f));
    }

    /// The system controls this panel uses, for the first start's time zone step.
    pub fn shared_hw(&self) -> SharedHw {
        self.hw.clone()
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn look(&self) -> Look {
        self.look
    }

    fn spawn(&self, key: &'static str, job: impl FnOnce() + Send + 'static) {
        if self.inline {
            job();
        } else {
            #[cfg(test)]
            let test_gain = crate::audio::current_test_gain_state();
            self.worker.submit(key, move || {
                #[cfg(test)]
                let _test_gain = crate::audio::bind_test_gain_state(test_gain);
                job();
            });
        }
    }

    /// The quick settings panel is up (not the time page).
    pub fn quick_open(&self) -> bool {
        matches!(self.screen, Screen::Quick { .. })
    }

    /// The Date and time page's view while it is up (Settings → System → Date and time, or from the quick settings), by
    /// name for the status file and `@where`: "time", "time:regions", "time:zones", "time:search", "time:clock".
    pub fn time_view(&self) -> Option<&'static str> {
        match &self.screen {
            Screen::Time(TimePage::Summary { .. }) => Some("time"),
            Screen::Time(TimePage::Regions { .. }) => Some("time:regions"),
            Screen::Time(TimePage::Zones { .. }) => Some("time:zones"),
            Screen::Time(TimePage::Search(_)) => Some("time:search"),
            Screen::Time(TimePage::SetClock(_)) => Some("time:clock"),
            _ => None,
        }
    }

    /// Changes whenever what the panels show moves (selection, page, typed text): for the UI sounds.
    pub fn ui_mark(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &self.screen {
            Screen::Closed => 0u8.hash(&mut h),
            Screen::Quick { sel } => (1u8, sel, self.profiles.prefs, self.night_prefs).hash(&mut h),
            Screen::Time(TimePage::Summary { sel }) => (2u8, sel).hash(&mut h),
            Screen::Time(TimePage::Regions { sel }) => (3u8, sel).hash(&mut h),
            Screen::Time(TimePage::Zones { heading, sel, .. }) => (4u8, heading, sel).hash(&mut h),
            Screen::Time(TimePage::Search(kb)) => (5u8, &kb.text, kb.row, kb.col, kb.shift, kb.symbols).hash(&mut h),
            Screen::Time(TimePage::SetClock(p)) => (7u8, p).hash(&mut h),
            Screen::Power(m) => (6u8, m.sel, m.armed, self.power_key_steps).hash(&mut h),
        }
        (self.view.wifi, self.view.bluetooth, self.look.warmth, self.look.contrast).hash(&mut h);
        h.finish()
    }

    pub fn is_open(&self) -> bool {
        !matches!(self.screen, Screen::Closed)
    }

    pub fn quiet_game_controls(&self, ctx: &Ctx) -> bool {
        self.quiet_game_osd && ctx.game != Game::None
    }

    /// The volume while its display is up, for a film whose window covers it.
    pub fn volume_shown(&self, now: Instant) -> Option<u8> {
        self.osd.as_ref().filter(|o| o.data.label == "Volume").and_then(|_| self.volume_now(now))
    }

    pub fn has_visible_content(&self) -> bool {
        self.is_open() || self.osd.is_some() || self.toast.is_some() || self.message.is_some()
    }

    /// Key timers still run through next_wake; a hidden shelf does not need frames for them.
    pub fn animating_on_screen(&self, now: Instant) -> bool {
        self.has_visible_content() && self.animating(now)
    }

    /// Anything that needs frames: an OSD, a toast or a message, a key repeating.
    pub fn animating(&self, now: Instant) -> bool {
        self.osd.is_some()
            || self.toast.as_ref().is_some_and(|(_, t)| now < *t + TOAST_FOR)
            || self.message.is_some()
            || self.vol_held.is_some()
            || self.held.is_some()
            || self.observe.is_some()
            || self.pending_osd.is_some()
    }

    /// The next moment `tick` has something to do, for the event loop's timer.
    pub fn next_wake(&self) -> Option<Instant> {
        let mut v: Vec<Instant> = Vec::new();
        v.extend(self.vol_held.map(|(_, t, _)| t));
        v.extend(self.held.map(|(_, t)| t));
        v.extend(self.observe.as_ref().map(|o| o.next));
        v.extend(self.persist_at);
        v.extend(self.osd.as_ref().map(Shown::expires));
        v.extend(self.toast.as_ref().map(|(_, t)| *t + TOAST_FOR));
        v.extend(self.message.as_ref().map(|(_, t)| *t));
        if self.is_open() {
            v.extend(self.next_refresh);
        }
        v.extend(self.warm_at);
        v.into_iter().min()
    }

    // ---- display look -------------------------------------------------------------------------------

    /// Sends the look to wherever it is applied: the compositor, the file pocket-core reads, a running pocket-core.
    fn push_look(&mut self, game: Game) {
        self.apply_look(game);
        self.look.save(&self.data_dir);
    }

    /// `push_look` without saving it.
    fn apply_look(&mut self, game: Game) {
        self.look.soft = self.backend == Backend::Soft;
        // The compositor's table is only taken over once there is something to show (and kept up to date afterwards).
        #[cfg(target_os = "linux")]
        if let Some(g) = &self.gamma {
            if !self.look.is_neutral() || self.gamma_touched {
                g.apply(&self.look);
                self.gamma_touched = true;
            }
        }
        if game == Game::PocketCore && self.look.soft {
            control::pocket_core(&format!("look {} {} {} {}", self.look.warmth, self.look.contrast, self.look.night, self.look.dim));
        }
    }

    /// A step of the night light's fade (or its first, or its last), from its thread: the white point to show now, in
    /// kelvin, 0 = off. Goes through the same `apply_look` as the temperature keys, so the compositor's ramps, the
    /// shelf's tint and a running pocket-core game's tint are worked out from one `Look` (`display.rs`). Returns
    /// whether pocket-ui's own frame needs painting again (only the Soft backend tints it).
    pub fn set_night(&mut self, level: u16, game: Game) -> bool {
        if level == self.look.night {
            return false;
        }
        self.look.night = level;
        self.apply_look(game);
        self.save_soft_for_night();
        self.look.soft
    }

    /// pocket-core starts after a night light that needs the Soft backend: its tint is drawn by pocket-core, which
    /// learns that from `display.json`. Written once, on the worker, and only if the file does not say it yet.
    fn save_soft_for_night(&mut self) {
        if self.look.night == 0 || !self.look.soft || self.soft_saved {
            return;
        }
        self.soft_saved = true;
        let (look, dir) = (self.look, self.data_dir.clone());
        self.spawn("look-soft", move || {
            if !Look::load(&dir).soft {
                look.save(&dir);
            }
        });
    }

    pub fn warmth_data(&self) -> Data {
        let r = crate::display::RANGE as f32;
        Data::new("Colour", self.look.warmth_label(), (self.look.warmth as f32 + r) / (2.0 * r), true)
    }

    // ---- levels --------------------------------------------------------------------------------------

    /// The backlight as last set or seen: what we set a moment ago, else the last background look (`Polled`).
    /// None before the first look; never a read here (the UI thread).
    pub(crate) fn brightness_now(&self, now: Instant) -> Option<u8> {
        match self.levels.brightness {
            Some((v, at)) if now < at + Duration::from_millis(1500) => Some(v),
            _ => self.view.brightness,
        }
    }

    /// The volume, the same way as `brightness_now`.
    pub(crate) fn volume_now(&self, now: Instant) -> Option<u8> {
        match self.levels.volume {
            Some((v, at)) if now < at + Duration::from_millis(1500) => Some(v),
            _ => self.view.volume,
        }
    }

    fn android_volume_now(&self, now: Instant) -> Option<crate::volume_steps::Levels> {
        match self.levels.android_volume {
            Some((lv, at)) if now < at + Duration::from_millis(1500) => Some(lv),
            _ => self.view.volume_levels,
        }
    }

    /// Active sub-floor night volume step (`0..=volume_steps::NIGHT_STEPS`).
    pub fn night_volume(&self) -> u8 {
        self.night_volume
    }

    /// Known active audio route from the live H700 worker (when running) or the last hardware poll (`None` before first poll).
    fn known_route(&self) -> Option<crate::audio_route::RouteKind> {
        if self.model.is_some_and(crate::device::Model::is_h700) {
            if let Some(route) = crate::h700_volume::live_route() {
                return Some(route);
            }
        }
        self.view.sound.as_ref().map(Sound::route_kind)
    }

    /// Whether sub-floor night volume steps are allowed on this device and active audio route.
    fn allow_subfloor_night_steps(&self) -> bool {
        let route = self.known_route().unwrap_or(crate::audio_route::RouteKind::Unknown);
        crate::volume_steps::allow_subfloor_night_steps(self.model, route)
    }

    /// Applies and persists sub-floor night volume step `step`, updating live game and UI audio gain together.
    fn apply_night_volume(&mut self, step: u8) {
        let step = step.min(crate::volume_steps::NIGHT_STEPS);
        let changed = self.night_volume != step;
        self.night_volume = step;
        self.polled.lock().unwrap().night_volume = None;
        crate::audio::set_night_step(step);
        if changed {
            let _ = (self.game_osd)(&format!("night-volume {step}"));
            let dir = crate::volume_steps::night_volume_dir(&self.data_dir);
            self.spawn("night-vol-save", move || crate::volume_steps::save_night_step(&dir, step));
        }
    }

    /// Volume OSD pill for hardware percentage `pct` and mute state, including any active sub-floor night step.
    pub(crate) fn volume_data(&self, pct: u8, muted: bool) -> Data {
        if !muted && pct > 0 && self.night_volume > 0 {
            Data::volume_night(self.night_volume)
        } else {
            Data::percent("Volume", if muted { 0 } else { pct })
        }
    }

    /// Clears a stale night step if the active route disallows sub-floor night steps (H700 built-in speaker)
    /// or external volume controls moved hardware off the lowest audible step.
    fn reconcile_night(&mut self, now: Instant) {
        if let Some(route) = self.known_route() {
            if !crate::volume_steps::allow_subfloor_night_steps(self.model, route) {
                self.night_lock_until = None;
                if self.night_volume != 0 {
                    self.apply_night_volume(0);
                }
                return;
            }
        }
        if self.night_lock_until.is_some_and(|until| now < until) {
            return;
        }
        let allow_night = self.allow_subfloor_night_steps();
        let want = if let Some(lv) = self.view.volume_levels {
            crate::volume_steps::reconcile_android_night(lv, self.night_volume)
        } else if let Some(v) = self.view.volume {
            crate::volume_steps::reconcile_percent_night(v, self.view.muted == Some(true), self.night_volume, allow_night)
        } else {
            return;
        };
        if want != self.night_volume {
            self.apply_night_volume(want);
        }
    }

    /// One step of the backlight; the new level, or None when it wasn't known yet: then the worker reads it, steps
    /// and reports (`pending_osd`), and the UI thread never waits for the read.
    ///
    /// Below the lowest backlight the slider goes on with extra dim (`display::DIM_STEPS`): the picture itself gets darker,
    /// the backlight staying at `MIN_BRIGHTNESS`. Going up takes those steps away first.
    fn step_brightness(&mut self, dir: i32, now: Instant, game: Game) -> Option<u8> {
        if self.step_dim(dir, self.brightness_now(now), game) {
            return Some(self.brightness_now(now).unwrap_or(MIN_BRIGHTNESS));
        }
        self.move_brightness(move |v| (v as i32 + dir * STEP as i32).clamp(MIN_BRIGHTNESS as i32, 100) as u8, now)
    }

    /// One press of a key set to Brightness (`brick_hw::FKey::Brightness`): up to the next of [`BRIGHTNESS_STOPS`], from
    /// full on to the lowest, with the OSD the brightness keys show. A picture on extra dim comes out of it first.
    pub fn cycle_brightness(&mut self, ctx: &Ctx, now: Instant) {
        if !crate::system_ctl::brightness_available() {
            return;
        }
        if self.look.dim > 0 {
            self.step_dim(self.look.dim as i32, None, ctx.game);
        }
        match self.move_brightness(next_brightness_stop, now) {
            Some(v) => self.show(self.brightness_data(v), ctx, now),
            None => self.pending_osd = Some((What::Brightness, now + PENDING_FOR)),
        }
    }

    /// Sets the backlight to what `step` makes of the level it has now; the answer as for [`Self::step_brightness`].
    fn move_brightness(&mut self, step: impl Fn(u8) -> u8 + Send + 'static, now: Instant) -> Option<u8> {
        self.persist_at = Some(now + PERSIST_AFTER);
        // A level from before a game moved it: read where it is now, off this thread, and step from there; every press does,
        // until a fresh level is in (`take_polled`), so a second press never steps from the old one.
        let known = if self.brightness_stale { None } else { self.brightness_now(now) };
        let Some(v) = known else {
            let my_gen = {
                let mut p = self.polled.lock().unwrap();
                p.brightness_gen += 1;
                p.brightness_gen
            };
            let (hw, polled) = (self.hw.clone(), self.polled.clone());
            self.spawn("brightness-unknown", move || {
                let next = step(hw.brightness().unwrap_or(50));
                hw.set_brightness(next);
                let mut p = polled.lock().unwrap();
                if p.brightness_gen == my_gen {
                    p.brightness = Some(next);
                    p.seq += 1;
                }
            });
            return None;
        };
        let next = step(v);
        self.hw.set_brightness(next);
        self.levels.brightness = Some((next, now));
        // The level stays known after this press's 1.5 s (as the volume's read-back): the next press steps from here.
        self.view.brightness = Some(next);
        {
            let mut p = self.polled.lock().unwrap();
            p.brightness = Some(next);
            p.brightness_gen += 1;
        }
        Some(next)
    }

    /// The extra dim part of a brightness step: down from the lowest backlight (or from a dim step) one step darker, up from
    /// a dim step one lighter. Whether it took the step (then the backlight stays as it is). Applied at once like the screen
    /// colour, saved on the worker (`display.json`, which pocket-core and the next start read).
    ///
    /// Not on Android: its player draws the game without pocket-core's multiply layer, so the shelf alone would get darker.
    fn step_dim(&mut self, dir: i32, backlight: Option<u8>, game: Game) -> bool {
        if cfg!(target_os = "android") {
            return false;
        }
        let at_floor = backlight == Some(MIN_BRIGHTNESS);
        if !(self.look.dim > 0 || (dir < 0 && at_floor)) {
            return false;
        }
        let next = (self.look.dim as i32 - dir).clamp(0, crate::display::DIM_STEPS as i32) as u8;
        if next != self.look.dim {
            self.look.dim = next;
            self.apply_look(game);
            let (look, dir) = (self.look, self.data_dir.clone());
            self.spawn("look-save", move || look.save(&dir));
        }
        true
    }

    /// Extra dim on (`Look::dim`), for the panel and the snapshots.
    pub fn dim(&self) -> u8 {
        self.look.dim
    }

    /// The brightness as the slider shows it: a percentage of the backlight, or the extra dim step below it.
    pub(crate) fn brightness_data(&self, pct: u8) -> Data {
        match self.look.dim_label() {
            Some(label) => Data::new("Brightness", label, 0.0, false),
            None => Data::percent("Brightness", pct),
        }
    }

    /// One step of the volume (on the worker: `volume` is a process); None as for `step_brightness`.
    /// Kids Mode: the volume keys stop at `cap`, and a louder volume comes down now. The volume before is kept in a file
    /// of the mode's for `kids_volume_leave`, once. ROCKNIX's own answer to the keys is closed meanwhile
    /// (`fn_keys::kids_keys`), so they are ours to act on, and the power menu has only the everyday entries.
    pub fn kids_volume_enter(&mut self, cap: Option<u8>, data_dir: &std::path::Path) {
        self.volume_cap = cap;
        self.kids_rocknix_keys.get_or_insert(self.rocknix_keys);
        self.rocknix_keys = false;
        let (hw, file) = (self.hw.clone(), data_dir.join("kids-normal-volume"));
        self.spawn("volume", move || {
            let Some(v) = hw.volume() else { return };
            if !file.exists() {
                let _ = crate::fsutil::write_atomic(&file, v.to_string().as_bytes());
            }
            if let Some(cap) = cap.filter(|c| v > *c) {
                hw.set_volume(cap);
            }
        });
    }

    /// Kids Mode went off: the volume from before it, and no ceiling.
    pub fn kids_volume_leave(&mut self, data_dir: &std::path::Path) {
        self.volume_cap = None;
        if let Some(keys) = self.kids_rocknix_keys.take() {
            self.rocknix_keys = keys;
        }
        let (hw, file) = (self.hw.clone(), data_dir.join("kids-normal-volume"));
        self.spawn("volume", move || {
            if let Some(v) = std::fs::read_to_string(&file).ok().and_then(|s| s.trim().parse().ok()) {
                hw.set_volume(v);
            }
            let _ = std::fs::remove_file(&file);
        });
    }

    fn brick_muted(&self) -> bool {
        #[cfg(feature = "brick")]
        { self.brick_slider && self.view.muted == Some(true) }
        #[cfg(not(feature = "brick"))]
        { false }
    }

    fn step_volume(&mut self, dir: i32, now: Instant) -> Option<Data> {
        let cap = self.volume_cap.unwrap_or(100);
        let fine = crate::device::current().fine_volume_steps();
        let model = self.model;
        let (hw, polled) = (self.hw.clone(), self.polled.clone());
        let bump_volume_gen = |polled: &Mutex<Polled>| -> u64 {
            let mut p = polled.lock().unwrap();
            p.volume_gen += 1;
            p.volume_gen
        };
        #[cfg(feature = "brick")]
        if self.brick_slider {
            // Slider moves happen outside this process, even with the shelf hidden. Read its live state
            // on the controls worker; cached view.muted alone can stay stale indefinitely between keys.
            let my_gen = bump_volume_gen(&polled);
            let cur_night = self.night_volume;
            let night_dir = crate::volume_steps::night_volume_dir(&self.data_dir);
            let game_osd = self.game_osd.clone();
            self.spawn("volume", move || {
                let route = hw.sound().map_or(crate::audio_route::RouteKind::Unknown, |s| s.route_kind());
                let allow_night = crate::volume_steps::allow_subfloor_night_steps(model, route);
                let mut next_night = cur_night;
                if hw.muted() != Some(true) {
                    let cur = hw.volume().unwrap_or(50);
                    let (next_pct, night) = crate::volume_steps::step_percent_with_night(
                        cur, cur_night, dir, fine, cap, allow_night, crate::system_ctl::volume_step,
                    );
                    next_night = night;
                    // Apply software attenuation BEFORE raising hardware from 0 to avoid any loud pop.
                    crate::audio::set_night_step(next_night);
                    if next_night != cur_night {
                        crate::volume_steps::save_night_step(&night_dir, next_night);
                        let _ = game_osd(&format!("night-volume {next_night}"));
                    }
                    if next_pct != cur {
                        hw.set_volume(next_pct);
                    }
                }
                // Read back after the helper's slider/key lock, so a racing mute never invents a hidden level.
                let (volume, muted) = (hw.volume(), hw.muted());
                let reconciled = volume.map_or(next_night, |v| crate::volume_steps::reconcile_percent_night(v, muted == Some(true), next_night, allow_night));
                if reconciled != next_night {
                    crate::audio::set_night_step(reconciled);
                    crate::volume_steps::save_night_step(&night_dir, reconciled);
                    let _ = game_osd(&format!("night-volume {reconciled}"));
                }
                let mut p = polled.lock().unwrap();
                if p.volume_gen == my_gen {
                    p.volume = volume;
                    p.muted = muted;
                    p.night_volume = Some(reconciled);
                    p.seq += 1;
                }
            });
            return None;
        }
        // Android media volume uses discrete hardware steps (`Levels`): keep step 1 exact for sub-floor night steps.
        if let Some(lv) = self.android_volume_now(now) {
            let (next_lv, next_night) = crate::volume_steps::step_android_with_night(lv, self.night_volume, dir > 0);
            let next_pct = if next_lv.muted { 0 } else { next_lv.percent() };
            self.apply_night_volume(next_night);
            self.levels.android_volume = Some((next_lv, now));
            self.levels.volume = Some((next_pct, now));
            let my_gen = bump_volume_gen(&polled);
            let night_dir = crate::volume_steps::night_volume_dir(&self.data_dir);
            let game_osd = self.game_osd.clone();
            self.spawn("volume", move || {
                if next_lv.index != lv.index {
                    hw.set_volume_index(next_lv.index);
                }
                let after = hw.volume_levels().unwrap_or(next_lv);
                let reconciled = crate::volume_steps::reconcile_android_night(after, next_night);
                if reconciled != next_night {
                    crate::audio::set_night_step(reconciled);
                    crate::volume_steps::save_night_step(&night_dir, reconciled);
                    let _ = game_osd(&format!("night-volume {reconciled}"));
                }
                let mut p = polled.lock().unwrap();
                if p.volume_gen == my_gen {
                    p.volume_levels = Some(after);
                    p.volume = Some(if after.muted { 0 } else { after.percent() });
                    p.muted = Some(after.muted);
                    p.night_volume = Some(reconciled);
                    p.seq += 1;
                }
            });
            return Some(self.volume_data(next_pct, next_lv.muted));
        }
        // Kids Mode has no quick settings keeping `view` fresh: the worker reads it, unless a step has just set it.
        let known = if self.kids_rocknix_keys.is_some() { self.levels.volume.filter(|(_, at)| now < *at + Duration::from_millis(1500)).map(|(v, _)| v) } else { self.volume_now(now) };
        let Some(v) = known else {
            let my_gen = bump_volume_gen(&polled);
            let cur_night = self.night_volume;
            let night_dir = crate::volume_steps::night_volume_dir(&self.data_dir);
            let game_osd = self.game_osd.clone();
            self.spawn("volume", move || {
                if let Some(lv) = hw.volume_levels() {
                    let (next_lv, next_night) = crate::volume_steps::step_android_with_night(lv, cur_night, dir > 0);
                    crate::audio::set_night_step(next_night);
                    if next_night != cur_night {
                        crate::volume_steps::save_night_step(&night_dir, next_night);
                        let _ = game_osd(&format!("night-volume {next_night}"));
                    }
                    if next_lv.index != lv.index {
                        hw.set_volume_index(next_lv.index);
                    }
                    let after = hw.volume_levels().unwrap_or(next_lv);
                    let reconciled = crate::volume_steps::reconcile_android_night(after, next_night);
                    if reconciled != next_night {
                        crate::audio::set_night_step(reconciled);
                        crate::volume_steps::save_night_step(&night_dir, reconciled);
                        let _ = game_osd(&format!("night-volume {reconciled}"));
                    }
                    let mut p = polled.lock().unwrap();
                    if p.volume_gen == my_gen {
                        p.volume_levels = Some(after);
                        p.volume = Some(if after.muted { 0 } else { after.percent() });
                        p.muted = Some(after.muted);
                        p.night_volume = Some(reconciled);
                        p.seq += 1;
                    }
                    return;
                }
                let sound = hw.sound();
                let route = if model.is_some_and(crate::device::Model::is_h700) {
                    crate::h700_volume::live_route()
                        .or_else(|| sound.as_ref().map(Sound::route_kind))
                        .unwrap_or(crate::audio_route::RouteKind::Unknown)
                } else {
                    sound.as_ref().map(Sound::route_kind).unwrap_or(crate::audio_route::RouteKind::Unknown)
                };
                let allow_night = crate::volume_steps::allow_subfloor_night_steps(model, route);
                let cur = hw.volume().unwrap_or(50);
                let (next_pct, next_night) = crate::volume_steps::step_percent_with_night(
                    cur, cur_night, dir, fine, cap, allow_night, crate::system_ctl::volume_step,
                );
                crate::audio::set_night_step(next_night);
                if next_night != cur_night {
                    crate::volume_steps::save_night_step(&night_dir, next_night);
                    let _ = game_osd(&format!("night-volume {next_night}"));
                }
                if next_pct != cur {
                    hw.set_volume(next_pct);
                }
                // Where it really went (Android has steps of its own), as after a known step below.
                let after = hw.volume().or(Some(next_pct));
                let reconciled = after.map_or(next_night, |a| crate::volume_steps::reconcile_percent_night(a, false, next_night, allow_night));
                if reconciled != next_night {
                    crate::audio::set_night_step(reconciled);
                    crate::volume_steps::save_night_step(&night_dir, reconciled);
                    let _ = game_osd(&format!("night-volume {reconciled}"));
                }
                let mut p = polled.lock().unwrap();
                if p.volume_gen == my_gen {
                    p.volume = after;
                    if let Some(sound) = sound {
                        p.sound = Some(sound);
                    }
                    p.night_volume = Some(reconciled);
                    p.seq += 1;
                }
            });
            return None;
        };
        let allow_night = self.allow_subfloor_night_steps();
        let (next_pct, next_night) = crate::volume_steps::step_percent_with_night(
            v, self.night_volume, dir, fine, cap, allow_night, crate::system_ctl::volume_step,
        );
        // Set software gain BEFORE raising hardware volume from 0 so waking from mute never pops loudly.
        self.apply_night_volume(next_night);
        self.levels.volume = Some((next_pct, now));
        let my_gen = bump_volume_gen(&polled);
        let night_dir = crate::volume_steps::night_volume_dir(&self.data_dir);
        let game_osd = self.game_osd.clone();
        self.spawn("volume", move || {
            if next_pct != v {
                hw.set_volume(next_pct);
            }
            let after = hw.volume().or(Some(next_pct));
            let reconciled = after.map_or(next_night, |a| crate::volume_steps::reconcile_percent_night(a, false, next_night, allow_night));
            if reconciled != next_night {
                crate::audio::set_night_step(reconciled);
                crate::volume_steps::save_night_step(&night_dir, reconciled);
                let _ = game_osd(&format!("night-volume {reconciled}"));
            }
            let mut p = polled.lock().unwrap();
            if p.volume_gen == my_gen {
                p.volume = after;
                p.night_volume = Some(reconciled);
                p.seq += 1;
            }
        });
        Some(self.volume_data(next_pct, false))
    }

    fn step_warmth(&mut self, dir: i32, game: Game) -> bool {
        self.set_warmth(self.look.warmth + dir as i8, game)
    }

    /// The screen colour at `warmth` (clamped to the range), applied and saved like the SELECT + Vol keys do; Settings →
    /// Screen & sound → Screen colour calls it too. Whether it changed.
    pub fn set_warmth(&mut self, warmth: i8, game: Game) -> bool {
        let r = crate::display::RANGE;
        let next = warmth.clamp(-r, r);
        let changed = next != self.look.warmth;
        self.look.warmth = next;
        if changed {
            self.push_look(game);
        }
        changed
    }

    /// Shows an OSD: on the shelf in our own pill, over a pocket-core game through its overlay.
    ///
    /// With no game of ours known, a pocket-core that is running anyway still gets it: one pocket-ui didn't start
    /// or lost track of (pocket-ui restarted under a running game, a game started over SSH). Its window covers the
    /// shelf, so the pill drawn here alone would never be seen while the level visibly changes. The FIFO refuses
    /// at once when no pocket-core reads it, so on the shelf this costs one failed `open`.
    fn show(&mut self, d: Data, ctx: &Ctx, now: Instant) {
        let _ = now;
        let line = format!("osd {}", d.to_wire());
        match ctx.game {
            Game::None => {
                (self.game_osd)(&line);
                self.osd = Some(Shown::update(self.osd.as_ref(), d));
            }
            Game::PocketCore => {
                let taken = (self.game_osd)(&line);
                if !taken && !self.osd_lost {
                    println!("osd: pocket-core didn't take \"{line}\" (its command FIFO is not open)");
                }
                self.osd_lost = !taken;
            }
            Game::Other => {}
        }
    }

    /// A ROCKNIX volume key over an H700 game, with no OSD poll of our own and no redraw of the hidden shelf: the volume
    /// worker reads the level after the key anyway. Over pocket-core it hands that level to the same bar the brightness
    /// shows; a standalone game gets ROCKNIX's small box for both (`mako_osd`). False when no worker reads the level:
    /// the key is then watched as on every other device.
    fn feed_game_volume(&self, ctx: &Ctx) -> bool {
        if ctx.game != Game::PocketCore {
            crate::h700_volume::key_activity();
            return true;
        }
        let osd = self.game_osd.clone();
        (self.volume_feed)(Box::new(move |pct| {
            // The level the worker read, with a night step on the floor shown as that step (`volume_data`).
            let night = crate::audio::night_step();
            let d = if night > 0 && (1..=crate::volume_steps::LINUX_FLOOR).contains(&pct) { Data::volume_night(night) } else { Data::percent("Volume", pct) };
            let _ = osd(&format!("osd {}", d.to_wire()));
        }))
    }

    /// For tests: where OSD lines for pocket-core go instead of its FIFO.
    pub fn set_game_osd(&mut self, f: impl Fn(&str) -> bool + Send + Sync + 'static) {
        self.game_osd = std::sync::Arc::new(f);
    }

    fn data_for(&self, what: What, now: Instant) -> Data {
        match what {
            What::Volume => self.volume_data(self.volume_now(now).unwrap_or(50), self.view.muted == Some(true)),
            What::Brightness => self.brightness_data(self.brightness_now(now).unwrap_or(50)),
            What::Warmth => self.warmth_data(),
        }
    }

    // ---- volume keys -------------------------------------------------------------------------------------

    fn mode_for_volume_key(&self) -> Mode {
        if self.mods.start {
            Mode::Act(What::Brightness)
        } else if self.mods.select {
            Mode::Act(What::Warmth)
        } else if self.mods.home {
            if self.rocknix_keys {
                Mode::Observe(What::Brightness)
            } else {
                Mode::Act(What::Brightness)
            }
        } else if self.rocknix_keys {
            Mode::Observe(What::Volume)
        } else {
            Mode::Act(What::Volume)
        }
    }

    fn vol_key(&mut self, b: Button, pressed: bool, ctx: &Ctx, now: Instant) -> Out {
        let out = Out {
            consumed: true,
            select_used: self.mods.select,
            volume_step: false,
            ..Out::default()
        };
        // The same key from a second device (ROCKNIX's virtual keyboard may repeat it): ignored.
        let slot = &mut self.vol_down[(b == Button::VolDown) as usize];
        if std::mem::replace(slot, pressed) == pressed {
            return out;
        }
        if !pressed {
            if self.vol_held.is_some_and(|(h, _, _)| h == b) {
                self.vol_held = None;
            }
            return out;
        }
        self.home_tap = false;
        let mode = self.mode_for_volume_key();
        self.apply_mode(mode, if b == Button::VolUp { 1 } else { -1 }, ctx, now, true);
        self.vol_held = Some((b, now + REPEAT_DELAY, mode));
        Out {
            volume_step: matches!(mode, Mode::Act(What::Volume) | Mode::Observe(What::Volume)),
            ..out
        }
    }

    /// One step (or one look) of `mode`. `first`: the key just went down.
    fn apply_mode(&mut self, mode: Mode, dir: i32, ctx: &Ctx, now: Instant, first: bool) {
        if matches!(mode, Mode::Act(What::Brightness) | Mode::Observe(What::Brightness))
            && !crate::system_ctl::brightness_available()
        {
            // START + Volume can still dim the picture itself without a backlight percentage.
            if self.step_dim(dir, Some(MIN_BRIGHTNESS), ctx.game) {
                if self.look.dim == 0 {
                    self.osd = None;
                } else {
                    self.show(self.brightness_data(MIN_BRIGHTNESS), ctx, now);
                }
            }
            return;
        }
        match mode {
            Mode::Act(What::Volume) => match self.step_volume(dir, now) {
                Some(d) => self.show(d, ctx, now),
                None => self.pending_osd = Some((What::Volume, now + PENDING_FOR)),
            },
            Mode::Act(What::Brightness) => match self.step_brightness(dir, now, ctx.game) {
                Some(v) => self.show(self.brightness_data(v), ctx, now),
                None => self.pending_osd = Some((What::Brightness, now + PENDING_FOR)),
            },
            Mode::Act(What::Warmth) => {
                self.step_warmth(dir, ctx.game);
                let d = self.warmth_data();
                self.show(d, ctx, now);
            }
            Mode::Observe(What::Volume) if self.observe_night_volume(dir, now, ctx, first) => {}
            Mode::Observe(What::Volume) if self.quiet_game_controls(ctx) && !self.is_open() && self.feed_game_volume(ctx) => {}
            Mode::Observe(What::Brightness) if self.observe_dim(dir, now, ctx) => {}
            Mode::Observe(what) => {
                if first {
                    self.observe = Some(Observe {
                        what,
                        next: now + OBSERVE_EVERY,
                        until: now + OBSERVE_AFTER_RELEASE,
                        last: None,
                    });
                    // ROCKNIX acts when the key goes down; look right away and then every 90 ms.
                    self.poll_now(what);
                    // On H700 the volume worker looks at once too (it polls every 500 ms otherwise): down to 0 % on
                    // the shelf switches the speaker route off and tells the menu sounds without that wait.
                    #[cfg(target_os = "linux")]
                    if what == What::Volume {
                        crate::h700_volume::key_activity();
                    }
                }
            }
        }
    }

    /// Vol+/Vol- where ROCKNIX's `input_sense` steps hardware volume directly: at the lowest audible floor (`LINUX_FLOOR`),
    /// step through the sub-floor night volume levels and keep the hardware sink pinned at `LINUX_FLOOR` (matching `observe_dim`).
    fn observe_night_volume(&mut self, dir: i32, now: Instant, ctx: &Ctx, first: bool) -> bool {
        let handled = self.observe_night_volume_step(dir, now, ctx, first);
        // On H700 the volume worker reads the sink at once (as for any observed key), and a bar it was feeding stops: it
        // would show the plain percentage over the night step (`h700_volume::key_activity`).
        #[cfg(target_os = "linux")]
        if handled {
            crate::h700_volume::key_activity();
        }
        handled
    }

    fn observe_night_volume_step(&mut self, dir: i32, now: Instant, ctx: &Ctx, first: bool) -> bool {
        if !self.allow_subfloor_night_steps() {
            if self.night_volume > 0 {
                self.apply_night_volume(0);
            }
            self.night_lock_until = None;
            return false;
        }
        if ctx.game == Game::Other || self.view.muted == Some(true) {
            return false;
        }
        let floor = crate::volume_steps::LINUX_FLOOR;
        let known = self.volume_now(now);
        let at_floor = known.is_some_and(|v| v > 0 && v <= floor);
        let at_zero = known == Some(0);
        // A real 0 % has no night step: it is the silent level (on H700 the worker keeps the speaker route off or Line
        // Out muted, `h700_volume`). A step left from before never brings the floor back on a press there, and neither
        // does one while the level is not known yet: only ROCKNIX's own step moves the sink then.
        if at_zero && self.night_volume > 0 {
            self.apply_night_volume(0);
        }
        if self.night_volume > 0 && !at_floor {
            return false;
        }
        let restore_floor = |this: &mut Self| {
            let (hw, polled) = (this.hw.clone(), this.polled.clone());
            let my_gen = {
                let mut p = polled.lock().unwrap();
                p.volume_gen += 1;
                p.volume_gen
            };
            let inline = this.inline;
            this.spawn("volume-floor", move || {
                if !inline {
                    std::thread::sleep(Duration::from_millis(150));
                }
                hw.set_volume(floor);
                let mut p = polled.lock().unwrap();
                if p.volume_gen == my_gen {
                    p.volume = Some(floor);
                    p.seq += 1;
                }
            });
            this.levels.volume = Some((floor, now));
            this.night_lock_until = Some(now + Duration::from_millis(450));
        };
        if self.night_volume > 0 {
            if dir < 0 {
                if self.night_volume < crate::volume_steps::NIGHT_STEPS {
                    let next = self.night_volume + 1;
                    self.apply_night_volume(next);
                    restore_floor(self);
                    self.show(Data::volume_night(next), ctx, now);
                    return true;
                }
                // Past the quietest night step: let ROCKNIX drop hardware to 0 (Muted) and clear software attenuation.
                self.apply_night_volume(0);
                self.night_lock_until = None;
                self.levels.volume = Some((0, now));
                self.show(Data::percent("Volume", 0), ctx, now);
                return true;
            }
            if dir > 0 {
                let next = self.night_volume - 1;
                self.apply_night_volume(next);
                restore_floor(self);
                self.show(self.volume_data(floor, false), ctx, now);
                return true;
            }
        }
        if first && dir < 0 && at_floor {
            self.apply_night_volume(1);
            restore_floor(self);
            self.show(Data::volume_night(1), ctx, now);
            return true;
        }
        if first && dir > 0 && at_zero {
            let step = crate::volume_steps::NIGHT_STEPS;
            self.apply_night_volume(step);
            self.levels.volume = Some((floor, now));
            self.night_lock_until = Some(now + Duration::from_millis(450));
            self.show(Data::volume_night(step), ctx, now);
            return true;
        }
        false
    }

    /// HOME + Vol where ROCKNIX moves the backlight: it stops at its lowest level, and extra dim goes on from there as with our
    /// own keys. Up from a dim step takes the step away and puts back the lowest backlight ROCKNIX has just raised, so
    /// the first steps up only lighten the picture, as everywhere. Whether it was a dim step.
    fn observe_dim(&mut self, dir: i32, now: Instant, ctx: &Ctx) -> bool {
        let was = self.look.dim;
        if !self.step_dim(dir, self.brightness_now(now), ctx.game) {
            return false;
        }
        if dir > 0 && was > 0 {
            let (hw, polled) = (self.hw.clone(), self.polled.clone());
            let my_gen = {
                let mut p = polled.lock().unwrap();
                p.brightness_gen += 1;
                p.brightness_gen
            };
            self.spawn("brightness-floor", move || {
                // ROCKNIX acts on the same key press; its write lands first.
                std::thread::sleep(Duration::from_millis(150));
                hw.set_brightness(MIN_BRIGHTNESS);
                let mut p = polled.lock().unwrap();
                if p.brightness_gen == my_gen {
                    p.brightness = Some(MIN_BRIGHTNESS);
                    p.seq += 1;
                }
            });
            self.levels.brightness = Some((MIN_BRIGHTNESS, now));
            self.persist_at = Some(now + PERSIST_AFTER);
        }
        let d = self.brightness_data(MIN_BRIGHTNESS);
        self.show(d, ctx, now);
        true
    }

    /// Reads what ROCKNIX did and shows it if it changed.
    fn poll_now(&mut self, what: What) {
        match what {
            // A file in sysfs, but read on the worker like the volume: the key handler never reads.
            What::Brightness => {
                let hw = self.hw.clone();
                let polled = self.polled.clone();
                let b_gen = polled.lock().unwrap().brightness_gen;
                self.spawn("poll-bright", move || {
                    let v = hw.brightness();
                    let mut p = polled.lock().unwrap();
                    if p.brightness_gen == b_gen {
                        p.brightness = v;
                        p.seq += 1;
                    }
                });
            }
            What::Volume => {
                let hw = self.hw.clone();
                let polled = self.polled.clone();
                let v_gen = polled.lock().unwrap().volume_gen;
                let read_sound = self.model.is_some_and(crate::device::Model::is_h700)
                    && crate::h700_volume::live_route().is_none();
                self.spawn("poll-vol", move || {
                    let (v, muted) = (hw.volume(), hw.muted());
                    let sound = read_sound.then(|| hw.sound()).flatten();
                    let mut p = polled.lock().unwrap();
                    if p.volume_gen == v_gen {
                        p.volume = v;
                        p.muted = muted;
                        if let Some(sound) = sound {
                            p.sound = Some(sound);
                        }
                        p.seq += 1;
                    }
                });
            }
            What::Warmth => {}
        }
    }

    fn show_if_new(&mut self, what: What, value: u32, ctx: &Ctx, now: Instant) {
        if let Some(o) = self.observe.as_mut() {
            if o.last == Some(value) {
                return;
            }
            o.last = Some(value);
        }
        let d = self.data_for(what, now);
        self.show(d, ctx, now);
    }

    // ---- events ----------------------------------------------------------------------------------------------

    /// Feed every pad event here first. Releases always pass through to the shelf.
    pub fn pad(&mut self, pe: &PadEvent, ctx: &Ctx, now: Instant) -> Out {
        let PadEvent::Button { button, pressed, .. } = *pe else {
            return Out::default();
        };
        match button {
            Button::Mode => self.mods.home = pressed,
            Button::Start => self.mods.start = pressed,
            Button::Select => self.mods.select = pressed,
            _ => {}
        }
        if matches!(button, Button::VolUp | Button::VolDown) {
            return self.vol_key(button, pressed, ctx, now);
        }
        if !pressed {
            if self.held.is_some_and(|(h, _)| h == button) {
                self.held = None;
            }
            // A HOME tap on the shelf opens the quick settings.
            if button == Button::Mode && std::mem::take(&mut self.home_tap) && ctx.shelf && ctx.game == Game::None && !self.is_open() {
                self.profiles.game = None;
                self.open_quick(now);
                return Out {
                    consumed: true,
                    ..Out::default()
                };
            }
            return Out::default();
        }
        if !self.is_open() {
            // HOME followed by another button is a combo (Vol, or an emulator shortcut), not a tap.
            // A shelf quick-settings tap can only begin on the shelf with no game running.
            self.home_tap = button == Button::Mode && ctx.shelf && ctx.game == Game::None;
            return Out::default();
        }
        self.press(button, ctx, now);
        Out {
            consumed: true,
            power_cancelled: std::mem::take(&mut self.power_cancelled),
            leave: std::mem::take(&mut self.leave_asked),
            apps: std::mem::take(&mut self.apps_asked),
            romm_download: std::mem::take(&mut self.romm_download_asked),
            ..Out::default()
        }
    }

    /// HOME was used for something else (it left a Settings page for Home): its release is no tap that opens the panel.
    pub fn cancel_home_tap(&mut self) {
        self.home_tap = false;
    }

    /// Opens the panel. Nothing is read here: the device's rows were found on a thread at the start
    /// (`quick_profiles::caps`), the choices and the game are in memory.
    fn open_quick(&mut self, now: Instant) {
        if let Some(caps) = crate::quick_profiles::caps() {
            (self.profiles.cpufreq, self.profiles.fan) = (caps.cpufreq, caps.fan);
        }
        self.screen = Screen::Quick { sel: 0 };
        self.over_game = false;
        self.refresh(now);
        // What the look at the start (or the last open) found: shown at once, the refresh corrects it.
        self.take_polled();
    }

    /// Copies the background's newest answer into `view` (memory only); true when there was a new one.
    fn take_polled(&mut self) -> bool {
        let p = {
            let mut g = self.polled.lock().unwrap();
            if g.seq == self.seen {
                return false;
            }
            let snap = g.clone();
            g.night_volume = None;
            snap
        };
        self.seen = p.seq;
        // Read after the game handed its level back (the levels are read on a thread after this mark): it is the level now.
        if p.brightness.is_some() {
            self.brightness_stale = false;
        }
        let worker_night = p.night_volume;
        self.keeping_row(|s| s.view = p);
        if let Some(night) = worker_night {
            self.night_volume = night.min(crate::volume_steps::NIGHT_STEPS);
        }
        self.reconcile_night(Instant::now());
        true
    }

    /// Changes what decides which rows there are (a row may come or go): the selection stays on its row, not on its number,
    /// so A never lands on another row (Android's All apps under a Volume that went, Power… under RomM's rows).
    fn keeping_row(&mut self, change: impl FnOnce(&mut Self)) {
        let held = match self.screen {
            Screen::Quick { sel } => self.rows().get(sel).copied(),
            _ => None,
        };
        change(self);
        let Some(row) = held else { return };
        let rows = self.rows();
        let now = rows.iter().position(|r| *r == row).unwrap_or(0).min(rows.len().saturating_sub(1));
        if let Screen::Quick { sel } = &mut self.screen {
            *sel = now;
        }
    }

    /// Opens or closes Quick settings on the shelf (used by hardware shortcuts such as TrimUI Brick F1/F2).
    pub fn toggle_quick(&mut self, now: Instant) {
        if self.quick_open() {
            self.screen = Screen::Closed;
            self.over_game = false;
        } else {
            self.open_quick(now);
        }
    }

    /// "Quick settings" in the pause menu: the same panel over the paused game (the caller paints the game behind
    /// it), so a brightness change shows on the game itself. B or HOME closes it, back to the pause menu. `game`:
    /// what the Performance and Fan rows need to know about it (`quick_profiles::GameView`).
    pub fn open_quick_over_game(&mut self, now: Instant, game: GameView) {
        self.profiles.game = Some(game);
        self.open_quick(now);
        self.over_game = true;
    }

    /// The quick settings are up over a paused game (`open_quick_over_game`), also under the power menu opened from
    /// their "Power…" row.
    pub fn quick_over_game(&self) -> bool {
        self.over_game && (self.quick_open() || matches!(&self.screen, Screen::Power(m) if matches!(*m.under, Screen::Quick { .. })))
    }

    /// Settings → Playing → Performance & fan as the App has them now (in memory); the rows show them.
    pub fn set_profile_prefs(&mut self, prefs: Prefs) {
        self.profiles.prefs = prefs;
    }

    /// The choices after a change on the Performance or Fan row, once: the App saves and applies them.
    pub fn take_profile_change(&mut self) -> Option<Prefs> {
        self.profile_change.take()
    }

    /// The game under the panel, as the rows see it (None on the shelf).
    pub fn profile_game(&self) -> Option<GameView> {
        self.profiles.game
    }

    /// Sets the game under the panel (snapshots; `open_quick_over_game` does it for the real panel).
    pub fn set_profile_game(&mut self, game: Option<GameView>) {
        self.profiles.game = game;
    }

    /// Settings → Screen & sound → Night light as the App has it now (in memory); the Quick settings row shows it.
    pub fn set_night_prefs(&mut self, prefs: crate::night_light::Prefs) {
        self.night_prefs = prefs;
    }

    /// The Night light choices after a step on Quick settings' Night light row, once: the App saves and fades to them.
    pub fn take_night_change(&mut self) -> Option<crate::night_light::Prefs> {
        self.night_change.take()
    }

    /// RomM's Show games as the App has it, while a server is paired (None: not paired, or Kids Mode): the RomM games row
    /// shows it, or isn't there. True: it says something else than before.
    pub fn set_romm_games(&mut self, games: Option<crate::romm_shelf::Games>) -> bool {
        let other = self.romm_games != games;
        if other {
            self.keeping_row(|s| s.romm_games = games);
        }
        other
    }

    /// The row to download this shelf's games, and whether that runs. True: it says something else than before.
    pub fn set_romm_download(&mut self, offer: Option<(String, bool)>) -> bool {
        let other = self.romm_download != offer;
        if other {
            self.keeping_row(|s| s.romm_download = offer);
        }
        other
    }

    /// Show games after a press on the RomM games row, once: the App keeps it and reads the shelf again.
    pub fn take_romm_change(&mut self) -> Option<crate::romm_shelf::Games> {
        self.romm_change.take()
    }

    /// The device's rows, for tests and snapshots (normally `quick_profiles::caps`).
    pub fn set_profile_caps(&mut self, cpufreq: bool, fan: bool) {
        (self.profiles.cpufreq, self.profiles.fan) = (cpufreq, fan);
    }

    /// Opens the time page (Settings > System > Advanced > Time).
    /// Opens at once with what is known (the rows say "…" for the rest); the zone list, the zone and its offset come
    /// from the worker (they were read here, and again in every frame).
    pub fn open_time(&mut self, now: Instant) {
        self.want_offsets(&[]);
        self.screen = Screen::Time(TimePage::Summary { sel: 0 });
        if self.polled.lock().unwrap().zones.is_none() {
            let (hw, polled) = (self.hw.clone(), self.polled.clone());
            self.spawn("zones", move || load_zones(&*hw, &polled));
        }
        self.refresh(now);
    }

    /// Has the worker read the UTC offsets of `list` (the zones a page lists; none: just forget the old ones)?
    /// Painting shows nothing in their place until they are in.
    fn want_offsets(&mut self, list: &[String]) {
        self.now_unix = unix_now();
        self.offsets.lock().unwrap().clear();
        if list.is_empty() {
            return;
        }
        let (hw, polled, offsets, at, list) = (self.hw.clone(), self.polled.clone(), self.offsets.clone(), self.now_unix, list.to_vec());
        self.spawn("offsets", move || load_offsets(&*hw, &polled, &offsets, &list, at));
    }

    /// The zone list as far as the worker has read it; empty before.
    pub(crate) fn zone_list(&self) -> &[String] {
        self.view.zones.as_deref().map_or(&[], |z| z.as_slice())
    }

    /// `demo`: what the worker would have found, read here at once (never so in the running app).
    fn time_now(&mut self, list: &[String]) {
        load_zones(&*self.hw, &self.polled);
        poll_all(&*self.hw, &self.net, &self.polled, true);
        self.now_unix = unix_now();
        if !list.is_empty() {
            load_offsets(&*self.hw, &self.polled, &self.offsets, list, self.now_unix);
        }
        self.take_polled();
    }

    /// Puts the screen into a state for `pocket-ui --snapshot sys:<name>` (desktop check of the layouts):
    /// `quick[:row]`, `quick-game[:row]` (opened from a pause menu; the App sets the game, `set_profile_game`), `quick-romm` (a paired RomM),
    /// `quick-muted` (Volume selected, the output muted at 5 %),
    /// `quick-headphones`, `quick-bluetooth`, `quick-bluetooth-long`, `quick-unknown` (Volume selected, the sound
    /// going there; the last: PipeWire didn't say),
    /// `power-off`, `restart` (the power menu from the quick settings' "Power…", on that entry), `power[:row]`,
    /// `power-noboot[:row]`, `time[:row]`, `time-wrong` (the clock at 3 March 2000, offline), `time-wrong-wifi` (the same with Wi-Fi on),
    /// `time-unsynced` (Wi-Fi off, no server yet), `time-set[:field]` (Date and time's picker, offline, on that field),
    /// `time-set-wrong` (the picker opened from the clock of 2000), `time-hand[:row]` (after a set by hand, offline),
    /// `regions`, `zones`, `search`, `osd-volume`, `quick-osd` (the bar over the quick settings), `osd-brightness`, `osd-warmth`, `quick-dim:<step>`, `osd-dim:<step>`.
    pub fn demo(&mut self, what: &str, now: Instant) {
        let (name, arg) = what.split_once(':').map_or((what, 0usize), |(n, a)| (n, a.parse().unwrap_or(0)));
        // A snapshot: the look runs here, so the picture has the values (never so in the running app).
        poll_all(&*self.hw, &self.net, &self.polled, false);
        self.view = self.polled.lock().unwrap().clone();
        match name {
            "quick" => {
                self.profiles.game = None;
                self.screen = Screen::Quick { sel: arg };
            }
            "quick-game" => {
                self.screen = Screen::Quick { sel: arg };
                self.over_game = true;
            }
            // RomM paired with Show games Downloaded: the RomM games row, selected.
            "quick-romm" => {
                self.profiles.game = None;
                self.romm_games = Some(crate::romm_shelf::Games::Downloaded);
                self.screen = Screen::Quick { sel: self.sel_of(Row::RommGames) };
            }
            // Extra dim: `quick-dim:<step>` the panel at the lowest backlight and that step below it (the whole picture darker).
            "quick-dim" => {
                self.profiles.game = None;
                self.view.brightness = Some(MIN_BRIGHTNESS);
                self.look.dim = (arg as u8).clamp(1, crate::display::DIM_STEPS);
                self.look.soft = true;
                self.screen = Screen::Quick { sel: 0 };
            }
            // The output muted at 5 % (the device's sink can be muted with a level left on it).
            "quick-muted" => {
                self.profiles.game = None;
                self.view.volume = Some(5);
                self.view.muted = Some(true);
                self.screen = Screen::Quick { sel: 1 };
            }
            // The sound goes elsewhere than the speaker, or PipeWire didn't say: the Volume row's note.
            "quick-headphones" | "quick-bluetooth" | "quick-bluetooth-long" | "quick-unknown" => {
                self.profiles.game = None;
                self.view.sound = Some(match name {
                    "quick-headphones" => Sound::Headphones,
                    "quick-bluetooth" => Sound::Bluetooth(Some("Soundcore Q30".into())),
                    "quick-bluetooth-long" => Sound::Bluetooth(Some("WH-1000XM4 Wireless Headset".into())),
                    _ => Sound::Unknown,
                });
                self.screen = Screen::Quick { sel: 1 };
            }
            // Wi-Fi off while the wish says on (the boot hooks blocked the radio): the row says Off, the description says what A
            // does; "-failed": A was pressed and the switch did not work, the toast says so.
            "quick-wifi-off" | "quick-wifi-failed" | "quick-wifi-save-failed" => {
                self.profiles.game = None;
                let snap = match name {
                    "quick-wifi-off" => crate::net_state::demo::off(),
                    "quick-wifi-failed" => crate::net_state::demo::switch_failed(),
                    _ => crate::net_state::demo::save_failed(),
                };
                self.net = NetState::demo(snap.clone());
                let mut p = self.polled.lock().unwrap().clone();
                copy_net(&mut p, &snap);
                self.view = p;
                if name != "quick-wifi-off" {
                    self.wifi_failed = snap.notice.clone();
                }
                self.screen = Screen::Quick { sel: self.sel_of(Row::Wifi) };
            }
            "power-off" | "restart" | "restart-ui" => {
                let choices = crate::power_menu::choices(true);
                let want = match name {
                    "restart" => Choice::Restart,
                    "restart-ui" => Choice::RestartUi,
                    _ => Choice::PowerOff,
                };
                let sel = self.sel_of(Row::Power);
                self.screen = Screen::Power(PowerMenu {
                    sel: choices.iter().position(|c| *c == want).unwrap_or(0),
                    choices,
                    under: Box::new(Screen::Quick { sel }),
                    ctx: Default::default(),
                    battery: demo_battery(),
                    armed: false,
                });
            }
            // `power-game`: opened in a game (the lines say the game is saved); `power-nobattery`: no level read;
            // `power-charging`.
            // `power-held`: the power key held in the menu, "Let go to confirm" under the selected entry.
            "power" | "power-noboot" | "power-game" | "power-nobattery" | "power-charging" | "power-held" => {
                use crate::status_corner::Battery;
                let battery = match name {
                    "power-nobattery" => crate::power_menu::battery_line(None),
                    "power-charging" => crate::power_menu::battery_line(Some(Battery { percent: 41, charging: true })),
                    _ => demo_battery(),
                };
                self.screen = Screen::Power(PowerMenu {
                    sel: arg,
                    choices: crate::power_menu::choices(name != "power-noboot"),
                    under: Box::new(Screen::Closed),
                    ctx: crate::power_menu::Context { game: name == "power-game", ram_booted: false },
                    battery,
                    armed: name == "power-held",
                })
            }
            "time" | "time-wrong" | "time-wrong-wifi" | "time-unsynced" | "time-set" | "time-set-wrong" | "time-hand" | "regions" | "zones"
            | "search" => {
                self.open_time(now);
                self.time_now(&[]);
                // The made-up clocks: 3 March 2000 (a dead RTC), and 26 October 2026 13:05 UTC (a plausible one).
                const DEAD_RTC: i64 = 952_077_300;
                const PLAUSIBLE: i64 = 1_793_019_900;
                // Offline: Wi-Fi off, no time server has answered (the first start without Wi-Fi).
                let offline = |s: &mut Sys| {
                    s.view.wifi = Some(false);
                    s.view.ntp = Some(NtpState::Waiting);
                };
                match name {
                    "time-wrong" | "time-set-wrong" => {
                        self.clock_fake = Some(DEAD_RTC);
                        offline(self);
                    }
                    "time-wrong-wifi" => {
                        self.clock_fake = Some(DEAD_RTC);
                        self.view.ntp = Some(NtpState::Waiting);
                    }
                    "time-unsynced" => offline(self),
                    "time-set" => {
                        self.clock_fake = Some(PLAUSIBLE);
                        offline(self);
                    }
                    // After A on the picker: set by hand, still offline.
                    "time-hand" => {
                        self.clock_fake = Some(PLAUSIBLE);
                        self.clock_by_hand = true;
                        offline(self);
                    }
                    _ => {}
                }
                let current = self.view.timezone.clone().flatten().unwrap_or_default();
                self.screen = Screen::Time(match name {
                    "regions" => TimePage::Regions { sel: arg.max(1) },
                    "zones" => {
                        let region = timezone::region_of(&current).to_string();
                        let list: Vec<String> = timezone::zones_in(self.zone_list(), &region).into_iter().map(String::from).collect();
                        let at = list.iter().position(|z| *z == current).unwrap_or(0);
                        self.time_now(&list);
                        TimePage::Zones {
                            heading: region,
                            zones: list,
                            sel: at,
                        }
                    }
                    "search" => TimePage::Search(Box::new(Keyboard {
                        text: "vie".into(),
                        ..Default::default()
                    })),
                    "time-set" | "time-set-wrong" => {
                        let shown = self.clock_fake.unwrap_or_else(unix_now);
                        let mut p = Picker::start(shown, crate::clock_check::built_unix(), self.offset_at);
                        p.sel = arg.min(crate::manual_time::FIELDS.len() - 1);
                        TimePage::SetClock(p)
                    }
                    "time-hand" => TimePage::Summary { sel: if what.contains(':') { arg } else { BY_HAND_ROW } },
                    _ => TimePage::Summary { sel: arg },
                });
            }
            "osd-volume" => self.osd = Some(Shown::new(Data::percent("Volume", 65))),
            // The bar over the quick settings (a Vol key while they are open), on the Volume row.
            "quick-osd" => {
                self.profiles.game = None;
                self.screen = Screen::Quick { sel: 1 };
                self.osd = Some(Shown::new(Data::percent("Volume", 65)));
            }
            "osd-brightness" => self.osd = Some(Shown::new(Data::percent("Brightness", 40))),
            // The bar on an extra dim step over the shelf (`osd-dim:<step>`), the shelf darker with it.
            "osd-dim" => {
                self.look.dim = (arg as u8).clamp(1, crate::display::DIM_STEPS);
                self.look.soft = true;
                self.osd = Some(Shown::new(self.brightness_data(MIN_BRIGHTNESS)));
            }
            "osd-warmth" => {
                self.look.warmth = 4;
                self.osd = Some(Shown::new(self.warmth_data()));
            }
            _ => {}
        }
    }

    /// The power menu: Sleep, Restart, Power off, Restart pocket-ui and, where the device can do it, Restart to boot
    /// menu. It comes up over whatever is open (the quick settings, the time page) and gives it back when closed.
    pub fn open_power(&mut self, now: Instant) {
        self.open_power_in(now, false);
    }

    /// `open_power`, with a game running under it (`game`; also when the quick settings it came from are over one):
    /// the lines under the entries say the game is saved first.
    pub fn open_power_in(&mut self, _now: Instant, game: bool) {
        if self.power_menu_open() {
            return;
        }
        // Known from the background's first look; until then (the first moments) without the boot menu.
        self.take_polled();
        let mut choices = crate::power_menu::choices(self.view.boot_menu == Some(true));
        if self.kids_rocknix_keys.is_some() {
            choices.retain(|c| crate::power_menu::for_a_child(*c));
        }
        let ctx = crate::power_menu::Context { game: game || self.over_game, ram_booted: self.ram_booted() };
        let under = Box::new(std::mem::replace(&mut self.screen, Screen::Closed));
        self.held = None;
        self.screen = Screen::Power(PowerMenu { sel: 0, choices, under, ctx, battery: crate::power_menu::battery_now(), armed: false });
    }

    pub fn power_menu_open(&self) -> bool {
        matches!(self.screen, Screen::Power(_))
    }

    /// The open power menu (for painting).
    pub(crate) fn power_menu(&self) -> Option<&PowerMenu> {
        match &self.screen {
            Screen::Power(m) => Some(m),
            _ => None,
        }
    }

    /// The power key in the open power menu (`powerkey::MenuKey`, from `Sleep::take_menu_key`): for when the pad
    /// gives nothing (RG556 29.11.2026, InputPlumber behind a hung PMIC). A short press moves to the next entry, held it
    /// arms the selected one, letting go runs it. Nothing without an open menu.
    pub fn power_key(&mut self, key: crate::powerkey::MenuKey, now: Instant) -> Out {
        let Screen::Power(m) = &mut self.screen else { return Out::default() };
        let n = m.choices.len();
        match key {
            crate::powerkey::MenuKey::Next => {
                m.sel = (m.sel + 1) % n;
                m.armed = false;
            }
            crate::powerkey::MenuKey::Held => m.armed = true,
            // Only what "Let go to confirm" shows runs: a pad move took it back, or the hold began in another menu.
            crate::powerkey::MenuKey::Run if m.armed => self.power_run(now),
            crate::powerkey::MenuKey::Run => {}
            // Held long enough, let go before the prompt could show (a busy moment): what is selected runs.
            crate::powerkey::MenuKey::RunLate => self.power_run(now),
        }
        Out { consumed: true, leave: std::mem::take(&mut self.leave_asked), ..Out::default() }
    }

    /// The held power key no longer counts (the device slept): "Let go to confirm" goes away.
    pub fn disarm_power(&mut self) {
        if let Screen::Power(m) = &mut self.screen {
            m.armed = false;
        }
    }

    /// Runs the selected entry of the open power menu (A, or the power key let go after holding it).
    fn power_run(&mut self, now: Instant) {
        let Screen::Power(m) = &mut self.screen else { return };
        let n = m.choices.len();
        let action = m.choices[m.sel.min(n - 1)].action();
        self.close();
        if let Some(action) = action {
            self.run_power(action, now);
        } else {
            self.leave_asked = true;
        }
    }

    fn power_press(&mut self, b: Button, now: Instant) {
        let Screen::Power(m) = &mut self.screen else { return };
        let n = m.choices.len();
        // Any other button takes the held power key's "let go to confirm" back.
        m.armed = false;
        match b {
            Button::Up => m.sel = (m.sel + n - 1) % n,
            Button::Down => m.sel = (m.sel + 1) % n,
            // B closes the menu; so does the power button where it is not ours (`power_key` has it where it is).
            b if b == CANCEL || b == Button::Power => {
                let Screen::Power(m) = std::mem::replace(&mut self.screen, Screen::Closed) else { return };
                self.screen = *m.under;
                self.held = None;
                self.power_cancelled = true;
            }
            b if b == CONFIRM => self.power_run(now),
            _ => {}
        }
    }

    pub fn close(&mut self) {
        self.screen = Screen::Closed;
        self.over_game = false;
        self.held = None;
        self.next_refresh = None;
    }

    /// Looks at the system again in the background (backlight, radios, network time, volume and mute).
    pub fn refresh(&mut self, now: Instant) {
        self.next_refresh = Some(now + REFRESH_EVERY);
        // Network time only matters on the time page (timedatectl is a D-Bus call).
        self.poll(matches!(self.screen, Screen::Time(_)));
    }

    fn poll(&mut self, ntp: bool) {
        let (hw, net, polled) = (self.hw.clone(), self.net.clone(), self.polled.clone());
        self.spawn("poll-all", move || poll_all(&*hw, &net, &polled, ntp));
    }

    /// `poll` again and again while a page is open: the volume and mute only where a look at them costs nothing
    /// (`Hw::volume_is_costly`), also when the last look found no answer. The page opened with a full look, and a key that
    /// changes them reads them itself.
    fn poll_again(&mut self, ntp: bool) {
        let (hw, net, polled) = (self.hw.clone(), self.net.clone(), self.polled.clone());
        self.spawn("poll-again", move || {
            let levels = !hw.volume_is_costly();
            poll_system(&*hw, &net, &polled, ntp, levels)
        });
    }

    /// Timers: key repeat, polling, storing the brightness, expiring the OSD. True if something changed on screen.
    pub fn tick(&mut self, ctx: &Ctx, now: Instant) -> bool {
        let visible_before = self.has_visible_content();
        let mut changed = false;
        if let Some((b, next, mode)) = self.vol_held {
            if now >= next {
                self.apply_mode(mode, if b == Button::VolUp { 1 } else { -1 }, ctx, now, false);
                self.vol_held = Some((b, now + REPEAT_EVERY, mode));
                changed = true;
            }
        }
        if let Some((b, next)) = self.held {
            if now >= next {
                self.press(b, ctx, now);
                self.held = Some((b, now + REPEAT_EVERY));
                changed = true;
            }
        }
        if let Some(mut o) = self.observe.take() {
            if self.vol_held.is_some() {
                o.until = now + OBSERVE_AFTER_RELEASE;
            }
            if now >= o.next {
                o.next = now + OBSERVE_EVERY;
                self.observe = Some(o);
                let what = self.observe.as_ref().unwrap().what;
                self.poll_now(what);
            } else {
                self.observe = Some(o);
            }
            if self.observe.as_ref().is_some_and(|o| now >= o.until) {
                self.observe = None;
            }
        }
        // The first look in the background, a moment after the start: the panel opens with what it found, and no
        // row ever reads (pactl, systemctl, rfkill, the backlight) on this thread.
        if self.warm_at.is_some_and(|t| now >= t) {
            self.warm_at = None;
            self.poll(false);
        }
        // Date and time set by hand: its answer (before the look below takes the rest).
        changed |= self.take_clock_done(now);
        // What the background looks found.
        let p = {
            let mut g = self.polled.lock().unwrap();
            let snap = g.clone();
            if snap.seq != self.seen {
                g.night_volume = None;
            }
            snap
        };
        if p.seq != self.seen {
            self.seen = p.seq;
            let (volume_moved, brightness_moved) = (p.volume != self.view.volume, p.brightness != self.view.brightness);
            let mute_moved = p.muted != self.view.muted;
            let had_volume = self.view.volume.is_some() || self.view.muted.is_some();
            let worker_night = p.night_volume;
            self.view = p;
            if let Some(night) = worker_night {
                self.night_volume = night.min(crate::volume_steps::NIGHT_STEPS);
            }
            self.reconcile_night(now);
            if had_volume && (volume_moved || mute_moved) {
                crate::ui_sound::recheck_mute();
            }
            // A frame only when the panel or Settings' level rows show it (the look at the start comes with the shelf on screen).
            changed |= self.is_open() || self.levels_watch.is_some_and(|at| now < at + REFRESH_EVERY);
            let first_look = self.observe.as_ref().is_some_and(|o| o.last.is_none());
            match (self.observe.as_ref().map(|o| o.what), self.view.volume, self.view.brightness) {
                (Some(What::Volume), Some(v), _) if volume_moved || first_look => {
                    self.levels.volume = Some((v, now));
                    self.show_if_new(What::Volume, v as u32, ctx, now);
                }
                (Some(What::Brightness), _, Some(v)) if brightness_moved || first_look => {
                    self.levels.brightness = Some((v, now));
                    self.show_if_new(What::Brightness, v as u32, ctx, now);
                }
                _ => {}
            }
            // A step taken before the level was known (`step_volume`, `step_brightness`): its OSD now.
            match self.pending_osd.take() {
                Some((What::Volume, _)) if self.view.volume.is_some() => {
                    let v = self.view.volume.unwrap_or(0);
                    self.levels.volume = Some((v, now));
                    let muted = self.brick_muted() || self.view.muted == Some(true);
                    self.show(self.volume_data(v, muted), ctx, now);
                }
                Some((What::Brightness, _)) if self.view.brightness.is_some() => {
                    let v = self.view.brightness.unwrap_or(0);
                    self.levels.brightness = Some((v, now));
                    self.show(self.brightness_data(v), ctx, now);
                }
                other => self.pending_osd = other,
            }
        } else {
            // Busy flags and the like change without a new sequence number.
            let p = self.polled.lock().unwrap().clone();
            if p.busy_wifi != self.view.busy_wifi
                || p.busy_bt != self.view.busy_bt
                || p.busy_sync != self.view.busy_sync
                || p.busy_clock != self.view.busy_clock
                || p.power_error != self.view.power_error
            {
                self.view = p;
                changed = true;
            }
            if self.night_volume > 0
                && self.known_route().is_some_and(|r| !crate::volume_steps::allow_subfloor_night_steps(self.model, r))
            {
                self.reconcile_night(now);
                changed |= self.is_open() || self.levels_watch.is_some_and(|at| now < at + REFRESH_EVERY);
            }
        }
        // A Wi-Fi switch that did not work: said once, calmly; the row already shows what the radio really does.
        if let Some(n) = self.view.wifi_notice.as_ref().filter(|n| n.id > self.seen_notice) {
            self.seen_notice = n.id;
            // Over a closed panel nobody would see it (and Settings → Wi-Fi says it on its own page). Said in the line
            // under the rows, where the row's help is, in the alert colour: a toast at the top runs into the title.
            if self.is_open() {
                self.wifi_failed = Some(n.clone());
                changed = true;
            }
        }
        // It goes with the next try, and with the panel.
        if self.wifi_failed.is_some() && (!self.is_open() || self.view.wifi_notice.is_none()) {
            self.wifi_failed = None;
            changed = true;
        }
        if self.pending_osd.is_some_and(|(_, until)| now >= until) {
            self.pending_osd = None;
        }
        if self.persist_at.is_some_and(|t| now >= t) {
            self.persist_at = None;
            if let Some((v, _)) = self.levels.brightness {
                let hw = self.hw.clone();
                self.spawn("persist-brightness", move || hw.persist_brightness(v));
            }
        }
        if self.osd.as_ref().is_some_and(|o| !o.active()) {
            self.osd = None;
            changed = true;
        }
        if self.toast.as_ref().is_some_and(|(_, t)| now >= *t + TOAST_FOR) {
            self.toast = None;
            changed = true;
        }
        if self.message.as_ref().is_some_and(|(_, t)| now >= *t) {
            self.message = None;
            changed = true;
        }
        if self.is_open() && self.next_refresh.is_some_and(|t| now >= t) {
            self.next_refresh = Some(now + REFRESH_EVERY);
            self.poll_again(matches!(self.screen, Screen::Time(_)));
        }
        if self.osd.is_some() {
            changed = true;
        }
        changed && crate::idle::system_input_needs_redraw(
            self.quiet_game_controls(ctx), visible_before, self.has_visible_content())
    }
}

/// The zone list, once (a walk of the zoneinfo tree; on the worker, or a snapshot's own thread).
/// The battery of the power menu's snapshots: 73 %, on battery (the level alone).
fn demo_battery() -> BatteryLine {
    crate::power_menu::battery_line(Some(crate::status_corner::Battery { percent: 73, charging: false }))
}

fn load_zones(hw: &dyn crate::system_ctl::Hw, polled: &Mutex<Polled>) {
    let zones = Arc::new(hw.zones());
    let mut p = polled.lock().unwrap();
    p.zones = Some(zones);
    p.seq += 1;
}

/// The UTC offsets of `list` at `at`, into `offsets` (a file each; on the worker), then a new look so the page is drawn.
fn load_offsets(hw: &dyn crate::system_ctl::Hw, polled: &Mutex<Polled>, offsets: &Mutex<HashMap<String, Option<i32>>>, list: &[String], at: i64) {
    let found: Vec<(String, Option<i32>)> = list.iter().map(|z| (z.clone(), hw.zone_offset(z, at))).collect();
    offsets.lock().unwrap().extend(found);
    polled.lock().unwrap().seq += 1;
}

/// The Wi-Fi row's facts from the shared picture.
fn copy_net(p: &mut Polled, snap: &Snapshot) {
    p.wifi = snap.radio.switch();
    p.busy_wifi = snap.switching.is_some();
    p.wifi_notice = snap.notice.clone();
}

/// After a change of the shared picture: copied into `polled` under its lock, so the copy of a later picture always
/// comes after that of an earlier one.
fn apply_net(net: &NetState, polled: &Mutex<Polled>) {
    let mut p = polled.lock().unwrap_or_else(|e| e.into_inner());
    copy_net(&mut p, &net.snapshot());
    p.seq += 1;
}

/// One look at the system (on the worker, or a snapshot's own thread): the backlight, volume and mute, the radios, and
/// network time, the time zone and its offset when `time` (the time page is open). The battery is the status corner's
/// (its pill at the top right), not read here.
fn poll_all(hw: &dyn crate::system_ctl::Hw, net: &Arc<NetState>, polled: &Mutex<Polled>, time: bool) {
    poll_system(hw, net, polled, time, true);
}

/// [`poll_all`]; without `levels` the volume and mute stay as last read.
fn poll_system(hw: &dyn crate::system_ctl::Hw, net: &Arc<NetState>, polled: &Mutex<Polled>, time: bool, levels: bool) {
    let (b_gen, v_gen) = {
        let p = polled.lock().unwrap();
        (p.brightness_gen, p.volume_gen)
    };
    let brightness = hw.brightness();
    let volume = levels.then(|| (hw.volume(), hw.volume_levels(), hw.muted()));
    let bluetooth = hw.bluetooth();
    // The radio is the shared picture's: looked at there (a look that a switch or connect overtook is dropped).
    net.poll();
    let sound = hw.sound().unwrap_or(Sound::Unknown);
    let ntp = time.then(|| hw.ntp());
    let zone = time.then(|| {
        let zone = hw.timezone();
        let offset = zone.as_deref().and_then(|z| hw.zone_offset(z, unix_now()));
        (zone, offset)
    });
    // These don't change while the system runs.
    let (ram, boot) = {
        let p = polled.lock().unwrap();
        (p.ram_booted, p.boot_menu)
    };
    let ram_booted = ram.or_else(|| Some(hw.ram_booted()));
    let boot_menu = boot.or_else(|| Some(hw.boot_menu_supported()));
    let mut p = polled.lock().unwrap();
    p.ram_booted = ram_booted;
    p.boot_menu = boot_menu;
    if p.brightness_gen == b_gen {
        p.brightness = brightness;
    }
    if let Some(volume) = volume.filter(|_| p.volume_gen == v_gen) {
        (p.volume, p.volume_levels, p.muted) = volume;
    }
    p.sound = Some(sound);
    copy_net(&mut p, &net.snapshot());
    p.bluetooth = bluetooth;
    if ntp.is_some() {
        p.ntp = ntp;
    }
    if let Some((zone, offset)) = zone {
        p.timezone = Some(zone);
        p.zone_offset = Some(offset);
    }
    p.seq += 1;
}

// ---------------------------------------------------------------------------------------------------------
// Quick settings

/// Android's handheld view keeps what Android lets an app change without a permission: Brightness (this app's window) and
/// Volume (the media volume), both `android_controls`. Where Android doesn't answer for the volume (after the first look)
/// the row is not there, never a pretend level; Brightness drops out the same way through `view.brightness` (`rows`).
#[cfg_attr(not(all(target_os = "android", feature = "handheld")), allow(dead_code))]
fn android_rows(mut rows: Vec<Row>, unknown: bool, volume: Option<u8>) -> Vec<Row> {
    rows.retain(|r| matches!(r, Row::Brightness | Row::Volume));
    if !unknown && volume.is_none() {
        rows.retain(|r| *r != Row::Volume);
    }
    rows
}

impl Sys {
    #[cfg(not(feature = "brick"))]
    pub(crate) fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        // From the background's look only (`Polled`); before the first one every row is there, with "…".
        let unknown = self.view.seq == 0;
        if (unknown || self.view.brightness.is_some()) && crate::system_ctl::brightness_available() {
            rows.push(Row::Brightness);
        }
        rows.push(Row::Volume);
        rows.push(Row::NightLight);
        if unknown || self.view.wifi.is_some() {
            rows.push(Row::Wifi);
        }
        if unknown || self.view.bluetooth.is_some() {
            rows.push(Row::Bluetooth);
        }
        rows.extend(self.profiles.rows().into_iter().map(|w| match w {
            Which::Performance => Row::Performance,
            Which::Fan => Row::Fan,
        }));
        rows.push(Row::Power);
        // Android's handheld view: Android owns the radios, the performance profiles and power (`device::ANDROID_HIDES`).
        if crate::device::android_profile() {
            rows = android_rows(rows, unknown, self.view.volume);
            // Every app, one press away on the shelf (not over a game: its pause menu is there).
            if !self.over_game {
                rows.push(Row::Apps);
            }
        }
        self.with_romm_row(rows)
    }

    /// The RomM games row before the rows that open something (Power…, Back to EmulationStation, All apps): while a
    /// server is paired, on the shelf only (it reads the shelf again, never under a paused game).
    fn with_romm_row(&self, mut rows: Vec<Row>) -> Vec<Row> {
        if self.romm_games.is_some() && !self.over_game {
            let at = rows.iter().position(|r| matches!(r, Row::Power | Row::BackToEs | Row::Apps)).unwrap_or(rows.len());
            rows.insert(at, Row::RommGames);
            if self.romm_download.is_some() {
                rows.insert(at + 1, Row::RommDownload);
            }
        }
        rows
    }

    #[cfg(feature = "brick")]
    pub(crate) fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        // From the background's look only (`Polled`); before the first one every row is there, with "…".
        let unknown = self.view.seq == 0;
        if (unknown || self.view.brightness.is_some()) && crate::system_ctl::brightness_available() {
            rows.push(Row::Brightness);
        }
        rows.push(Row::Volume);
        // Standalone Brick/Smart Pro and dArkOS have Night light; NextUI's card leaves compositor effects out.
        if !crate::device::brick() || crate::brick_profile::standalone() {
            rows.push(Row::NightLight);
        }
        if !crate::device::no_own_wifi() && (unknown || self.view.wifi.is_some()) {
            rows.push(Row::Wifi);
        }
        if !crate::device::brick() && !crate::device::hides_here("bluetooth") && (unknown || self.view.bluetooth.is_some()) {
            rows.push(Row::Bluetooth);
        }
        rows.extend(self.profiles.rows().into_iter().map(|w| match w {
            Which::Performance => Row::Performance,
            Which::Fan => Row::Fan,
        }));
        if !{ #[cfg(feature = "brick")] { crate::device::brick() } #[cfg(not(feature = "brick"))] { false } } { rows.push(Row::Power); }
        // dArkOS: the way back to EmulationStation, where a player looks for it (not over a game: the pause menu has its own).
        if crate::darkos::host() && !self.over_game { rows.push(Row::BackToEs); }
        self.with_romm_row(rows)
    }

    /// Button inside an open screen (also called for repeats).
    fn press(&mut self, b: Button, ctx: &Ctx, now: Instant) {
        let repeating = matches!(b, Button::Up | Button::Down | Button::Left | Button::Right);
        if repeating && self.held.is_none_or(|(h, _)| h != b) {
            self.held = Some((b, now + REPEAT_DELAY));
        }
        match self.screen {
            Screen::Quick { .. } => self.quick_press(b, ctx, now),
            Screen::Time(_) => self.time_press(b, now),
            Screen::Power(_) => self.power_press(b, now),
            Screen::Closed => {}
        }
    }

    fn quick_press(&mut self, b: Button, ctx: &Ctx, now: Instant) {
        let rows = self.rows();
        let Screen::Quick { sel } = &mut self.screen else { return };
        // No row at all (Android before it answers for either level): B and HOME still close the panel.
        if rows.is_empty() {
            if b == CANCEL || b == Button::Mode {
                self.close();
            }
            return;
        }
        *sel = (*sel).min(rows.len() - 1);
        match b {
            Button::Up => *sel = (*sel + rows.len() - 1) % rows.len(),
            Button::Down => *sel = (*sel + 1) % rows.len(),
            b if b == CANCEL || b == Button::Mode => self.close(),
            Button::Left | Button::Right => {
                let dir = if b == Button::Left { -1 } else { 1 };
                let row = rows[*sel];
                self.adjust(row, dir, ctx, now);
            }
            b if b == CONFIRM => {
                let row = rows[*sel];
                self.activate(row, now);
            }
            _ => {}
        }
    }

    /// One step of Brightness or Volume from Settings → Screen & sound: the panel's own step (`adjust`), so the two rows
    /// change the same value with the same limits (extra dim below the lowest backlight, Kids Mode's ceiling, the Brick's
    /// slider). Settings keeps its rows painted from `level_label` and asks for a fresh look with `watch_levels`.
    pub fn step_level(&mut self, row: Row, dir: i32, game: Game, now: Instant) {
        if matches!(row, Row::Brightness | Row::Volume) {
            self.adjust(row, dir, &Ctx { shelf: false, game }, now);
        }
    }

    /// A snapshot of Settings: the look at the levels runs here, so the picture has them (never so in the running app).
    pub fn look_levels_now(&mut self) {
        poll_all(&*self.hw, &self.net, &self.polled, false);
        self.view = self.polled.lock().unwrap().clone();
    }

    /// The volume was moved outside this app (Android's player, whose volume keys step Android's media volume): what is
    /// known here is old, so the next key reads it again on the worker and steps from there (`step_volume`). Else Vol+
    /// after a game could step from the level before it, down.
    pub fn volume_changed_elsewhere(&mut self) {
        self.levels.volume = None;
        self.levels.android_volume = None;
        self.view.volume = None;
        self.view.volume_levels = None;
        let mut p = self.polled.lock().unwrap();
        p.volume = None;
        p.volume_levels = None;
        p.night_volume = None;
        p.volume_gen += 1;
        drop(p);
        let night_dir = crate::volume_steps::night_volume_dir(&self.data_dir);
        let night = match self.known_route() {
            Some(route) => crate::volume_steps::reconcile_night_volume(&night_dir, self.model, route),
            None => crate::volume_steps::load_night_step(&night_dir),
        };
        self.night_volume = night;
        crate::audio::set_night_step(night);
    }

    /// Android: a game from this view moved the brightness (START or HOME + Vol in the player, which hands its level back):
    /// the shelf's next START + Vol steps from that level, not from the one it knew before the game.
    pub fn brightness_changed_elsewhere(&mut self) {
        self.levels.brightness = None;
        self.brightness_stale = true;
        self.polled.lock().unwrap().brightness_gen += 1;
    }

    /// Settings shows the Brightness or Volume row: one background look at the levels when the last is older than the
    /// panel's refresh, so a level changed elsewhere (the keys, Android) shows; its answer repaints (`tick`).
    pub fn watch_levels(&mut self, now: Instant) {
        if self.levels_watch.is_none_or(|at| now >= at + REFRESH_EVERY) {
            // Asked every turn while the row shows: after a longer gap it has only just come back.
            let showing = self.levels_watch.replace(now).is_some_and(|at| now < at + REFRESH_EVERY * 2);
            if showing { self.poll_again(false) } else { self.poll(false) }
        }
    }

    fn adjust(&mut self, row: Row, dir: i32, ctx: &Ctx, now: Instant) {
        // The panel covers the shelf, so no OSD: the row itself moves.
        match row {
            Row::Brightness => {
                self.step_brightness(dir, now, ctx.game);
            }
            Row::Volume => {
                self.step_volume(dir, now);
            }
            Row::NightLight => self.step_night_light(dir),
            Row::RommGames => self.step_romm_games(),
            Row::Performance => self.step_profile(Which::Performance, dir, false, now),
            Row::Fan => self.step_profile(Which::Fan, dir, false, now),
            // Wi-Fi and Bluetooth: Right switches on, Left off (0.5.1: every switch takes Left/Right). A held key repeats
            // here, so each only acts when the radio is the other way; unknown or busy, nothing.
            Row::Wifi | Row::Bluetooth => {
                let wifi = row == Row::Wifi;
                let known = if wifi { self.view.wifi } else { self.view.bluetooth };
                if known == Some(dir < 0) {
                    self.toggle_radio(wifi);
                }
            }
            _ => {}
        }
    }

    /// Performance or Fan one step (`wrap`: A, on from the last choice to the first). Only memory here: the App takes
    /// the change (`take_profile_change`), saves and applies it on a thread. A game that keeps its own choice says so.
    fn step_profile(&mut self, w: Which, dir: i32, wrap: bool, now: Instant) {
        let Some(next) = self.profiles.step(w, dir, wrap) else { return };
        self.profiles.prefs = next;
        self.profile_change = Some(next);
        if let Some(kept) = self.profiles.kept(w) {
            self.toast = Some((kept, now));
        }
    }

    fn step_night_light(&mut self, dir: i32) {
        self.night_prefs.step_mode(dir);
        self.night_change = Some(self.night_prefs);
    }

    /// Two choices: Left, Right and A each switch to the other one.
    fn step_romm_games(&mut self) {
        use crate::romm_shelf::Games;
        let Some(games) = self.romm_games else { return };
        let next = if games == Games::All { Games::Downloaded } else { Games::All };
        self.romm_games = Some(next);
        self.romm_change = Some(next);
    }

    fn activate(&mut self, row: Row, now: Instant) {
        match row {
            Row::NightLight => self.step_night_light(1),
            Row::RommGames => self.step_romm_games(),
            Row::Wifi => self.toggle_radio(true),
            Row::Bluetooth => self.toggle_radio(false),
            Row::Performance => self.step_profile(Which::Performance, 1, true, now),
            Row::Fan => self.step_profile(Which::Fan, 1, true, now),
            // Over the panel; B gives the panel back.
            Row::Power => self.open_power(now),
            Row::BackToEs => {
                self.leave_asked = true;
                self.close();
            }
            Row::Apps => {
                self.apps_asked = true;
                self.close();
            }
            Row::RommDownload => {
                self.romm_download_asked = true;
                self.close();
            }
            _ => {}
        }
    }

    fn sel_of(&self, row: Row) -> usize {
        self.rows().iter().position(|r| *r == row).unwrap_or(0)
    }

    fn toggle_radio(&mut self, wifi: bool) {
        let busy = if wifi { self.view.busy_wifi } else { self.view.busy_bt };
        if busy {
            return;
        }
        let known = if wifi { self.view.wifi } else { self.view.bluetooth };
        // Not looked at yet: unknown, and asked about on the worker (never here), as the switch is.
        if known.is_none() && self.view.seq > 0 {
            return;
        }
        let (hw, polled) = (self.hw.clone(), self.polled.clone());
        {
            let mut p = polled.lock().unwrap();
            if wifi {
                p.busy_wifi = true;
            } else {
                p.busy_bt = true;
            }
        }
        if wifi {
            // The shared picture does it: one worker for every change of the radio, the stored wish only after the
            // radio really changed, a notice if it didn't (`net_state`). It switches to the opposite of what the radio
            // is when its turn comes (a fresh read), not of what this row showed.
            let net = self.net.clone();
            self.spawn("wifi", move || {
                if known.is_none() {
                    // Not looked at yet, or no radio: the answer is the shared picture's.
                    net.poll();
                }
                net.toggle();
                apply_net(&net, &polled);
            });
            return;
        }
        self.spawn("bluetooth", move || {
            if let Some(on) = known.or_else(|| hw.bluetooth()) {
                hw.set_bluetooth(!on);
            }
            let mut p = polled.lock().unwrap();
            p.bluetooth = hw.bluetooth();
            p.busy_bt = false;
            p.seq += 1;
        });
    }

    /// From the background's first look (`Polled`): false until then.
    pub(crate) fn ram_booted(&self) -> bool {
        self.view.ram_booted == Some(true)
    }

    #[cfg(feature = "brick")]
    pub fn show_sleep_failure(&mut self, now: Instant) {
        self.message = Some(("Sleep failed. Still on.".into(), now + Duration::from_secs(8)));
    }

    fn run_power(&mut self, action: PowerAction, now: Instant) {
        let hw = self.hw.clone();
        let polled = self.polled.clone();
        let (sleep, shutdown) = (self.sleep.clone(), self.shutdown.clone());
        // Restart pocket-ui touches no system command: it works on the virtual device too.
        if self.power_is_mock && action != PowerAction::RestartUi {
            let what = match action {
                PowerAction::Sleep => "Sleep",
                PowerAction::PowerOff => "Power off",
                PowerAction::Reboot => "Restart",
                PowerAction::RebootBootloader => "Restart to boot menu",
                PowerAction::RestartUi => "Restart pocket-ui",
            };
            self.message = Some((format!("{what}: not on a virtual device, nothing happened."), now + Duration::from_millis(2500)));
        } else if action != PowerAction::Sleep {
            self.message = Some((
                match action {
                    PowerAction::PowerOff => "Powering off…",
                    PowerAction::RebootBootloader => "Restarting to the boot menu…",
                    PowerAction::RestartUi => "Restarting pocket-ui…",
                    _ => "Restarting…",
                }
                .into(),
                now + Duration::from_secs(60),
            ));
        }
        self.spawn("power", move || match (action, sleep, shutdown) {
            (PowerAction::Sleep, Some(f), _) => f(),
            (PowerAction::PowerOff | PowerAction::Reboot | PowerAction::RebootBootloader | PowerAction::RestartUi, _, Some(f)) => f(action),
            _ => {
                if let Err(e) = hw.power(action) {
                    polled.lock().unwrap().power_error = Some(e);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------------------
// Time page

impl Sys {
    fn time_press(&mut self, b: Button, now: Instant) {
        let zones: &[String] = self.view.zones.as_deref().map_or(&[], |z| z.as_slice());
        let Screen::Time(page) = &mut self.screen else { return };
        let current = self.view.timezone.clone().flatten();
        // A list of zones the page just opened: the worker reads their offsets.
        let mut ask: Option<Vec<String>> = None;
        match page {
            TimePage::Summary { sel } => match b {
                Button::Up => *sel = (*sel + time_rows() - 1) % time_rows(),
                Button::Down => *sel = (*sel + 1) % time_rows(),
                b if b == CANCEL => self.close(),
                b if b == CONFIRM && *sel == BY_HAND_ROW => {
                    if self.view.ntp == Some(NtpState::Synced) {
                        // Nothing to correct: network time set it, and would set it again.
                        self.toast = Some(("Network time keeps the clock right.".into(), now));
                    } else if !self.view.busy_clock {
                        let shown = self.clock_fake.unwrap_or_else(unix_now);
                        let built = crate::clock_check::built_unix();
                        *page = TimePage::SetClock(Picker::start(shown, built, self.offset_at));
                    }
                }
                b if b == CONFIRM => {
                    if *sel == TIME_ZONE_ROW {
                        let regions = timezone::regions(zones);
                        let at = current
                            .as_deref()
                            .map(timezone::region_of)
                            .and_then(|r| regions.iter().position(|x| x == r))
                            .map_or(1, |i| i + 1);
                        *page = TimePage::Regions { sel: at };
                    } else if !self.view.busy_sync {
                        self.polled.lock().unwrap().busy_sync = true;
                        let (hw, polled) = (self.hw.clone(), self.polled.clone());
                        let wait = if self.inline { 0 } else { 1500 };
                        self.spawn("sync", move || {
                            hw.sync_time();
                            // The service needs a moment to ask a server.
                            std::thread::sleep(Duration::from_millis(wait));
                            let mut p = polled.lock().unwrap();
                            p.ntp = Some(hw.ntp());
                            p.busy_sync = false;
                            p.seq += 1;
                        });
                    }
                }
                _ => {}
            },
            TimePage::Regions { sel } => {
                let regions = timezone::regions(zones);
                let n = regions.len() + 1; // "Search…" first
                match b {
                    Button::Up => *sel = (*sel + n - 1) % n,
                    Button::Down => *sel = (*sel + 1) % n,
                    Button::L1 => *sel = sel.saturating_sub(5),
                    Button::R1 => *sel = (*sel + 5).min(n - 1),
                    b if b == CANCEL => *page = TimePage::Summary { sel: 0 },
                    b if b == CONFIRM => {
                        if *sel == 0 {
                            *page = TimePage::Search(Box::new(Keyboard::default()));
                        } else {
                            let region = regions[*sel - 1].clone();
                            let list: Vec<String> = timezone::zones_in(zones, &region).into_iter().map(String::from).collect();
                            let at = current.as_ref().and_then(|c| list.iter().position(|z| z == c)).unwrap_or(0);
                            *page = TimePage::Zones {
                                heading: region,
                                zones: list.clone(),
                                sel: at,
                            };
                            ask = Some(list);
                        }
                    }
                    _ => {}
                }
            }
            TimePage::Zones { zones: list, sel, heading } => {
                let n = list.len().max(1);
                match b {
                    Button::Up => *sel = (*sel + n - 1) % n,
                    Button::Down => *sel = (*sel + 1) % n,
                    Button::L1 => *sel = sel.saturating_sub(5),
                    Button::R1 => *sel = (*sel + 5).min(n - 1),
                    b if b == CANCEL => {
                        // Back to where the list came from.
                        let searched = heading.starts_with("Search");
                        *page = if searched {
                            TimePage::Search(Box::new(Keyboard {
                                text: heading.trim_start_matches("Search: ").to_string(),
                                ..Default::default()
                            }))
                        } else {
                            // On the region these cities are in ("Search…" is row 0), not on the first region.
                            let at = timezone::regions(zones).iter().position(|r| r == heading).map_or(1, |i| i + 1);
                            TimePage::Regions { sel: at }
                        };
                    }
                    b if b == CONFIRM => {
                        if let Some(zone) = list.get(*sel).cloned() {
                            self.set_timezone(zone, now);
                        }
                    }
                    _ => {}
                }
            }
            TimePage::SetClock(picker) => match b {
                b if b == CANCEL => *page = TimePage::Summary { sel: BY_HAND_ROW },
                b if b == CONFIRM => {
                    let picker = *picker;
                    self.set_clock(picker, now);
                }
                b => {
                    picker.press(b);
                }
            },
            TimePage::Search(kb) => match kb.press(b) {
                Outcome::Editing => {}
                Outcome::Cancelled => *page = TimePage::Regions { sel: 0 },
                Outcome::Done(text) => {
                    let list: Vec<String> = timezone::search(zones, &text).into_iter().map(String::from).collect();
                    *page = TimePage::Zones {
                        heading: format!("Search: {text}"),
                        zones: list.clone(),
                        sel: 0,
                    };
                    ask = Some(list);
                }
            },
        }
        if let Some(list) = ask {
            self.want_offsets(&list);
        }
    }

    /// A on Date and time's picker: the local time it shows becomes the clock, on the worker (`Hw::set_clock`). A
    /// time `clock_check` would call wrong (before this version was built) is not set: the page says why.
    fn set_clock(&mut self, picker: Picker, now: Instant) {
        let unix = picker.unix(self.offset_at);
        if crate::clock_check::looks_wrong(unix, crate::clock_check::built_unix()) {
            self.toast = Some(("That date is before this version was made.".into(), now));
            return;
        }
        if self.view.busy_clock {
            return;
        }
        self.polled.lock().unwrap().busy_clock = true;
        self.view.busy_clock = true;
        let (hw, polled) = (self.hw.clone(), self.polled.clone());
        self.spawn("set-clock", move || {
            let done = hw.set_clock(unix);
            let mut p = polled.lock().unwrap();
            p.clock_done = Some((unix, done));
            p.busy_clock = false;
            p.seq += 1;
        });
        // Inline (tests): the answer is in already.
        self.take_clock_done(now);
    }

    /// The worker's answer to `set_clock`, once: a toast, back to the page, and the things that follow the clock told.
    fn take_clock_done(&mut self, now: Instant) -> bool {
        let Some((unix, done)) = self.polled.lock().unwrap().clock_done.take() else { return false };
        self.take_polled();
        self.view.busy_clock = false;
        let line = match done {
            Ok(ClockSet::Saved) => "Date and time set.".to_string(),
            Ok(ClockSet::ClockOnly(why)) => {
                eprintln!("time: the clock is set, the RTC isn't ({why})");
                "Set, but only until the next restart.".to_string()
            }
            Ok(ClockSet::Mock) => {
                self.toast = Some(("Not set: this is a virtual device.".into(), now));
                return true;
            }
            Err(e) => {
                self.toast = Some((e, now));
                return true;
            }
        };
        println!("time: set by hand to {unix}");
        self.toast = Some((line, now));
        self.clock_by_hand = true;
        // A snapshot's made-up clock follows the set (the real one has moved by itself).
        if self.clock_fake.is_some() {
            self.clock_fake = Some(unix);
        }
        if matches!(self.screen, Screen::Time(TimePage::SetClock(_))) {
            self.screen = Screen::Time(TimePage::Summary { sel: BY_HAND_ROW });
        }
        self.now_unix = unix_now();
        // The night light's schedule is in local time (its timer also notices the jump itself, TFD_TIMER_CANCEL_ON_SET).
        crate::night_light::poke();
        self.refresh(now);
        true
    }

    fn set_timezone(&mut self, zone: String, now: Instant) {
        match self.hw.set_timezone(&zone) {
            Ok(()) => {
                self.toast = Some((format!("Time zone: {}", timezone::city_here(&zone)), now));
                self.screen = Screen::Time(TimePage::Summary { sel: 0 });
                self.now_unix = unix_now();
                // The new zone is known: the summary shows it at once (its offset is in the list the pick came from),
                // and the look that follows confirms it.
                {
                    let offset = self.offsets.lock().unwrap().get(&zone).copied();
                    let mut p = self.polled.lock().unwrap();
                    p.timezone = Some(Some(zone.clone()));
                    p.zone_offset = offset;
                    p.seq += 1;
                    self.view = p.clone();
                    self.seen = p.seq;
                }
                // The night light's schedule is in local time.
                crate::night_light::poke();
                self.refresh(now);
            }
            Err(e) => self.toast = Some((e, now)),
        }
    }

    /// UTC offset of `zone` as the worker read it (`want_offsets`): None while it has not, Some(None) when the zone
    /// has no file. Memory only.
    pub(crate) fn offset(&self, zone: &str) -> Option<Option<i32>> {
        self.offsets.lock().unwrap().get(zone).copied()
    }
}

/// dArkOS's `ogage` moves the volume on Vol+/Vol- and the brightness on HOME + Vol by itself (docs/DARKOS.md), like
/// ROCKNIX's `input_sense`: pocket-ui then only shows what it did.
#[cfg(feature = "brick")]
fn host_keys_volume() -> bool {
    crate::darkos::host() && crate::darkos::ogage_runs(std::path::Path::new("/"))
}

#[cfg(not(feature = "brick"))]
fn host_keys_volume() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_ctl::spy::Spy;
    use crate::system_ctl::{Hw, MockHw};
    use crate::testutil::TestDir;

    fn sys() -> (Sys, Arc<MockHw>) {
        let hw = Arc::new(MockHw::default().with_zoneinfo("/nonexistent"));
        let dir = TestDir::new("quick");
        let mut s = Sys::for_test(hw.clone(), dir.to_path_buf());
        s.scratch = Some(dir);
        // As a moment after the start: the background's first look is in (`WARM_AFTER`).
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        (s, hw)
    }

    const SHELF: Ctx = Ctx { shelf: true, game: Game::None };

    fn key(s: &mut Sys, b: Button, down: bool, ctx: &Ctx, now: Instant) -> Out {
        s.pad(
            &PadEvent::Button {
                source: 0,
                button: b,
                pressed: down,
            },
            ctx,
            now,
        )
    }

    fn tap(s: &mut Sys, b: Button, ctx: &Ctx, now: Instant) -> Out {
        key(s, b, true, ctx, now);
        key(s, b, false, ctx, now)
    }

    #[test]
    fn plain_volume_keys_change_the_volume_in_5_steps_and_show_it() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        let out = tap(&mut s, Button::VolUp, &SHELF, now);
        assert!(out.consumed && !out.select_used);
        assert_eq!(hw.volume(), Some(50));
        assert_eq!(s.osd.as_ref().unwrap().data, Data::percent("Volume", 50));
        tap(&mut s, Button::VolDown, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        assert_eq!(hw.volume(), Some(40));
        for _ in 0..20 {
            tap(&mut s, Button::VolDown, &SHELF, now);
        }
        assert_eq!(hw.volume(), Some(0));
        assert_eq!(s.osd.as_ref().unwrap().data.value, "Muted");
    }

    /// Presses a moment apart (more than the 1.5 s a press's own level is trusted) each step from where the volume stands:
    /// the view used to keep the level of the last look, so on Android's handheld view a second Vol+ did nothing and a Vol-
    /// went two steps down.
    #[test]
    fn volume_keys_a_moment_apart_each_step_from_where_the_volume_stands() {
        let (mut s, hw) = sys();
        let start = hw.volume().unwrap();
        let mut now = Instant::now();
        for press in 1..=3u8 {
            tap(&mut s, Button::VolUp, &SHELF, now);
            s.take_polled();
            assert_eq!(hw.volume(), Some(start + 5 * press), "Vol+ number {press}");
            now += Duration::from_secs(2);
        }
        tap(&mut s, Button::VolDown, &SHELF, now);
        s.take_polled();
        assert_eq!(hw.volume(), Some(start + 10), "one Vol- is one step down");
        // START + Vol, the brightness, the same way.
        let bright = hw.brightness().unwrap();
        for press in 1..=2u8 {
            now += Duration::from_secs(2);
            key(&mut s, Button::Start, true, &SHELF, now);
            tap(&mut s, Button::VolDown, &SHELF, now);
            key(&mut s, Button::Start, false, &SHELF, now);
            s.take_polled();
            assert_eq!(hw.brightness(), Some(bright - 5 * press), "START + Vol- number {press}");
        }
    }

    /// Android: the player moved the media volume up (its own keys) while the shelf knew the old level; back on the shelf
    /// Vol+ must go up from where the volume is now, not from the old level (that was quieter).
    #[test]
    fn a_volume_key_after_the_volume_moved_elsewhere_steps_from_where_it_is() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        tap(&mut s, Button::VolUp, &SHELF, now);
        s.take_polled();
        let shelf_saw = hw.volume().unwrap();
        hw.set_volume(shelf_saw + 30);
        s.volume_changed_elsewhere();
        let later = now + Duration::from_secs(60);
        tap(&mut s, Button::VolUp, &SHELF, later);
        s.take_polled();
        assert_eq!(hw.volume(), Some(shelf_saw + 35), "Vol+ after the game went up from the game's level");
    }

    /// Android (29.11.2026): START + Vol in the player set the brightness to 70 % while the shelf knew 40 %; back on the shelf
    /// START + Vol+ went to 45 %. It must step from the game's level.
    #[test]
    fn a_brightness_key_after_the_brightness_moved_elsewhere_steps_from_where_it_is() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        key(&mut s, Button::Start, true, &SHELF, now);
        tap(&mut s, Button::VolUp, &SHELF, now);
        key(&mut s, Button::Start, false, &SHELF, now);
        s.take_polled();
        let shelf_saw = hw.brightness().unwrap();
        hw.set_brightness(shelf_saw - 30);
        s.brightness_changed_elsewhere();
        // The row stays while the level is looked up again: on Android, with the volume unknown too, the panel had no row
        // left and painting it crashed the view (Mini V2, 29.11.2026).
        assert!(s.rows().contains(&Row::Brightness), "the Brightness row stays: {:?}", s.rows());
        assert!(s.view.brightness.is_some());
        let later = now + Duration::from_secs(60);
        key(&mut s, Button::Start, true, &SHELF, later);
        tap(&mut s, Button::VolUp, &SHELF, later);
        key(&mut s, Button::Start, false, &SHELF, later);
        // A second press before the fresh level is in steps from the window's level too, never from the old one.
        key(&mut s, Button::Start, true, &SHELF, later);
        tap(&mut s, Button::VolUp, &SHELF, later);
        key(&mut s, Button::Start, false, &SHELF, later);
        s.take_polled();
        assert_eq!(hw.brightness(), Some(shelf_saw - 20), "START + Vol+ twice after the game went up from the game's level");
    }

    #[test]
    fn only_a_volume_change_asks_for_the_volume_tick() {
        let (mut s, _hw) = sys();
        let now = Instant::now();
        assert!(key(&mut s, Button::VolUp, true, &SHELF, now).volume_step, "Vol+ alone");
        assert!(!key(&mut s, Button::VolUp, false, &SHELF, now).volume_step, "the release");
        key(&mut s, Button::Start, true, &SHELF, now);
        assert!(!key(&mut s, Button::VolUp, true, &SHELF, now).volume_step, "START + Vol is brightness");
        key(&mut s, Button::VolUp, false, &SHELF, now);
        key(&mut s, Button::Start, false, &SHELF, now);
        key(&mut s, Button::Select, true, &SHELF, now);
        assert!(!key(&mut s, Button::VolDown, true, &SHELF, now).volume_step, "SELECT + Vol is colour");
    }

    #[test]
    fn start_plus_volume_is_brightness_and_never_goes_dark() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        key(&mut s, Button::Start, true, &SHELF, now);
        tap(&mut s, Button::VolUp, &SHELF, now);
        assert_eq!(hw.brightness(), Some(65));
        assert_eq!(hw.volume(), Some(45), "the volume stays");
        for _ in 0..12 {
            tap(&mut s, Button::VolDown, &SHELF, now);
        }
        assert_eq!(hw.brightness(), Some(MIN_BRIGHTNESS));
        assert_eq!(s.osd.as_ref().unwrap().data, Data::percent("Brightness", 5));
        assert_eq!(s.dim(), 0, "the lowest backlight first, then extra dim");
        // Further down: the extra dim steps, the backlight staying at its floor, and never past the last step.
        for _ in 0..20 {
            tap(&mut s, Button::VolDown, &SHELF, now);
        }
        assert_eq!(hw.brightness(), Some(MIN_BRIGHTNESS), "the backlight never goes below its floor");
        assert_eq!(s.dim(), crate::display::DIM_STEPS);
        assert_eq!(s.osd.as_ref().unwrap().data.value, "Extra dim 3");
        key(&mut s, Button::Start, false, &SHELF, now);
        // Stored once it has settled, not on every step.
        assert_eq!(hw.state().persisted_brightness, None);
        s.tick(&SHELF, now + Duration::from_secs(1));
        assert_eq!(hw.state().persisted_brightness, Some(5));
    }

    /// A key set to Brightness (TrimUI F1/F2): brighter with each press, from full round to the lowest, every press shown.
    #[test]
    fn a_brightness_key_goes_round_the_levels_and_shows_each_one() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        assert_eq!(hw.brightness(), Some(60));
        for want in [75, 100, MIN_BRIGHTNESS, 25, 50, 75] {
            s.cycle_brightness(&SHELF, now);
            assert_eq!(hw.brightness(), Some(want));
            assert_eq!(s.osd.as_ref().unwrap().data, Data::percent("Brightness", want));
        }
        s.tick(&SHELF, now + Duration::from_secs(1));
        assert_eq!(hw.state().persisted_brightness, Some(75), "kept for the next start");
    }

    /// From extra dim the key makes the picture brighter, never darker, and the dimming is gone.
    #[test]
    fn a_brightness_key_leaves_extra_dim() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        key(&mut s, Button::Start, true, &SHELF, now);
        for _ in 0..20 {
            tap(&mut s, Button::VolDown, &SHELF, now);
        }
        key(&mut s, Button::Start, false, &SHELF, now);
        assert!(s.dim() > 0);
        s.cycle_brightness(&SHELF, now);
        assert_eq!((s.dim(), hw.brightness()), (0, Some(25)));
        assert_eq!(s.osd.as_ref().unwrap().data, Data::percent("Brightness", 25));
    }

    /// Over a game the level goes to pocket-core's own bar, and a level a game changed meanwhile is read first.
    #[test]
    fn a_brightness_key_over_a_game_shows_in_the_game_and_steps_from_the_real_level() {
        let (mut s, hw) = sys();
        let told = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = told.clone();
        s.set_game_osd(move |l| {
            sink.lock().unwrap().push(l.to_string());
            true
        });
        let game = Ctx { shelf: false, game: Game::PocketCore };
        let now = Instant::now();
        hw.set_brightness(25);
        s.brightness_changed_elsewhere();
        s.cycle_brightness(&game, now);
        s.tick(&game, now + Duration::from_millis(100));
        assert_eq!(hw.brightness(), Some(50));
        let want = format!("osd {}", Data::percent("Brightness", 50).to_wire());
        assert!(told.lock().unwrap().contains(&want), "{:?}", told.lock().unwrap());
    }

    #[test]
    fn select_plus_volume_is_colour_temperature_and_marks_select_used() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        key(&mut s, Button::Select, true, &SHELF, now);
        let out = tap(&mut s, Button::VolUp, &SHELF, now);
        assert!(out.select_used);
        assert_eq!(s.look().warmth, 1);
        assert_eq!(hw.volume(), Some(45));
        tap(&mut s, Button::VolDown, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        assert_eq!(s.look().warmth, -1);
        assert_eq!(s.osd.as_ref().unwrap().data.value, "Cooler 1");
        for _ in 0..30 {
            tap(&mut s, Button::VolUp, &SHELF, now);
        }
        assert_eq!(s.look().warmth, crate::display::RANGE);
        assert_eq!(Look::load(&s.data_dir).warmth, crate::display::RANGE, "pocket-core reads it from the file");
        assert!(Look::load(&s.data_dir).soft);
    }

    /// Settings → Screen & sound → Screen colour: the same look, the same file and the same range as SELECT + Vol.
    #[test]
    fn the_screen_colour_row_sets_the_look_the_keys_set() {
        let (mut s, _hw) = sys();
        assert_eq!(s.look().warmth_label(), "Neutral");
        assert!(s.set_warmth(s.look().warmth + 1, Game::None));
        assert_eq!((s.look().warmth, s.look().warmth_label().as_str()), (1, "Warmer 1"));
        assert_eq!(Look::load(&s.data_dir).warmth, 1, "saved at once");
        assert!(s.set_warmth(-90, Game::None));
        assert_eq!(s.look().warmth, -crate::display::RANGE, "the same range as the keys");
        assert_eq!(s.look().warmth_label(), "Cooler 10");
        assert!(!s.set_warmth(-90, Game::None), "already at the end: nothing changes");
        assert!(s.set_warmth(0, Game::None) && s.look().is_neutral());
        assert!(Look::load(&s.data_dir).is_neutral());
    }

    #[test]
    fn the_night_light_goes_through_the_one_look_and_the_keys_keep_working() {
        let (mut s, _hw) = sys();
        let now = Instant::now();
        assert_eq!(s.look().night, 0, "off at the start (no night-light.json)");
        assert!(s.look.soft, "the mock has no gamma table: the Soft look");
        // A step of the fade: the look carries it, pocket-ui's own frame needs painting again (Soft).
        assert!(s.set_night(4400, Game::None));
        assert_eq!(s.look().night, 4400);
        let night = s.look().gains();
        assert!(night[0] == 1.0 && night[2] < night[1] && night[1] < 1.0, "{night:?}");
        assert!(!s.set_night(4400, Game::None), "the same level again: nothing to do");
        assert!(Look::load(&s.data_dir).soft, "pocket-core is told to tint when it starts (display.json, written for the night light)");
        // The temperature keys still work, and add to it.
        key(&mut s, Button::Select, true, &SHELF, now);
        tap(&mut s, Button::VolUp, &SHELF, now);
        tap(&mut s, Button::VolUp, &SHELF, now);
        key(&mut s, Button::Select, false, &SHELF, now);
        assert_eq!((s.look().warmth, s.look().night), (2, 4400));
        let both = s.look().gains();
        assert!(both[2] < night[2], "warmer than the night light alone: {both:?} {night:?}");
        let text = std::fs::read_to_string(s.data_dir.join(Look::FILE)).unwrap();
        assert!(!text.contains("night"), "the night light follows the clock and is not saved: {text}");
        // Off again: exactly the chosen temperature.
        assert!(s.set_night(0, Game::None));
        assert_eq!(s.look().gains(), Look { warmth: 2, ..Look::default() }.gains());
        // Neutral again with nothing chosen: the compositor's table is left alone, nothing to tint.
        s.look.warmth = 0;
        assert!(s.look().is_neutral());
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_running_night_light_is_there_from_the_first_look() {
        let hw = Arc::new(MockHw::default().with_zoneinfo("/nonexistent"));
        let dir = TestDir::new("quick-night");
        crate::night_light::Prefs { mode: crate::night_light::Mode::On, strength: 5, ..Default::default() }.save(&dir);
        let s = Sys::for_test(hw, dir.to_path_buf());
        assert_eq!(s.look().night, 3200, "On at the start: no flash of plain colours");
        // On the worker, so give it a moment (to the backup copy that the write ends with: the folder goes after it).
        let backup = crate::fsutil::backup_path(&dir.join(Look::FILE));
        let told = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            Look::load(&dir).soft && std::fs::metadata(&backup).is_ok_and(|m| m.len() > 0)
        });
        assert!(told, "and pocket-core is told");
    }

    #[test]
    fn a_volume_key_reported_by_two_devices_counts_once() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        key(&mut s, Button::VolUp, true, &SHELF, now);
        key(&mut s, Button::VolUp, true, &SHELF, now);
        key(&mut s, Button::VolUp, false, &SHELF, now);
        key(&mut s, Button::VolUp, false, &SHELF, now);
        assert_eq!(hw.volume(), Some(50));
        key(&mut s, Button::VolUp, true, &SHELF, now);
        assert_eq!(hw.volume(), Some(55), "and the next press counts again");
    }

    #[test]
    fn a_held_volume_key_repeats_after_a_delay() {
        let (mut s, hw) = sys();
        let t0 = Instant::now();
        key(&mut s, Button::VolUp, true, &SHELF, t0);
        assert_eq!(hw.volume(), Some(50));
        s.tick(&SHELF, t0 + Duration::from_millis(200));
        assert_eq!(hw.volume(), Some(50), "not yet");
        s.tick(&SHELF, t0 + Duration::from_millis(330));
        assert_eq!(hw.volume(), Some(55));
        s.tick(&SHELF, t0 + Duration::from_millis(420));
        assert_eq!(hw.volume(), Some(60));
        key(&mut s, Button::VolUp, false, &SHELF, t0 + Duration::from_millis(430));
        s.tick(&SHELF, t0 + Duration::from_millis(900));
        assert_eq!(hw.volume(), Some(60), "released");
        assert!(s.next_wake().is_some(), "the OSD still has to go away");
    }

    #[test]
    fn with_input_sense_running_the_volume_is_only_shown() {
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let now = Instant::now();
        // input_sense changed the volume to 55 behind our back.
        hw.set_volume(55);
        key(&mut s, Button::VolUp, true, &SHELF, now);
        assert_eq!(hw.volume(), Some(55), "we did not step it ourselves");
        s.tick(&SHELF, now + Duration::from_millis(5));
        assert_eq!(s.osd.as_ref().map(|o| o.data.clone()), Some(Data::percent("Volume", 55)));
        // HOME + Vol is ROCKNIX's brightness: observed too.
        s.osd = None;
        let hw2 = hw.clone();
        key(&mut s, Button::VolUp, false, &SHELF, now);
        key(&mut s, Button::Mode, true, &SHELF, now);
        hw2.set_brightness(70);
        key(&mut s, Button::VolDown, true, &SHELF, now + Duration::from_secs(2));
        // Read on the worker (inline here), shown by the next tick.
        s.tick(&SHELF, now + Duration::from_millis(2005));
        assert_eq!(s.osd.as_ref().map(|o| o.data.clone()), Some(Data::percent("Brightness", 70)));
        // START + Vol is ours even then.
        key(&mut s, Button::Mode, false, &SHELF, now);
        key(&mut s, Button::Start, true, &SHELF, now);
        key(&mut s, Button::VolUp, true, &SHELF, now + Duration::from_secs(3));
        assert_eq!(hw.brightness(), Some(75));
    }

    #[test]
    fn extra_dim_goes_first_on_the_way_up_and_is_kept_for_the_next_start() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        hw.set_brightness(MIN_BRIGHTNESS);
        hw.persist_brightness(MIN_BRIGHTNESS);
        s.levels.brightness = Some((MIN_BRIGHTNESS, now));
        key(&mut s, Button::Start, true, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        assert_eq!(s.dim(), 2);
        assert_eq!(s.look().dim_gain(), crate::display::DIM_GAIN[2], "the picture is darker (shelf, ramps, pocket-core)");
        assert_eq!(shown(&s).map(|d| (d.value, d.frac)), Some(("Extra dim 2".to_string(), 0.0)));
        // Saved for pocket-core and the next start; the stored backlight is the one it was.
        assert_eq!(Look::load(&s.data_dir).dim, 2);
        s.tick(&SHELF, now + Duration::from_secs(1));
        assert_eq!(hw.state().persisted_brightness, Some(MIN_BRIGHTNESS), "extra dim never stores another backlight");
        let again = Sys::for_test(hw.clone(), s.data_dir.clone());
        assert_eq!(again.dim(), 2, "a restart comes up as dark as it was left");
        // Up: the dim steps go first, the backlight stays; then the backlight goes up as before.
        let later = now + Duration::from_millis(1200);
        tap(&mut s, Button::VolUp, &SHELF, later);
        assert_eq!((s.dim(), hw.brightness()), (1, Some(MIN_BRIGHTNESS)));
        tap(&mut s, Button::VolUp, &SHELF, later);
        assert_eq!((s.dim(), hw.brightness()), (0, Some(MIN_BRIGHTNESS)));
        assert_eq!(shown(&s), Some(Data::percent("Brightness", 5)));
        assert!(s.look().is_neutral(), "nothing left of it");
        tap(&mut s, Button::VolUp, &SHELF, later);
        assert_eq!((s.dim(), hw.brightness()), (0, Some(10)));
        assert_eq!(Look::load(&s.data_dir).dim, 0);
    }

    /// Settings v2: Settings → Screen & sound's Brightness and Volume rows step the very values the quick settings' rows do,
    /// with the same limits (extra dim below the lowest backlight, the top at 100) and the same label: one logic, two places.
    #[test]
    fn settings_level_rows_change_what_the_quick_settings_change() {
        let now = Instant::now();
        let (mut panel, hw_p) = sys();
        let (mut rows, hw_r) = sys();
        for (s, hw) in [(&mut panel, &hw_p), (&mut rows, &hw_r)] {
            hw.set_brightness(20);
            hw.set_volume(90);
            poll_all(&*s.hw, &s.net, &s.polled, false);
            s.take_polled();
        }
        panel.open_quick(now);
        assert!(!rows.is_open(), "Settings' rows need no panel");
        // Down past the lowest backlight into extra dim, and up again.
        for dir in [-1, -1, -1, -1, -1, 1, 1, 1] {
            panel.adjust(Row::Brightness, dir, &SHELF, now);
            rows.step_level(Row::Brightness, dir, Game::None, now);
            assert_eq!((hw_r.brightness(), rows.dim()), (hw_p.brightness(), panel.dim()), "brightness {dir}");
            assert_eq!(rows.level_label(Row::Brightness, now), panel.level_label(Row::Brightness, now));
        }
        assert!(hw_r.brightness() != Some(20) || rows.dim() > 0, "the rows moved it");
        // Up to the top and down.
        for dir in [1, 1, 1, -1] {
            panel.adjust(Row::Volume, dir, &SHELF, now);
            rows.step_level(Row::Volume, dir, Game::None, now);
            assert_eq!(hw_r.volume(), hw_p.volume(), "volume {dir}");
            assert_eq!(rows.level_label(Row::Volume, now), panel.level_label(Row::Volume, now));
        }
        assert_eq!(hw_r.volume(), Some(95), "90, up to 100 and no further, then a step down");
        // Only the two levels: another row of the panel is not Settings' business.
        let before = (hw_r.brightness(), hw_r.volume(), rows.profile_change.is_some());
        rows.step_level(Row::Performance, 1, Game::None, now);
        assert_eq!((hw_r.brightness(), hw_r.volume(), rows.profile_change.is_some()), before);
    }

    #[test]
    fn a_saved_brightness_above_the_floor_is_untouched_by_extra_dim() {
        // A level the player chose (40 %) comes back as it was: no dim step, no other backlight.
        let (mut s, hw) = sys();
        let now = Instant::now();
        hw.set_brightness(40);
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        assert_eq!(s.dim(), 0);
        s.open_quick(now);
        s.adjust(Row::Brightness, -1, &SHELF, now);
        assert_eq!((hw.brightness(), s.dim()), (Some(35), 0), "a step down from 40 is the backlight's");
        s.adjust(Row::Brightness, 1, &SHELF, now);
        assert_eq!((hw.brightness(), s.dim()), (Some(40), 0));
    }

    #[test]
    fn the_quick_settings_row_goes_on_below_five_percent() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        hw.set_brightness(10);
        s.levels.brightness = Some((10, now));
        s.open_quick(now);
        for _ in 0..3 {
            s.adjust(Row::Brightness, -1, &SHELF, now);
        }
        assert_eq!((hw.brightness(), s.dim()), (Some(MIN_BRIGHTNESS), 2));
        for _ in 0..5 {
            s.adjust(Row::Brightness, -1, &SHELF, now);
        }
        assert_eq!(s.dim(), crate::display::DIM_STEPS, "stops at the last step");
    }

    #[test]
    fn home_plus_volume_with_input_sense_goes_on_below_rocknix_floor() {
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let now = Instant::now();
        // ROCKNIX has the backlight at its floor; HOME + Vol- once more: extra dim, ours.
        hw.set_brightness(MIN_BRIGHTNESS);
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        key(&mut s, Button::Mode, true, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        assert_eq!(s.dim(), 1);
        assert_eq!(shown(&s).map(|d| d.value), Some("Extra dim 1".to_string()));
        // HOME + Vol+: ROCKNIX raises the backlight on the press; the dim step goes and the floor comes back.
        hw.set_brightness(10);
        tap(&mut s, Button::VolUp, &SHELF, now + Duration::from_secs(1));
        assert_eq!((s.dim(), hw.brightness()), (0, Some(MIN_BRIGHTNESS)), "the first step up only lightens the picture");
        key(&mut s, Button::Mode, false, &SHELF, now);
    }

    fn shown(s: &Sys) -> Option<Data> {
        s.osd.as_ref().map(|o| o.data.clone())
    }

    #[test]
    fn with_input_sense_running_vol_down_is_shown_every_time_also_after_a_vol_up() {
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let t0 = Instant::now();
        hw.set_volume(50);
        // Ten presses each way, as input_sense changes the volume at the key down.
        for i in 0..10u64 {
            for (b, to) in [(Button::VolUp, 55u8), (Button::VolDown, 50u8)] {
                let now = t0 + Duration::from_secs(2 * i + if b == Button::VolUp { 0 } else { 1 });
                s.osd = None;
                hw.set_volume(to);
                key(&mut s, b, true, &SHELF, now);
                s.tick(&SHELF, now + Duration::from_millis(5));
                assert_eq!(shown(&s), Some(Data::percent("Volume", to)), "{b:?} press {i}");
                key(&mut s, b, false, &SHELF, now + Duration::from_millis(80));
            }
        }
    }

    #[test]
    fn vol_down_whose_change_comes_after_our_first_look_is_shown_with_the_new_level() {
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let now = Instant::now();
        hw.set_volume(50);
        key(&mut s, Button::VolDown, true, &SHELF, now);
        s.tick(&SHELF, now + Duration::from_millis(5));
        // input_sense's `volume down` (a shell script) took its time.
        hw.set_volume(45);
        s.tick(&SHELF, now + Duration::from_millis(100));
        s.tick(&SHELF, now + Duration::from_millis(200));
        assert_eq!(shown(&s), Some(Data::percent("Volume", 45)));
    }

    #[test]
    fn with_input_sense_a_held_vol_down_follows_the_volume_down_to_zero_and_shows_zero() {
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let now = Instant::now();
        hw.set_volume(10);
        hw.set_volume(5);
        key(&mut s, Button::VolDown, true, &SHELF, now);
        s.tick(&SHELF, now + Duration::from_millis(10));
        assert_eq!(shown(&s), Some(Data::percent("Volume", 5)));
        // The repeat: input_sense steps again while held.
        hw.set_volume(0);
        s.tick(&SHELF, now + Duration::from_millis(400));
        s.tick(&SHELF, now + Duration::from_millis(500));
        assert_eq!(shown(&s), Some(Data::percent("Volume", 0)));
        // At 0 the key still gets an answer: the level, unchanged.
        key(&mut s, Button::VolDown, false, &SHELF, now + Duration::from_millis(600));
        s.osd = None;
        key(&mut s, Button::VolDown, true, &SHELF, now + Duration::from_secs(3));
        s.tick(&SHELF, now + Duration::from_millis(3005));
        assert_eq!(shown(&s), Some(Data::percent("Volume", 0)));
    }

    #[test]
    fn home_tap_on_the_shelf_opens_quick_settings_but_not_with_another_button_or_in_a_game() {
        let (mut s, _) = sys();
        let now = Instant::now();
        let out = tap(&mut s, Button::Mode, &SHELF, now);
        assert!(out.consumed && matches!(s.screen, Screen::Quick { .. }));
        s.close();
        // HOME + Vol is a combo, not a tap.
        key(&mut s, Button::Mode, true, &SHELF, now);
        tap(&mut s, Button::VolUp, &SHELF, now);
        key(&mut s, Button::Mode, false, &SHELF, now);
        assert!(!s.is_open());
        // Not while a game runs, nor on screens that are not the shelf.
        tap(
            &mut s,
            Button::Mode,
            &Ctx {
                shelf: false,
                game: Game::PocketCore,
            },
            now,
        );
        assert!(!s.is_open());
        tap(
            &mut s,
            Button::Mode,
            &Ctx {
                shelf: false,
                game: Game::None,
            },
            now,
        );
        assert!(!s.is_open());
    }

    #[test]
    fn home_held_across_game_exit_never_opens_quick_settings() {
        let (mut s, _) = sys();
        let now = Instant::now();
        for start in [
            Ctx { shelf: false, game: Game::PocketCore },
            Ctx { shelf: false, game: Game::Other },
            Ctx { shelf: false, game: Game::None },
        ] {
            key(&mut s, Button::Mode, true, &start, now);
            let out = key(&mut s, Button::Mode, false, &SHELF, now + Duration::from_millis(50));
            assert!(!out.consumed && !s.is_open(), "HOME held from {start:?} must not open quick settings on release");
        }
    }

    #[test]
    fn stale_poll_never_overwrites_a_newer_brightness_or_volume_step() {
        use std::sync::{Arc, Barrier};
        struct BarrierHw {
            inner: Arc<MockHw>,
            read_done: Arc<Barrier>,
            resume_commit: Arc<Barrier>,
        }
        impl crate::system_ctl::Hw for BarrierHw {
            fn brightness(&self) -> Option<u8> { self.inner.brightness() }
            fn set_brightness(&self, pct: u8) { self.inner.set_brightness(pct) }
            fn persist_brightness(&self, pct: u8) { self.inner.persist_brightness(pct) }
            fn volume(&self) -> Option<u8> { self.inner.volume() }
            fn set_volume(&self, pct: u8) { self.inner.set_volume(pct) }
            fn muted(&self) -> Option<bool> { self.inner.muted() }
            fn sound(&self) -> Option<Sound> {
                // `poll_all` calls `sound()` after reading brightness/volume and before locking `polled`.
                self.read_done.wait();
                self.resume_commit.wait();
                self.inner.sound()
            }
            fn wifi(&self) -> Option<bool> { self.inner.wifi() }
            fn set_wifi(&self, on: bool) -> Result<(), String> { self.inner.set_wifi(on) }
            fn bluetooth(&self) -> Option<bool> { self.inner.bluetooth() }
            fn set_bluetooth(&self, on: bool) { self.inner.set_bluetooth(on) }
            fn battery(&self) -> Option<crate::system_ctl::Battery> { self.inner.battery() }
            fn timezone(&self) -> Option<String> { self.inner.timezone() }
            fn set_timezone(&self, z: &str) -> Result<(), String> { self.inner.set_timezone(z) }
            fn zones(&self) -> Vec<String> { self.inner.zones() }
            fn zone_offset(&self, z: &str, at: i64) -> Option<i32> { self.inner.zone_offset(z, at) }
            fn ntp(&self) -> NtpState { self.inner.ntp() }
            fn sync_time(&self) { self.inner.sync_time() }
            fn set_clock(&self, epoch: i64) -> Result<ClockSet, String> { self.inner.set_clock(epoch) }
            fn ram_booted(&self) -> bool { self.inner.ram_booted() }
            fn boot_menu_supported(&self) -> bool { self.inner.boot_menu_supported() }
            fn power(&self, action: crate::system_ctl::PowerAction) -> Result<(), String> { self.inner.power(action) }
        }
        let (mut s, hw) = sys();
        let now = Instant::now();
        let initial_b = hw.brightness().unwrap();
        let initial_v = hw.volume().unwrap();
        let read_done = Arc::new(Barrier::new(2));
        let resume_commit = Arc::new(Barrier::new(2));
        let bhw = Arc::new(BarrierHw {
            inner: hw.clone(),
            read_done: read_done.clone(),
            resume_commit: resume_commit.clone(),
        });
        let net = s.net.clone();
        let polled = s.polled.clone();
        let t = std::thread::spawn(move || poll_all(&*bhw, &net, &polled, false));
        // Wait until `poll_all` has captured the old brightness and volume values.
        read_done.wait();
        // Player steps brightness and volume while `poll_all` is still in flight.
        s.step_level(Row::Brightness, 1, Game::None, now);
        s.step_level(Row::Volume, 1, Game::None, now);
        let want_b = hw.brightness().unwrap();
        let want_v = hw.volume().unwrap();
        assert_ne!(want_b, initial_b);
        assert_ne!(want_v, initial_v);
        // Let the stale `poll_all` finish and apply its snapshot via `tick` after the 1.5s optimistic window expires.
        resume_commit.wait();
        t.join().unwrap();
        s.tick(&SHELF, now + Duration::from_secs(3));
        assert_eq!(s.brightness_now(now + Duration::from_secs(3)), Some(want_b), "stale poll must not clobber brightness");
        assert_eq!(s.volume_now(now + Duration::from_secs(3)), Some(want_v), "stale poll must not clobber volume");
    }

    #[test]
    fn quick_settings_navigation_sliders_and_toggles() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        // Brightness is first: Right raises it, Left lowers it.
        tap(&mut s, Button::Right, &SHELF, now);
        assert_eq!(hw.brightness(), Some(65));
        tap(&mut s, Button::Left, &SHELF, now);
        tap(&mut s, Button::Left, &SHELF, now);
        assert_eq!(hw.brightness(), Some(55));
        // Down to volume.
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Right, &SHELF, now);
        assert_eq!(hw.volume(), Some(50));
        // Night light sits right below Volume; Wi-Fi follows.
        let rows = s.rows();
        assert_eq!(rows[2], Row::NightLight, "{rows:?}");
        assert_eq!(rows[3], Row::Wifi, "{rows:?}");
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(hw.wifi(), Some(false));
        // B closes.
        tap(&mut s, Button::South, &SHELF, now);
        assert!(!s.is_open());
    }

    /// Quick settings left open started `pactl` every two seconds where there is no PipeWire: a shell script and its
    /// helpers, for the volume, the mute and the output. What a file or the device itself says is read there; what only a
    /// program can say (dArkOS, a Brick without its volume file) is asked when the page opens. PipeWire goes on being asked.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn quick_settings_left_open_start_no_sound_programs_without_pipewire() {
        let Ok(host) = std::env::var("POCKETUI_TEST_SOUND_HOST") else {
            return crate::testutil::on_sound_hosts("quick::tests::quick_settings_left_open_start_no_sound_programs_without_pipewire", &[]);
        };
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let started = || ["pactl.log", "pw-metadata.log"].map(|log| std::fs::read_to_string(dir.join(log)).unwrap().lines().count()).iter().sum::<usize>();
        if host == "brick" {
            std::fs::write(dir.join("root/usr/bin/brick-volume-profile"), "").unwrap();
        }
        let hw = Arc::new(crate::system_ctl::RealHw::with_root(dir.join("root")));
        let mut s = Sys::for_test(hw, dir.join("data"));
        let mut now = Instant::now();
        // The page opens, then stays open for five of its regular looks: programs started for each.
        let mut visit = |s: &mut Sys| {
            let before = started();
            s.open_quick(now);
            let opening = started() - before;
            assert_eq!((s.volume_now(now), s.view.muted), (Some(40), Some(false)), "{host}: the level shows at once");
            for _ in 0..5 {
                now += REFRESH_EVERY;
                let looks = s.view.seq;
                s.tick(&SHELF, now);
                // What the look found comes with the next turn.
                s.tick(&SHELF, now + Duration::from_millis(1));
                assert!(s.view.seq > looks, "{host}: the page looks again");
            }
            let sound = s.view.sound.clone().unwrap();
            assert!(if host == "baseos-bluetooth" { matches!(sound, Sound::Bluetooth(_)) } else { sound == Sound::Speaker }, "{host}: {sound:?}");
            assert_eq!((s.volume_now(now), s.view.muted), (Some(40), Some(false)), "{host}: and stays");
            s.close();
            (opening, started() - before - opening)
        };
        let seen = visit(&mut s);
        match host.as_str() {
            "pipewire" => assert_eq!(seen, (3, 15), "volume, mute and output at every look"),
            "darkos" => {
                assert_eq!(seen, (2, 0), "volume and mute once");
                assert_eq!(visit(&mut s), (2, 0), "and again when the page opens again");
            }
            "brick" => {
                assert_eq!(seen, (0, 0));
                std::fs::remove_file(dir.join("state/brick-volume-curve3")).unwrap();
                assert_eq!(visit(&mut s), (1, 0), "no volume file: asked once");
            }
            _ => assert_eq!(seen, (0, 0), "{host}"),
        }
        // Settings' Volume row looks as often while it shows.
        let before = started();
        now += Duration::from_secs(60);
        for _ in 0..5 {
            s.watch_levels(now);
            now += REFRESH_EVERY;
        }
        let once = if host == "darkos" { 2 } else { usize::from(host == "brick") };
        assert_eq!(started() - before, if host == "pipewire" { 15 } else { once }, "{host}: Settings");
    }

    /// The same where even the program has no answer (its sound server is down): an unknown volume was asked for every two
    /// seconds for as long as the page stayed open. Opening the page and a volume key ask again; PipeWire is asked on.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn quick_settings_left_open_dont_keep_asking_for_a_volume_nobody_knows() {
        let Ok(host) = std::env::var("POCKETUI_TEST_SOUND_HOST") else {
            return crate::testutil::on_sound_hosts("quick::tests::quick_settings_left_open_dont_keep_asking_for_a_volume_nobody_knows", &["pipewire", "darkos", "brick"]);
        };
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let asked = || std::fs::read_to_string(dir.join("pactl.log")).unwrap().lines().filter(|l| *l == "get-sink-volume").count();
        let pactl = dir.join("bin/pactl");
        let answers = std::fs::read_to_string(&pactl).unwrap();
        let no_answer = format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >>'{}'\nexit 1\n", dir.join("pactl.log").display());
        crate::testutil::write_executable(&pactl, &no_answer);
        if host == "brick" {
            std::fs::write(dir.join("root/usr/bin/brick-volume-profile"), "").unwrap();
            std::fs::remove_file(dir.join("state/brick-volume-curve3")).unwrap();
        }
        let piped = host == "pipewire";
        let hw = Arc::new(crate::system_ctl::RealHw::with_root(dir.join("root")));
        let mut s = Sys::for_test(hw, dir.join("data"));
        let mut now = Instant::now();
        // Opened, then five of the page's regular looks: how often the volume was asked for, at first and after.
        let mut visit = |s: &mut Sys| {
            let before = asked();
            s.open_quick(now);
            let opening = asked() - before;
            for _ in 0..5 {
                now += REFRESH_EVERY;
                let looks = s.view.seq;
                s.tick(&SHELF, now);
                s.tick(&SHELF, now + Duration::from_millis(1));
                assert!(s.view.seq > looks, "{host}: the page looks again");
            }
            assert_eq!(s.volume_now(now), None, "{host}: nobody knows");
            assert!(s.rows().contains(&Row::Volume), "{host}: the row stays");
            (opening, asked() - before - opening, now)
        };
        let (opening, after, _) = visit(&mut s);
        assert_eq!((opening, after), (1, if piped { 5 } else { 0 }), "{host}: asked on opening, then in five looks");
        s.close();
        let (opening, after, mut now) = visit(&mut s);
        assert_eq!((opening, after), (1, if piped { 5 } else { 0 }), "{host}: opened again");
        // The sound server is back: PipeWire's next look finds it, elsewhere a volume key does, with the page still open.
        crate::testutil::write_executable(&pactl, answers);
        if !piped {
            s.step_level(Row::Volume, 1, Game::None, now);
        }
        now += REFRESH_EVERY;
        s.tick(&SHELF, now);
        s.tick(&SHELF, now + Duration::from_millis(1));
        assert_eq!(s.volume_now(now), Some(40), "{host}: known again");
        // Settings' Volume row, with no answer again.
        crate::testutil::write_executable(&pactl, &no_answer);
        s.close();
        let before = asked();
        now += Duration::from_secs(60);
        for _ in 0..5 {
            s.watch_levels(now);
            now += REFRESH_EVERY;
        }
        assert_eq!(asked() - before, if piped { 5 } else { 1 }, "{host}: Settings");
    }

    /// Quick settings and Settings → Wi-Fi on one stand-in system: a switch on either shows on both, at once.
    #[test]
    fn quick_settings_and_the_wifi_page_show_the_same_state() {
        use crate::net_state::fake::{nets, FakeNet};
        use crate::net_state::{NetState, Radio};
        use crate::setup::{Only, Setup, SetupEvent};
        let fake = FakeNet::new(Radio::On);
        fake.script().scans = std::collections::VecDeque::from([Ok(nets("Home:78:WPA2:*\n"))]);
        let net = NetState::inline(fake.clone());
        let hw = Arc::new(MockHw::default().with_zoneinfo("/nonexistent"));
        let dir = TestDir::new("quick-both");
        let mut s = Sys::for_test(hw.clone(), dir.to_path_buf()).with_net(net.clone());
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut page = Setup::new(Arc::new(move |e| sink.lock().unwrap().push(e)), vec![("Dusk", "dark")], 0, dir.to_path_buf(), Vec::new(), hw)
            .with_net(net.clone())
            .only(Only::Wifi);
        let deliver = |page: &mut Setup| {
            for e in std::mem::take(&mut *events.lock().unwrap()) {
                if matches!(e, SetupEvent::Net) {
                    page.on_event(e);
                }
            }
        };
        deliver(&mut page);
        assert_eq!(s.view.wifi, Some(true));
        assert_eq!(page.wifi_status("").0, "Connected to Home · signal 78%");

        // Off in the quick settings: the page says it too, and offers to turn it on.
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        s.take_polled();
        assert_eq!(s.view.wifi, Some(false));
        deliver(&mut page);
        assert_eq!(page.wifi_status("").0, "Wi-Fi is off. Press A to turn it on.");

        // On in the page: the quick settings show it.
        page.press(Button::East);
        deliver(&mut page);
        s.take_polled();
        assert_eq!(s.view.wifi, Some(true));
        assert_eq!(page.wifi_status("").0, "Connected to Home · signal 78%");
        assert_eq!(fake.script().wanted, Some(true));
    }

    /// A Wi-Fi switch that did not work: the row keeps telling the truth and a calm line says what happened, once.
    #[test]
    fn a_wifi_switch_that_failed_keeps_the_row_truthful_and_says_so_once() {
        use crate::net_state::fake::FakeNet;
        use crate::net_state::{Cause, NetState, Radio};
        let fake = FakeNet::new(Radio::Off(Cause::Soft));
        fake.script().wanted = Some(false);
        fake.script().switch_result = Err("wifictl enable exited with 1".into());
        let (s, _hw) = sys();
        let mut s = s.with_net(NetState::inline(fake.clone()));
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        assert_eq!(s.view.wifi, Some(false));
        let ctx = &SHELF;
        let now = Instant::now();
        tap(&mut s, Button::Mode, ctx, now);
        tap(&mut s, Button::Down, ctx, now);
        tap(&mut s, Button::Down, ctx, now);
        tap(&mut s, Button::Down, ctx, now);
        tap(&mut s, Button::East, ctx, now);
        s.tick(ctx, now);
        assert_eq!(s.view.wifi, Some(false), "the switch is not lying about a radio that did not come up");
        assert!(!s.view.busy_wifi);
        assert_eq!(s.wifi_failed.as_ref().map(|n| n.line(false)), Some("Couldn't turn Wi-Fi on. Try again."), "the line under the rows says it");
        assert_eq!(fake.script().wanted, Some(false), "the wish was not stored");
        s.wifi_failed = None;
        s.tick(ctx, now);
        assert!(s.wifi_failed.is_none(), "said once");
        // The next try works; no old message comes back.
        fake.script().switch_result = Ok(());
        tap(&mut s, Button::East, ctx, now);
        s.tick(ctx, now);
        assert_eq!(s.view.wifi, Some(true));
        assert!(s.wifi_failed.is_none());
        assert_eq!(fake.script().wanted, Some(true));
    }

    /// The first press of the switch goes by a fresh read, not by the row: the boot hooks changed the radio since it was drawn.
    #[test]
    fn the_wifi_row_toggles_from_a_fresh_read_not_from_what_it_showed() {
        use crate::net_state::fake::FakeNet;
        use crate::net_state::{Cause, NetState, Radio};
        let fake = FakeNet::new(Radio::On);
        let (s, _hw) = sys();
        let mut s = s.with_net(NetState::inline(fake.clone()));
        poll_all(&*s.hw, &s.net, &s.polled, false);
        s.take_polled();
        assert_eq!(s.view.wifi, Some(true), "the row shows on ...");
        // The hooks block it behind everybody's back (the player's wish is off here: nothing switches it on by itself).
        fake.script().radio = Radio::Off(Cause::Soft);
        fake.script().wanted = Some(false);
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        s.take_polled();
        assert_eq!(s.view.wifi, Some(true), "... the radio really was off: the press turned it on");
        assert_eq!(fake.script().wanted, Some(true));
    }

    #[test]
    fn the_quick_panel_has_no_colour_temperature_or_contrast_row() {
        for backend in [Backend::Soft, Backend::Gamma(256)] {
            let (mut s, _hw) = sys();
            s.backend = backend;
            let rows = format!("{:?}", s.rows());
            assert!(!rows.contains("Warmth") && !rows.contains("Contrast"), "{backend:?}: {rows}");
            assert!(rows.contains("Brightness") && rows.contains("Volume") && rows.contains("Wifi"), "the other rows stay: {rows}");
        }
    }

    /// Quick settings stays compact: Game rumble lives in Settings › Controls and in the pause menu Options, not here.
    #[test]
    fn quick_settings_has_no_rumble_row() {
        let (mut s, _hw) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert!(Row::ALL.iter().all(|r| r.label() != "Rumble"), "{:?}", Row::ALL);
        assert!(s.rows().iter().all(|r| r.label() != "Rumble"), "{:?}", s.rows());
    }

    fn go_to(s: &mut Sys, row: Row, now: Instant) {
        let at = s.rows().iter().position(|r| *r == row).unwrap_or_else(|| panic!("{row:?} in {:?}", s.rows()));
        for _ in 0..at {
            tap(s, Button::Down, &SHELF, now);
        }
    }

    #[test]
    fn the_panel_has_eight_rows_and_power_opens_the_power_menu() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert_eq!(
            s.rows(),
            [Row::Brightness, Row::Volume, Row::NightLight, Row::Wifi, Row::Bluetooth, Row::Performance, Row::Fan, Row::Power]
        );
        go_to(&mut s, Row::Power, now);
        tap(&mut s, Button::East, &SHELF, now);
        assert!(s.power_menu_open(), "A on Power… opens the power menu");
        // B gives the panel back, on Power….
        tap(&mut s, Button::South, &SHELF, now);
        assert!(matches!(s.screen, Screen::Quick { sel: 7 }));
        assert!(hw.state().power_log.is_empty());
        // The power menu does what it does from the power key: Restart (second entry) at once.
        tap(&mut s, Button::East, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(hw.state().power_log, [PowerAction::Reboot]);
        assert!(!s.is_open() && s.message.is_some());
    }

    #[test]
    fn night_light_in_quick_settings_steps_through_modes_and_hands_over_change() {
        use crate::night_light::{Mode, Prefs as NightPrefs};
        let (mut s, _) = sys();
        let now = Instant::now();
        s.set_night_prefs(NightPrefs::default());
        tap(&mut s, Button::Mode, &SHELF, now);
        go_to(&mut s, Row::NightLight, now);
        let mark0 = s.ui_mark();
        // A steps Off → On → Scheduled → Off; Left steps back.
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(s.take_night_change().map(|p| p.mode), Some(Mode::On));
        assert_eq!(s.take_night_change(), None, "handed over once");
        assert_ne!(s.ui_mark(), mark0, "stepping Night light changes ui_mark for click feedback");
        tap(&mut s, Button::Right, &SHELF, now);
        assert_eq!(s.take_night_change().map(|p| p.mode), Some(Mode::Scheduled));
        tap(&mut s, Button::Left, &SHELF, now);
        assert_eq!(s.take_night_change().map(|p| p.mode), Some(Mode::On));
        tap(&mut s, Button::Left, &SHELF, now);
        assert_eq!(s.take_night_change().map(|p| p.mode), Some(Mode::Off));
    }

    /// RomM games: only while a RomM server is paired (the App says so), before Power…, never over a paused game; Left,
    /// Right and A switch Downloaded and All, handed over once each.
    #[test]
    fn the_romm_games_row_is_there_only_while_paired_and_switches_show_games() {
        use crate::romm_shelf::Games;
        let (mut s, _) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert!(!s.rows().contains(&Row::RommGames), "not paired: no RomM row {:?}", s.rows());
        s.set_romm_games(Some(Games::Downloaded));
        let rows = s.rows();
        let at = rows.iter().position(|r| *r == Row::RommGames).expect("paired: the RomM row");
        assert_eq!(rows.get(at + 1), Some(&Row::Power), "right before Power…: {rows:?}");
        go_to(&mut s, Row::RommGames, now);
        tap(&mut s, Button::Right, &SHELF, now);
        assert_eq!(s.take_romm_change(), Some(Games::All));
        assert_eq!(s.take_romm_change(), None, "handed over once");
        tap(&mut s, Button::Left, &SHELF, now);
        assert_eq!(s.take_romm_change(), Some(Games::Downloaded));
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(s.take_romm_change(), Some(Games::All));
        // The App takes it back (unpaired, Kids Mode): the row goes.
        s.set_romm_games(None);
        assert!(!s.rows().contains(&Row::RommGames));
        s.close();
        // Over a paused game: never (the shelf is read again when it changes).
        s.set_romm_games(Some(Games::All));
        let game = GameView { kind: crate::quick_profiles::Kind::PocketCore, own_performance: None, own_fan: None };
        s.open_quick_over_game(now, game);
        assert!(!s.rows().contains(&Row::RommGames), "{:?}", s.rows());
    }

    /// RomM is read after the panel opened, or unpaired under it: its rows come in over Power… and go again, and the selection
    /// stays on the row it was on, so A never changes RomM's Show games instead.
    #[test]
    fn romms_rows_that_come_late_leave_the_selection_on_its_row() {
        use crate::romm_shelf::Games;
        let (mut s, _) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        go_to(&mut s, Row::Power, now);
        let selected = |s: &Sys| match s.screen {
            Screen::Quick { sel } => s.rows()[sel],
            _ => panic!("the panel is open"),
        };
        assert!(s.set_romm_games(Some(Games::All)));
        assert_eq!(selected(&s), Row::Power, "RomM games came: {:?}", s.rows());
        assert!(s.set_romm_download(Some(("3 games · 24 MB".into(), false))));
        assert_eq!(selected(&s), Row::Power, "Download this shelf came: {:?}", s.rows());
        assert!(s.set_romm_download(None) && s.set_romm_games(None));
        assert_eq!(selected(&s), Row::Power, "both went: {:?}", s.rows());
    }

    #[test]
    fn the_romm_download_shelf_row_appears_when_offered_and_opens_sheet() {
        use crate::romm_shelf::Games;
        let (mut s, _) = sys();
        let now = Instant::now();
        s.set_romm_games(Some(Games::All));
        tap(&mut s, Button::Mode, &SHELF, now);
        assert!(!s.rows().contains(&Row::RommDownload), "no offer: row stays hidden");
        s.set_romm_download(Some(("3 games · 24 MB".into(), false)));
        let rows = s.rows();
        let at = rows.iter().position(|r| *r == Row::RommGames).unwrap();
        assert_eq!(rows.get(at + 1), Some(&Row::RommDownload), "right after RomM games: {rows:?}");
        go_to(&mut s, Row::RommDownload, now);
        let out = s.pad(&PadEvent::Button { source: 0, button: Button::East, pressed: true }, &SHELF, now);
        assert!(out.consumed && out.romm_download, "activating Download this shelf requests the sheet");
        assert!(!s.is_open(), "panel closes so the sheet opens cleanly");
        // Never shown over a paused game.
        let game = GameView { kind: crate::quick_profiles::Kind::PocketCore, own_performance: None, own_fan: None };
        s.open_quick_over_game(now, game);
        assert!(!s.rows().contains(&Row::RommDownload), "hidden over a paused game");
        s.close();
    }

    #[test]
    fn sleep_from_power_uses_the_sleep_handler_and_closes_the_panel() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        go_to(&mut s, Row::Power, now);
        tap(&mut s, Button::East, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(hw.state().power_log, [PowerAction::Sleep]);
        assert!(!s.is_open(), "the panel closes before the device sleeps");
    }

    #[test]
    fn performance_and_fan_change_in_memory_and_hand_the_change_over_once() {
        let (mut s, _) = sys();
        let now = Instant::now();
        s.set_profile_prefs(Prefs::default());
        tap(&mut s, Button::Mode, &SHELF, now);
        go_to(&mut s, Row::Performance, now);
        tap(&mut s, Button::Right, &SHELF, now);
        let p = s.take_profile_change().expect("a change");
        assert_eq!(p.games_performance, crate::power::Performance::Performance);
        assert_eq!(s.take_profile_change(), None, "once");
        tap(&mut s, Button::Right, &SHELF, now);
        assert_eq!(s.take_profile_change(), None, "Max is the end of the row");
        // A goes round.
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(s.take_profile_change().unwrap().games_performance, crate::power::Performance::Battery);
        // On the shelf the Fan row is the fan outside games.
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Left, &SHELF, now);
        let p = s.take_profile_change().unwrap();
        assert_eq!((p.outside_fan, p.games_fan), (crate::power::Fan::Quiet, crate::power::Fan::Quiet));
        assert!(s.toast.is_none());
    }

    #[test]
    fn over_a_game_with_its_own_choice_the_change_is_the_default_and_a_toast_says_so() {
        use crate::power::{Fan, Performance};
        use crate::quick_profiles::{Kind, Whose};
        let (mut s, _) = sys();
        let now = Instant::now();
        s.open_quick_over_game(
            now,
            GameView {
                kind: Kind::PocketCore,
                own_performance: Some((Performance::Performance, Whose::Game)),
                own_fan: None,
            },
        );
        assert!(s.quick_over_game());
        go_to(&mut s, Row::Performance, now);
        tap(&mut s, Button::Left, &SHELF, now);
        assert_eq!(s.take_profile_change().unwrap().games_performance, Performance::Battery);
        assert_eq!(s.toast.as_ref().map(|t| t.0.as_str()), Some("Default for games: Battery. This game keeps Max"));
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Right, &SHELF, now);
        let p = s.take_profile_change().unwrap();
        assert_eq!((p.games_fan, p.outside_fan), (Fan::Auto, Fan::Auto), "over a game the Fan row is Games: fan");
        // The power menu from here keeps the game behind it.
        s.open_power(now);
        assert!(s.quick_over_game());
        // HOME on the shelf afterwards: no game under the rows any more.
        s.close();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert_eq!(s.profile_game(), None);
    }

    #[test]
    fn without_a_fan_there_is_no_fan_row_and_without_cpufreq_performance_cannot_change() {
        let (mut s, _) = sys();
        let now = Instant::now();
        s.set_profile_caps(true, false);
        assert!(!s.rows().contains(&Row::Fan));
        assert_eq!(s.rows().len(), 7);
        s.set_profile_caps(false, true);
        tap(&mut s, Button::Mode, &SHELF, now);
        go_to(&mut s, Row::Performance, now);
        tap(&mut s, Button::Right, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(s.take_profile_change(), None);
        assert_eq!(s.profiles.value(Which::Performance), "Not available here");
    }

    #[test]
    fn opening_the_panel_reads_nothing_and_is_quick() {
        // Everything the new rows show is in memory: a thousand opens and row lists stay far below a frame.
        let (mut s, _) = sys();
        let now = Instant::now();
        let t = crate::testutil::clock::CpuInstant::now();
        for _ in 0..1000 {
            s.open_quick(now);
            let rows = s.rows();
            for w in [Which::Performance, Which::Fan] {
                std::hint::black_box((s.profiles.value(w), s.profiles.note(w), s.profiles.desc(w), rows.len()));
            }
            s.close();
        }
        let each = t.elapsed() / 1000;
        println!("quick settings: open + rows {each:?}");
        assert!(each < Duration::from_millis(2), "{each:?} per open");
    }

    #[test]
    fn time_zone_pick_by_region_and_by_search() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        s.open_time(now);
        // The worker's looks (inline here) are in once the panel takes them.
        assert!(s.zone_list().is_empty() && s.view.timezone.is_none(), "nothing read by the page itself");
        assert!(s.take_polled());
        assert!(s.zone_list().iter().any(|z| z == "Europe/Vienna"));
        // Time zone > regions: the current region (America) is preselected.
        tap(&mut s, Button::East, &SHELF, now);
        let regions = timezone::regions(s.zone_list());
        match &s.screen {
            Screen::Time(TimePage::Regions { sel }) => assert_eq!(regions[sel - 1], "America"),
            _ => panic!("regions page"),
        }
        // Search: type "vien" with the keyboard (first row of letters is the number row; use text directly).
        let Screen::Time(page) = &mut s.screen else { unreachable!() };
        *page = TimePage::Regions { sel: 0 };
        tap(&mut s, Button::East, &SHELF, now);
        let Screen::Time(TimePage::Search(kb)) = &mut s.screen else {
            panic!("keyboard")
        };
        kb.text = "vien".into();
        tap(&mut s, Button::Start, &SHELF, now);
        match &s.screen {
            Screen::Time(TimePage::Zones { zones, heading, .. }) => {
                assert_eq!(zones, &["Europe/Vienna"]);
                assert_eq!(heading, "Search: vien");
            }
            _ => panic!("results"),
        }
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(hw.timezone().as_deref(), Some("Europe/Vienna"));
        assert!(matches!(s.screen, Screen::Time(TimePage::Summary { .. })));
        assert!(s.toast.as_ref().unwrap().0.contains("Vienna"));
        // B on the summary leaves the page.
        tap(&mut s, Button::South, &SHELF, now);
        assert!(!s.is_open());
    }

    /// B on a region's cities goes back to that region's row, not to the first region: the navigation explorer found "Africa"
    /// selected after Europe's cities once it walked Date and time (2026-11-08; before, `@where` named the page after
    /// the Settings list under it, and the explorer never went in).
    #[test]
    fn b_on_a_regions_cities_goes_back_to_that_region() {
        let (mut s, _hw) = sys();
        let now = Instant::now();
        s.open_time(now);
        assert!(s.take_polled());
        tap(&mut s, Button::East, &SHELF, now);
        let regions = timezone::regions(s.zone_list());
        assert!(regions.len() > 2, "{regions:?}");
        for (i, region) in regions.iter().enumerate() {
            let Screen::Time(page) = &mut s.screen else { panic!("the time page") };
            *page = TimePage::Regions { sel: i + 1 };
            tap(&mut s, Button::East, &SHELF, now);
            assert!(matches!(&s.screen, Screen::Time(TimePage::Zones { heading, .. }) if heading == region), "{region}'s cities");
            tap(&mut s, Button::South, &SHELF, now);
            match &s.screen {
                Screen::Time(TimePage::Regions { sel }) => assert_eq!(regions[sel - 1], *region, "B from {region}'s cities"),
                _ => panic!("back on the regions"),
            }
        }
    }

    #[test]
    fn sync_now_asks_the_time_service_and_reports() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        hw.state(); // mock starts synced
        s.open_time(now);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::East, &SHELF, now);
        s.tick(&SHELF, now);
        assert_eq!(s.view.ntp, Some(NtpState::Synced));
        assert!(!s.view.busy_sync);
    }

    #[cfg(feature = "brick")]
    #[test]
    fn brick_slider_mute_keeps_the_level_and_keys_show_muted() {
        let (mut s, hw) = sys();
        s.brick_slider = true;
        let now = Instant::now();
        s.levels.volume = Some((45, now));
        // The user slides to mute after the last UI poll; cached view still says unmuted.
        hw.with(|state| state.muted = true);
        for button in [Button::VolUp, Button::VolDown] {
            key(&mut s, button, true, &SHELF, now);
            s.tick(&SHELF, now);
            assert_eq!(s.osd.as_ref().unwrap().data.value, "Muted");
            assert_eq!(hw.volume(), Some(45));
            assert_eq!(s.levels.volume.unwrap().0, 45);
            key(&mut s, button, false, &SHELF, now);
        }
        // Cached muted state must not swallow the first key after the physical slider is released.
        hw.with(|state| state.muted = false);
        key(&mut s, Button::VolUp, true, &SHELF, now);
        s.tick(&SHELF, now);
        assert_eq!(hw.volume(), Some(50));
        assert_eq!(s.osd.as_ref().unwrap().data.value, "50%");
    }

    #[test]
    fn h700_held_volume_changes_sound_without_redrawing_the_hidden_shelf_or_osd() {
        let (mut s, hw) = sys();
        s.quiet_game_osd = true;
        let lines = record_game_osd(&mut s, true);
        s.set_rocknix_keys(false);
        let now = Instant::now();
        hw.set_volume(50);
        s.levels.volume = Some((50, now));
        key(&mut s, Button::VolUp, true, &POCKET_CORE, now);
        assert!(!s.animating_on_screen(now));
        assert!(!s.tick(&POCKET_CORE, now + REPEAT_DELAY));
        assert!(hw.volume().unwrap() > 50, "volume still works over the game");
        let bar = sent(&lines);
        assert!(!bar.is_empty() && bar.iter().all(|l| l.starts_with("osd Volume|")), "the game's own bar shows it: {bar:?}");
        assert!(s.osd.is_none(), "nothing for the hidden shelf");
        assert!(s.next_wake().is_some(), "held-key work retains a timer, without animation frames");
        s.show(Data::percent("Volume", 60), &SHELF, now);
        assert!(s.osd.is_some(), "the shelf retains volume feedback");
    }

    /// The bar painters `volume_feed` was handed (the H700 volume worker's side), for the test to feed levels into.
    fn record_volume_feed(s: &mut Sys, running: bool) -> Arc<Mutex<Vec<Box<dyn Fn(u8) + Send>>>> {
        let fed = Arc::new(Mutex::new(Vec::new()));
        let f = fed.clone();
        s.volume_feed = Arc::new(move |show| {
            if running {
                f.lock().unwrap().push(show);
            }
            running
        });
        fed
    }

    /// A tester on an RG40XX V: "while a game is running the volume/brightness adjustment bar theme is inconsistent".
    /// Over a pocket-core game on H700 the volume came as ROCKNIX's black text box, the brightness as pocket-ui's bar.
    /// Both go to the game's own bar now, the volume level read by the volume worker (no OSD poll loop of ours).
    #[test]
    fn h700_volume_and_brightness_over_a_pocket_core_game_show_the_same_bar() {
        let (mut s, hw) = sys();
        s.quiet_game_osd = true;
        s.set_rocknix_keys(true);
        let lines = record_game_osd(&mut s, true);
        let fed = record_volume_feed(&mut s, true);
        let now = Instant::now();
        key(&mut s, Button::VolUp, true, &POCKET_CORE, now);
        assert!(s.observe.is_none(), "no poll loop of ours behind the game");
        assert!(!s.animating_on_screen(now));
        // The worker reads 45 % after the key, then 50 % once ROCKNIX's `volume` is done.
        for pct in [45, 50] {
            (fed.lock().unwrap()[0])(pct);
        }
        key(&mut s, Button::VolUp, false, &POCKET_CORE, now);
        let volume = sent(&lines);
        assert_eq!(volume, ["osd Volume|45%|0.450|0", "osd Volume|50%|0.500|0"]);
        // HOME + Vol: ROCKNIX's brightness, into the same bar.
        let t1 = now + Duration::from_secs(3);
        key(&mut s, Button::Mode, true, &POCKET_CORE, t1);
        hw.set_brightness(30);
        key(&mut s, Button::VolDown, true, &POCKET_CORE, t1);
        s.tick(&POCKET_CORE, t1 + Duration::from_millis(5));
        let brightness = sent(&lines);
        assert_eq!(brightness, ["osd Brightness|30%|0.300|0"]);
        // One painter for both: the same pill, the same size and place over the game, in every style.
        let mut text = crate::text::Text::new();
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for view in [(640, 480), (1024, 768), (1280, 720)] {
                let piece = |text: &mut crate::text::Text, line: &str| {
                    let (w, h, _) = crate::overlay::piece_raster(text, 3, line.strip_prefix("osd ").unwrap(), view.0).unwrap();
                    (w, h, crate::overlay::piece_at(3, (w, h), view))
                };
                assert_eq!(piece(&mut text, &volume[1]), piece(&mut text, &brightness[0]), "{style:?} {view:?}");
            }
        }
    }

    #[test]
    fn h700_volume_keys_without_the_volume_worker_still_show_the_bar_over_a_pocket_core_game() {
        let (mut s, hw) = sys();
        s.quiet_game_osd = true;
        s.set_rocknix_keys(true);
        let lines = record_game_osd(&mut s, true);
        record_volume_feed(&mut s, false);
        hw.set_volume(40);
        let now = Instant::now();
        key(&mut s, Button::VolDown, true, &POCKET_CORE, now);
        s.tick(&POCKET_CORE, now + Duration::from_millis(5));
        assert_eq!(sent(&lines), ["osd Volume|40%|0.400|0"], "read as on every other device");
    }

    #[test]
    fn h700_volume_keys_over_a_standalone_game_leave_the_display_to_rocknix() {
        let (mut s, _) = sys();
        s.quiet_game_osd = true;
        s.set_rocknix_keys(true);
        let lines = record_game_osd(&mut s, true);
        let fed = record_volume_feed(&mut s, true);
        let other = Ctx { shelf: false, game: Game::Other };
        let now = Instant::now();
        key(&mut s, Button::VolUp, true, &other, now);
        assert!(s.observe.is_none() && !s.animating_on_screen(now));
        assert!(fed.lock().unwrap().is_empty() && sent(&lines).is_empty(), "ROCKNIX's box shows it (`mako_osd`)");
    }

    #[test]
    fn game_osd_goes_to_pocket_core_not_to_the_shelf() {
        let (mut s, _) = sys();
        let now = Instant::now();
        let game = Ctx {
            shelf: false,
            game: Game::PocketCore,
        };
        key(&mut s, Button::Start, true, &game, now);
        tap(&mut s, Button::VolUp, &game, now);
        assert!(s.osd.is_none(), "the shelf is not on screen");
        let other = Ctx {
            shelf: false,
            game: Game::Other,
        };
        tap(&mut s, Button::VolUp, &other, now);
        assert!(s.osd.is_none());
    }

    /// The OSD lines sent to pocket-core; `taken`: whether a pocket-core reads its FIFO.
    fn record_game_osd(s: &mut Sys, taken: bool) -> Arc<Mutex<Vec<String>>> {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l = lines.clone();
        s.set_game_osd(move |line| {
            l.lock().unwrap().push(line.to_string());
            taken
        });
        lines
    }

    fn sent(lines: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        std::mem::take(&mut *lines.lock().unwrap())
    }

    const POCKET_CORE: Ctx = Ctx { shelf: false, game: Game::PocketCore };

    #[test]
    fn every_level_key_in_a_pocket_core_game_sends_its_osd_to_the_game() {
        // As on the device: input_sense handles plain Vol and HOME + Vol, we do START and SELECT + Vol.
        let (mut s, hw) = sys();
        s.set_rocknix_keys(true);
        let lines = record_game_osd(&mut s, true);
        let t0 = Instant::now();
        // START + Vol-: brightness, a step at once and more while held, each one shown over the game.
        key(&mut s, Button::Start, true, &POCKET_CORE, t0);
        key(&mut s, Button::VolDown, true, &POCKET_CORE, t0);
        s.tick(&POCKET_CORE, t0 + Duration::from_millis(330));
        key(&mut s, Button::VolDown, false, &POCKET_CORE, t0 + Duration::from_millis(340));
        key(&mut s, Button::Start, false, &POCKET_CORE, t0 + Duration::from_millis(350));
        assert_eq!(hw.brightness(), Some(50));
        assert_eq!(sent(&lines), ["osd Brightness|55%|0.550|0", "osd Brightness|50%|0.500|0"]);
        // SELECT + Vol+: colour temperature.
        key(&mut s, Button::Select, true, &POCKET_CORE, t0);
        tap(&mut s, Button::VolUp, &POCKET_CORE, t0);
        key(&mut s, Button::Select, false, &POCKET_CORE, t0);
        assert_eq!(sent(&lines), [format!("osd {}", s.warmth_data().to_wire())]);
        // Vol alone: input_sense changes the volume, we show what it did.
        let t1 = t0 + Duration::from_secs(5);
        hw.set_volume(40);
        key(&mut s, Button::VolDown, true, &POCKET_CORE, t1);
        s.tick(&POCKET_CORE, t1 + Duration::from_millis(5));
        assert_eq!(sent(&lines), ["osd Volume|40%|0.400|0"]);
        // HOME + Vol: ROCKNIX's brightness, shown too.
        key(&mut s, Button::VolDown, false, &POCKET_CORE, t1);
        key(&mut s, Button::Mode, true, &POCKET_CORE, t1);
        hw.set_brightness(30);
        key(&mut s, Button::VolDown, true, &POCKET_CORE, t1 + Duration::from_secs(2));
        s.tick(&POCKET_CORE, t1 + Duration::from_millis(2005));
        assert_eq!(sent(&lines), ["osd Brightness|30%|0.300|0"]);
        assert!(s.osd.is_none(), "the shelf's own pill would sit behind the game");
    }

    #[test]
    fn a_pocket_core_pocket_ui_does_not_know_of_still_gets_the_osd() {
        // pocket-ui restarted under a running game (or the game was started over SSH): no game known, but a
        // pocket-core reads its FIFO. Its window covers the shelf, so the OSD has to go there as well.
        let (mut s, hw) = sys();
        let lines = record_game_osd(&mut s, true);
        let now = Instant::now();
        key(&mut s, Button::Start, true, &SHELF, now);
        tap(&mut s, Button::VolDown, &SHELF, now);
        assert_eq!(hw.brightness(), Some(55));
        assert_eq!(sent(&lines), ["osd Brightness|55%|0.550|0"]);
        assert!(s.osd.is_some(), "and on the shelf, when that is what is on screen");
    }

    #[test]
    fn retroarch_and_the_standalone_emulators_get_no_osd_line() {
        let (mut s, _) = sys();
        let lines = record_game_osd(&mut s, true);
        let other = Ctx { shelf: false, game: Game::Other };
        key(&mut s, Button::Start, true, &other, Instant::now());
        tap(&mut s, Button::VolUp, &other, Instant::now());
        assert!(sent(&lines).is_empty() && s.osd.is_none());
    }

    /// Opened before the background had looked, the panel ran `pactl` (volume), `systemctl`
    /// (Bluetooth) and read rfkill (Wi-Fi) on the UI thread. Opening, painting every row, the power menu, stepping a
    /// level and switching a radio never look at the system on the UI thread, before the first look or after it.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_panel_never_looks_at_the_system_on_the_ui_thread() {
        let spy = Arc::new(Spy::new(MockHw::default()));
        let dir = TestDir::new("quick-spy");
        // A real worker thread (not `for_test`'s inline jobs), as in the app.
        let mut s = Sys::new(spy.clone(), dir.to_path_buf(), true);
        s.rocknix_keys = false;
        let mut text = crate::text::Text::builtin();
        let mut px = vec![0u32; 1280 * 960];
        let mut paint = |s: &mut Sys| {
            let mut c = crate::gfx::Canvas::new(&mut px, 1280, 960);
            s.paint(&mut c, &mut text, false);
        };
        let t0 = Instant::now();
        // Before the first look: every row, with "…".
        s.open_quick(t0);
        assert_eq!(s.rows()[..5], [Row::Brightness, Row::Volume, Row::NightLight, Row::Wifi, Row::Bluetooth]);
        for sel in 0..s.rows().len() {
            s.screen = Screen::Quick { sel };
            paint(&mut s);
        }
        // A step and a switch before anything is known: the worker reads, steps and answers.
        s.screen = Screen::Quick { sel: 1 };
        key(&mut s, Button::Right, true, &SHELF, t0);
        key(&mut s, Button::Right, false, &SHELF, t0);
        // The first look comes in (the worker answers within moments).
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while s.polled.lock().unwrap().seq < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.tick(&SHELF, t0 + Duration::from_millis(10));
        assert!(s.view.volume.is_some() && s.view.wifi.is_some(), "the look is in: {:?}", s.view);
        for sel in 0..s.rows().len() {
            s.screen = Screen::Quick { sel };
            paint(&mut s);
            key(&mut s, Button::Left, true, &SHELF, t0);
            key(&mut s, Button::Left, false, &SHELF, t0);
        }
        s.open_power(t0);
        paint(&mut s);
        s.close();
        // The look at the start, when the panel was never opened.
        let mut fresh = Sys::new(spy.clone(), dir.to_path_buf(), true);
        fresh.tick(&SHELF, Instant::now() + WARM_AFTER);
        fresh.open_quick(Instant::now());
        paint(&mut fresh);
        assert_eq!(*spy.on_ui.lock().unwrap(), Vec::<&str>::new(), "looked at the system on the UI thread");
    }

    /// Settings > System > Advanced > Time listed the zoneinfo tree when it opened, read the zone from
    /// /etc/localtime in every painted frame and in every key press, and read a zone file per listed city on the first
    /// frame of a list. Now the page opens with "…", and the worker reads; this walks every page of it with a spy that
    /// records each look made on the test's thread, before and after the answers are in.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_time_page_never_looks_at_the_system_on_the_ui_thread() {
        let spy = Arc::new(Spy::new(MockHw::default().with_zoneinfo("/nonexistent")));
        let dir = TestDir::new("time-spy");
        // A real worker thread, as in the app.
        let mut s = Sys::new(spy.clone(), dir.to_path_buf(), true);
        s.rocknix_keys = false;
        let mut text = crate::text::Text::builtin();
        let mut px = vec![0u32; 1280 * 960];
        let mut paint = |s: &mut Sys| {
            let mut c = crate::gfx::Canvas::new(&mut px, 1280, 960);
            s.paint(&mut c, &mut text, false);
        };
        let wait = |s: &mut Sys, what: &str, ready: &dyn Fn(&Sys) -> bool| {
            let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
            while !ready(s) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
                s.tick(&SHELF, Instant::now());
            }
            assert!(ready(s), "the worker never answered: {what}");
        };
        let now = Instant::now();
        // Opened before the worker answered: the summary says "…", Time zone > regions has Search… and a line.
        s.open_time(now);
        assert!(s.view.timezone.is_none() && s.view.zone_offset.is_none() && s.view.zones.is_none(), "nothing read yet");
        paint(&mut s);
        tap(&mut s, Button::East, &SHELF, now);
        assert!(matches!(s.screen, Screen::Time(TimePage::Regions { .. })), "A opens the regions at once");
        paint(&mut s);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::South, &SHELF, now);
        // The answers come in.
        wait(&mut s, "zone, offset and list", &|s| s.view.timezone.is_some() && s.view.zone_offset.is_some() && s.view.zones.is_some());
        assert_eq!(s.view.timezone, Some(Some("America/New_York".to_string())));
        paint(&mut s);
        // Regions, a region's cities (their offsets come from the worker too), B back, the search.
        tap(&mut s, Button::East, &SHELF, now);
        paint(&mut s);
        for _ in 0..3 {
            tap(&mut s, Button::Down, &SHELF, now);
            paint(&mut s);
        }
        tap(&mut s, Button::East, &SHELF, now);
        let Screen::Time(TimePage::Zones { zones, .. }) = &s.screen else { panic!("a region's cities") };
        let first = zones[0].clone();
        paint(&mut s);
        wait(&mut s, "the cities' offsets", &|s| s.offset(&first).is_some());
        paint(&mut s);
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::South, &SHELF, now);
        tap(&mut s, Button::South, &SHELF, now);
        let Screen::Time(page) = &mut s.screen else { panic!("the summary") };
        *page = TimePage::Regions { sel: 0 };
        tap(&mut s, Button::East, &SHELF, now);
        let Screen::Time(TimePage::Search(kb)) = &mut s.screen else { panic!("keyboard") };
        kb.text = "vien".into();
        paint(&mut s);
        tap(&mut s, Button::Start, &SHELF, now);
        paint(&mut s);
        // Choosing the city writes the zone (a switch, not a look) and the summary knows it at once.
        tap(&mut s, Button::East, &SHELF, now);
        assert_eq!(s.view.timezone, Some(Some("Europe/Vienna".to_string())));
        paint(&mut s);
        // The look every 2 s while the page is open.
        s.refresh(now);
        wait(&mut s, "a second look", &|s| s.view.seq >= 3);
        paint(&mut s);
        assert_eq!(*spy.on_ui.lock().unwrap(), Vec::<&str>::new(), "looked at the system on the UI thread");
    }

    /// A Vol step before the level was known: the worker steps from the real level, the OSD follows on the next tick.
    #[test]
    fn a_step_before_the_first_look_starts_from_the_real_level() {
        let hw = Arc::new(MockHw::default().with_zoneinfo("/nonexistent"));
        hw.set_volume(80);
        let dir = TestDir::new("quick-cold");
        let mut s = Sys::for_test(hw.clone(), dir.to_path_buf());
        let now = Instant::now();
        tap(&mut s, Button::VolUp, &SHELF, now);
        assert_eq!(hw.volume(), Some(85), "stepped from 80, not from a guess");
        assert!(s.osd.is_none() && s.animating(now), "the OSD waits for the answer");
        s.tick(&SHELF, now + Duration::from_millis(5));
        assert_eq!(s.osd.as_ref().map(|o| o.data.clone()), Some(Data::percent("Volume", 85)));
    }

    fn power_choices(s: &Sys) -> Vec<Choice> {
        match &s.screen {
            Screen::Power(m) => m.choices.clone(),
            _ => panic!("the power menu is not open"),
        }
    }

    #[test]
    fn the_power_menu_offers_the_boot_menu_only_where_the_device_can_do_it() {
        let (mut s, _) = sys();
        s.open_power(Instant::now());
        assert!(s.power_menu_open() && s.is_open());
        assert_eq!(power_choices(&s), [Choice::Sleep, Choice::Restart, Choice::PowerOff, Choice::RestartUi, Choice::BootMenu]);

        let hw = Arc::new(MockHw::new(crate::system_ctl::MockState {
            boot_menu: false,
            ..Default::default()
        }));
        let dir = TestDir::new("quick-nb");
        let mut s = Sys::for_test(hw, dir.to_path_buf());
        s.scratch = Some(dir);
        s.open_power(Instant::now());
        assert_eq!(power_choices(&s), [Choice::Sleep, Choice::Restart, Choice::PowerOff, Choice::RestartUi]);
    }

    /// R36S hand test 20.11.2026 #15c: in Clean the selected entry had two marks, a bar over the row and a pill around its
    /// name on it. Now one mark, over the whole row, as on Settings; every entry, on the canvases it is painted on (640x480
    /// panels are laid out at 1280x960 and halved, `scaled_layout`; the Brick's 1024x768 natively).
    #[test]
    fn the_power_menu_marks_the_selected_entry_once() {
        let _style = crate::font_style::for_this_thread(crate::font_style::FontStyle::Barlow, Default::default());
        let pill = crate::palette::DARK.select;
        for (w, h) in [(1280, 960), (1024, 768), (1920, 1080)] {
            let (mut s, _) = sys();
            s.open_power(Instant::now());
            let n = power_choices(&s).len();
            for sel in 0..n {
                if let Screen::Power(m) = &mut s.screen {
                    m.sel = sel;
                }
                let mut text = crate::text::Text::builtin();
                let mut px = vec![0u32; (w * h) as usize];
                let mut c = crate::gfx::Canvas::new(&mut px, w, h);
                crate::palette::scoped(0, || s.paint(&mut c, &mut text, false));
                drop(c);
                let band = px.iter().filter(|p| **p & 0xffffff == crate::palette::DARK.band).count();
                assert_eq!(band, 0, "{w}x{h} entry {sel}: a second mark (the bar under the name pill)");
                // The panel is at least 960 wide (or the screen less its margins): the row's mark is nearly that, a
                // pill around the name alone was under half of it.
                let xs: Vec<u32> = (0..w * h).filter(|i| px[*i as usize] & 0xffffff == pill).map(|i| i % w).collect();
                let span = xs.iter().max().unwrap_or(&0) - xs.iter().min().unwrap_or(&0);
                assert!(span >= 900, "{w}x{h} entry {sel}: the mark spans the row ({span} px wide)");
            }
        }
    }

    #[test]
    fn the_menu_knows_whether_a_game_is_under_it_and_shows_the_battery_even_without_one() {
        let (mut s, _) = sys();
        s.open_power_in(Instant::now(), true);
        let m = s.power_menu().unwrap();
        assert!(m.ctx.game, "the lines say the game is saved first");
        assert!(!m.battery.time.is_empty(), "something to read at the top, a battery or not");
        let (mut s, _) = sys();
        s.open_power(Instant::now());
        assert!(!s.power_menu().unwrap().ctx.game);
    }

    #[test]
    fn back_to_es_from_power_menu_requests_return_without_a_power_command() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        s.open_power(now);
        if let Screen::Power(m) = &mut s.screen { m.choices = vec![Choice::BackToEs]; }
        let out = key(&mut s, Button::East, true, &SHELF, now);
        assert!(out.leave);
        assert!(!s.power_menu_open());
        assert!(hw.state().power_log.is_empty());
    }

    #[test]
    fn each_power_menu_entry_runs_its_own_system_action_and_closes_the_menu() {
        let expected = [
            (Choice::Sleep, PowerAction::Sleep),
            (Choice::Restart, PowerAction::Reboot),
            (Choice::PowerOff, PowerAction::PowerOff),
            (Choice::RestartUi, PowerAction::RestartUi),
            (Choice::BootMenu, PowerAction::RebootBootloader),
        ];
        for (row, (choice, action)) in expected.into_iter().enumerate() {
            let (mut s, hw) = sys();
            let now = Instant::now();
            s.open_power(now);
            for _ in 0..row {
                tap(&mut s, Button::Down, &SHELF, now);
            }
            assert_eq!(power_choices(&s)[row], choice);
            tap(&mut s, Button::East, &SHELF, now);
            assert_eq!(hw.state().power_log, [action], "{choice:?}");
            assert!(!s.is_open(), "{choice:?}: the menu closes");
        }
    }

    #[test]
    fn b_and_a_second_power_press_close_the_power_menu_and_do_nothing_else() {
        for closer in [Button::South, Button::Power] {
            let (mut s, hw) = sys();
            let now = Instant::now();
            s.open_power(now);
            tap(&mut s, Button::Down, &SHELF, now);
            let out = tap(&mut s, closer, &SHELF, now);
            assert!(!s.is_open(), "{closer:?}");
            assert!(hw.state().power_log.is_empty(), "{closer:?}");
            let press = key(&mut s, closer, true, &SHELF, now);
            assert!(!press.power_cancelled, "{closer:?}: closed already");
            let _ = out;
        }
        let (mut s, _) = sys();
        s.open_power(Instant::now());
        assert!(key(&mut s, Button::South, true, &SHELF, Instant::now()).power_cancelled, "main puts the game back");
    }

    /// RG556 29.11.2026: the D-pad gave nothing (InputPlumber behind a hung PMIC) and the power menu could not be left
    /// for Restart. The power key alone now reaches every entry: Next steps (wrapping), held arms, letting go runs it.
    #[test]
    fn the_power_key_alone_reaches_and_runs_every_entry() {
        use crate::powerkey::MenuKey;
        let n = 5;
        for row in 0..n {
            let (mut s, hw) = sys();
            let now = Instant::now();
            s.open_power(now);
            for _ in 0..row {
                assert!(s.power_key(MenuKey::Next, now).consumed);
            }
            let choice = power_choices(&s)[row];
            s.power_key(MenuKey::Held, now);
            assert!(matches!(&s.screen, Screen::Power(m) if m.armed && m.sel == row), "{choice:?}: armed, still selected");
            assert!(hw.state().power_log.is_empty(), "{choice:?}: holding alone runs nothing");
            s.power_key(MenuKey::Run, now);
            assert_eq!(hw.state().power_log, [choice.action().unwrap()], "{choice:?}");
            assert!(!s.is_open(), "{choice:?}: the menu closes");
        }
        // Next wraps from the last entry to the first.
        let (mut s, _) = sys();
        s.open_power(Instant::now());
        for _ in 0..n {
            s.power_key(MenuKey::Next, Instant::now());
        }
        assert!(matches!(&s.screen, Screen::Power(m) if m.sel == 0));
        // dArkOS's Back to EmulationStation is reported as A reports it.
        let (mut s, hw) = sys();
        s.open_power(Instant::now());
        if let Screen::Power(m) = &mut s.screen { m.choices = vec![Choice::BackToEs]; }
        s.power_key(MenuKey::Held, Instant::now());
        assert!(s.power_key(MenuKey::Run, Instant::now()).leave);
        assert!(hw.state().power_log.is_empty());
        // No menu open: nothing at all.
        let (mut s, hw) = sys();
        assert!(!s.power_key(MenuKey::Run, Instant::now()).consumed);
        assert!(hw.state().power_log.is_empty());
    }

    /// The pad still works alongside: a D-pad move takes the held key's "let go to confirm" back, and letting go then
    /// runs nothing (it powered off the entry the pad moved to). Only an armed menu runs.
    #[test]
    fn a_pad_move_disarms_the_held_power_key() {
        use crate::powerkey::MenuKey;
        let (mut s, hw) = sys();
        let now = Instant::now();
        s.open_power(now);
        s.power_key(MenuKey::Held, now);
        tap(&mut s, Button::Down, &SHELF, now);
        assert!(matches!(&s.screen, Screen::Power(m) if !m.armed && m.sel == 1));
        s.power_key(MenuKey::Run, now);
        assert!(s.power_menu_open() && hw.state().power_log.is_empty(), "not armed: nothing runs");
        // A Run that reaches a menu which never armed (the hold began in a menu that closed) runs nothing either.
        let (mut s, hw) = sys();
        s.open_power(now);
        s.power_key(MenuKey::Run, now);
        assert!(s.power_menu_open() && hw.state().power_log.is_empty());
        // Held long enough but let go before the prompt could show (a busy moment): the selected entry runs.
        let (mut s2, hw2) = sys();
        s2.open_power(now);
        s2.power_key(MenuKey::Next, now);
        s2.power_key(MenuKey::RunLate, now);
        assert_eq!(hw2.state().power_log, [PowerAction::Reboot]);
        // A sleep takes "Let go to confirm" back.
        s.power_key(MenuKey::Held, now);
        s.disarm_power();
        assert!(matches!(&s.screen, Screen::Power(m) if !m.armed));
    }

    #[test]
    fn the_selection_wraps_and_other_buttons_stay_out_of_the_games_way() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        s.open_power(now);
        tap(&mut s, Button::Up, &SHELF, now);
        assert!(matches!(&s.screen, Screen::Power(m) if m.sel == 4), "Up from the first entry wraps to the last");
        tap(&mut s, Button::Down, &SHELF, now);
        assert!(matches!(&s.screen, Screen::Power(m) if m.sel == 0));
        for b in [Button::West, Button::North, Button::Start, Button::Select, Button::L1] {
            assert!(key(&mut s, b, true, &SHELF, now).consumed, "{b:?} belongs to the menu");
        }
        assert!(s.power_menu_open());
        assert!(hw.state().power_log.is_empty());
    }

    #[test]
    fn the_power_menu_comes_up_over_the_quick_settings_and_gives_them_back() {
        let (mut s, _) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert!(s.quick_open());
        s.open_power(now);
        assert!(!s.quick_open() && s.power_menu_open());
        tap(&mut s, Button::South, &SHELF, now);
        assert!(s.quick_open(), "B closes only the power menu");
    }

    #[test]
    fn releases_pass_through_but_presses_inside_a_screen_do_not() {
        let (mut s, _) = sys();
        let now = Instant::now();
        tap(&mut s, Button::Mode, &SHELF, now);
        assert!(key(&mut s, Button::Down, true, &SHELF, now).consumed);
        assert!(
            !key(&mut s, Button::Down, false, &SHELF, now).consumed,
            "main must see the release of a key it saw go down"
        );
    }

    // ---- Date and time, set by hand (manual_time) ----------------------------------------------------------------

    /// 3 March 2000: the clock of a Pocket whose RTC lost its power.
    const DEAD_RTC: i64 = 952_077_300;

    /// A Pocket with no Wi-Fi and no time server (the first start offline), its clock as `clock`, UTC as its zone, and
    /// what setting the clock answers.
    fn offline(clock: i64, answer: Result<ClockSet, String>) -> (Sys, Arc<MockHw>) {
        let state = crate::system_ctl::MockState { wifi: false, wifi_wanted: false, ntp: NtpState::Waiting, clock_answer: answer, ..Default::default() };
        let hw = Arc::new(MockHw::new(state).with_zoneinfo("/nonexistent"));
        let dir = TestDir::new("quick-clock");
        let mut s = Sys::for_test(hw.clone(), dir.to_path_buf());
        s.scratch = Some(dir);
        s.offset_at = |_| 0;
        s.clock_fake = Some(clock);
        s.open_time(Instant::now());
        s.tick(&SHELF, Instant::now());
        (s, hw)
    }

    fn picker(s: &Sys) -> Option<Picker> {
        match &s.screen {
            Screen::Time(TimePage::SetClock(p)) => Some(*p),
            _ => None,
        }
    }

    /// A moment a month after this version was built: a sane clock for as long as this test is run.
    fn a_sane_time() -> i64 {
        crate::clock_check::built_unix().max(crate::clock_check::FLOOR_UNIX) + 30 * 86_400
    }

    fn paint_page(s: &mut Sys) {
        let mut text = crate::text::Text::builtin();
        let mut px = vec![0u32; 1240 * 1080];
        let mut c = crate::gfx::Canvas::new(&mut px, 1240, 1080);
        s.paint(&mut c, &mut text, false);
    }

    /// PaperPlaneOS sets its clock from a time server alone: no Date and time row there, and neither the page's line nor
    /// the shelf's notice sends the player to one.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn the_time_page_offers_only_what_the_system_can_do() {
        crate::paperplane::check_hosts(|host| {
            let by_hand = host != "paperplane";
            let (mut s, _) = offline(DEAD_RTC, Ok(ClockSet::Saved));
            let now = Instant::now();
            for _ in 0..2 {
                tap(&mut s, Button::Down, &SHELF, now);
            }
            assert!(matches!(s.screen, Screen::Time(TimePage::Summary { sel }) if sel == if by_hand { BY_HAND_ROW } else { 0 }), "{host}");
            for at in [DEAD_RTC, a_sane_time()] {
                let (line, _) = s.time_note(TIME_ZONE_ROW, at);
                assert_eq!(line.contains("Date and time"), by_hand, "{host}: {line}");
                assert!(line.contains("Wi-Fi"), "{host}: a way forward: {line}");
            }
            let notice = crate::clock_check::shelf_notice();
            assert_eq!(notice == Some(crate::clock_check::SHELF_NOTICE_NETWORK), !by_hand, "{host}: {notice:?}");
            paint_page(&mut s);
        });
    }

    /// A PaperPlane handheld without Wi-Fi can't ask a time server either: the zone is the page's one row.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn without_wifi_the_time_page_is_the_zone_alone() {
        crate::paperplane::check_hosts_with(|cmd, _| { cmd.env("POCKETUI_DEVICE", "rg28xx"); }, |host| {
            let (mut s, _) = offline(DEAD_RTC, Ok(ClockSet::Saved));
            tap(&mut s, Button::Down, &SHELF, Instant::now());
            let alone = host == "paperplane";
            assert!(matches!(s.screen, Screen::Time(TimePage::Summary { sel }) if sel == usize::from(!alone)), "{host}");
            if alone {
                let (line, _) = s.time_note(TIME_ZONE_ROW, DEAD_RTC);
                assert!(line.contains("looks wrong") && !line.contains("Wi-Fi") && !line.contains("Date and time"), "{line}");
                assert_eq!(crate::clock_check::shelf_notice(), None, "nothing the player could do");
                paint_page(&mut s);
            }
        });
    }

    /// The real-user run of 2026-10-26: no Wi-Fi, a dead clock, and the page only said "turn Wi-Fi on". Now the line
    /// names Date and time, the row opens a picker at this version's build day, and A sets the clock (through
    /// `Hw::set_clock`, never the computer's): the warning goes away.
    #[test]
    fn offline_with_a_wrong_clock_the_time_page_shows_a_way_forward() {
        let (mut s, hw) = offline(DEAD_RTC, Ok(ClockSet::Saved));
        let now = Instant::now();
        assert_eq!((s.view.wifi, s.view.ntp), (Some(false), Some(NtpState::Waiting)));
        let (line, clock) = s.time_note(0, DEAD_RTC);
        assert_eq!(clock, crate::clock_check::Clock::Wrong);
        assert!(line.contains("Set it under Date and time") && line.contains("turn Wi-Fi on"), "{line}");
        paint_page(&mut s);
        // Down twice: Date and time, which A opens (not "From network time": no server has set the clock).
        tap(&mut s, Button::Down, &SHELF, now);
        tap(&mut s, Button::Down, &SHELF, now);
        assert!(matches!(s.screen, Screen::Time(TimePage::Summary { sel: BY_HAND_ROW })));
        tap(&mut s, CONFIRM, &SHELF, now);
        let p = picker(&s).expect("A opens the picker");
        assert_eq!(p, Picker::start(DEAD_RTC, crate::clock_check::built_unix(), |_| 0), "at the build day, not in 2000");
        assert!(p.year >= crate::manual_time::FIRST_YEAR);
        paint_page(&mut s);
        // The player's time, then one minute on with Up on the minute (Left from the year wraps to it).
        // Minute fields wrap without carrying into the hour (see manual_time's D-pad test).
        // A build at :00 made want - 60 land at :59 in the previous hour, so Up could not reach want.
        // Use :29 -> :30 regardless of the build minute; offline() already fixes the zone to UTC.
        let sane = a_sane_time();
        let want = sane - sane.rem_euclid(3600) + 30 * 60;
        let Screen::Time(TimePage::SetClock(p)) = &mut s.screen else { unreachable!() };
        *p = Picker::at(want - 60, 0);
        tap(&mut s, Button::Left, &SHELF, now);
        tap(&mut s, Button::Up, &SHELF, now);
        assert_eq!(picker(&s).unwrap().unix(|_| 0), want);
        tap(&mut s, CONFIRM, &SHELF, now);
        assert_eq!(hw.state().clock_log, [want], "set once, in UTC");
        assert_eq!(s.toast.as_ref().map(|t| t.0.as_str()), Some("Date and time set."));
        assert!(matches!(s.screen, Screen::Time(TimePage::Summary { sel: BY_HAND_ROW })), "back on the page, on the row");
        assert!(s.clock_by_hand && !s.view.busy_clock);
        assert_eq!(s.clock_fake, Some(want), "the made-up clock follows");
        // No warning any more, and offline with a clock set by hand is not "may be a little off" either.
        let (line, clock) = s.time_note(BY_HAND_ROW, want);
        assert_eq!(clock, crate::clock_check::Clock::Fine);
        assert!(line.starts_with("Set manually.") && line.contains("network time takes over again"), "{line}");
        paint_page(&mut s);
    }

    #[test]
    fn b_leaves_the_picker_without_setting_anything() {
        let (mut s, hw) = offline(a_sane_time(), Ok(ClockSet::Saved));
        let now = Instant::now();
        s.screen = Screen::Time(TimePage::Summary { sel: BY_HAND_ROW });
        tap(&mut s, CONFIRM, &SHELF, now);
        let opened = picker(&s).unwrap();
        assert_eq!(opened, Picker::at(a_sane_time(), 0), "a sane clock opens as it is");
        tap(&mut s, Button::Up, &SHELF, now);
        tap(&mut s, CANCEL, &SHELF, now);
        assert!(matches!(s.screen, Screen::Time(TimePage::Summary { sel: BY_HAND_ROW })));
        assert!(hw.state().clock_log.is_empty());
        assert!(!s.clock_by_hand);
        // Another B closes the page as before.
        tap(&mut s, CANCEL, &SHELF, now);
        assert!(!s.is_open());
    }

    #[test]
    fn a_date_before_this_version_is_not_set() {
        let built = crate::clock_check::built_unix();
        if crate::clock_check::earliest(built) <= crate::clock_check::FLOOR_UNIX {
            return; // built on 1 or 2 January 2026: nothing the picker offers is before it
        }
        let (mut s, hw) = offline(DEAD_RTC, Ok(ClockSet::Saved));
        let now = Instant::now();
        s.screen = Screen::Time(TimePage::SetClock(Picker { year: 2026, month: 1, day: 1, hour: 0, minute: 0, sel: 0 }));
        tap(&mut s, CONFIRM, &SHELF, now);
        assert!(hw.state().clock_log.is_empty());
        assert_eq!(s.toast.as_ref().map(|t| t.0.as_str()), Some("That date is before this version was made."));
        assert!(picker(&s).is_some(), "the picker stays to correct the year");
    }

    #[test]
    fn with_network_time_synced_the_row_only_says_so() {
        let (mut s, hw) = sys();
        let now = Instant::now();
        s.open_time(now);
        s.tick(&SHELF, now);
        assert_eq!(s.view.ntp, Some(NtpState::Synced));
        s.screen = Screen::Time(TimePage::Summary { sel: BY_HAND_ROW });
        let (line, _) = s.time_note(BY_HAND_ROW, unix_now());
        assert!(line.contains("No manual setup needed"), "{line}");
        tap(&mut s, CONFIRM, &SHELF, now);
        assert!(matches!(s.screen, Screen::Time(TimePage::Summary { .. })), "no picker");
        assert_eq!(s.toast.as_ref().map(|t| t.0.as_str()), Some("Network time keeps the clock right."));
        assert!(hw.state().clock_log.is_empty());
        paint_page(&mut s);
    }

    #[test]
    fn what_the_system_answers_is_said_and_only_a_real_set_counts() {
        let now = Instant::now();
        let set = |answer: Result<ClockSet, String>| {
            let (mut s, hw) = offline(DEAD_RTC, answer);
            s.screen = Screen::Time(TimePage::SetClock(Picker::at(a_sane_time(), 0)));
            tap(&mut s, CONFIRM, &SHELF, now);
            assert_eq!(hw.state().clock_log.len(), 1);
            (s.toast.clone().map(|t| t.0).unwrap_or_default(), s.clock_by_hand, picker(&s).is_some())
        };
        // The RTC refused: the clock is set until the next start, and the page says so.
        assert_eq!(set(Ok(ClockSet::ClockOnly("RTC_SET_TIME: EPERM".into()))), ("Set, but only until the next restart.".into(), true, false));
        // Nothing set (the virtual device's mock): said, and the warning stays.
        assert_eq!(set(Ok(ClockSet::Mock)), ("Not set: this is a virtual device.".into(), false, true));
        // The system refused: its words, the picker stays.
        assert_eq!(set(Err("The system didn't take the new time.".into())), ("The system didn't take the new time.".into(), false, true));
    }

    /// The picker on a touch screen: a field selects it (one tap, however far), the selected one's top and bottom
    /// halves are Up and Down, the hints are B and A.
    #[test]
    fn a_finger_picks_a_field_and_changes_it() {
        use crate::touch::TapAction;
        let (mut s, _) = offline(a_sane_time(), Ok(ClockSet::Saved));
        s.screen = Screen::Time(TimePage::SetClock(Picker::at(a_sane_time(), 0)));
        paint_page(&mut s);
        let mut seen = Vec::new();
        for y in (0..1080).step_by(6) {
            for x in (0..1240).step_by(6) {
                let t = s.hits.tap(x as f32, y as f32);
                if t != TapAction::Nothing && !seen.contains(&t) {
                    seen.push(t);
                }
            }
        }
        for want in [
            TapAction::Press(Button::Up),
            TapAction::Press(Button::Down),
            TapAction::Press(Button::Right),
            TapAction::Presses(Button::Right, 2),
            TapAction::Presses(Button::Right, 3),
            TapAction::Presses(Button::Right, 4),
            TapAction::Press(CANCEL),
            TapAction::Press(CONFIRM),
        ] {
            assert!(seen.contains(&want), "{want:?} in {seen:?}");
        }
        assert!(!seen.iter().any(|t| matches!(t, TapAction::Steps(_) | TapAction::Activate)), "no list rows: Up/Down would change a value");
    }

    /// The clock is set on the worker, never on the UI thread, and the answer comes back with the next tick.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_setting_the_clock_never_runs_on_the_ui_thread() {
        let state = crate::system_ctl::MockState { wifi: false, wifi_wanted: false, ntp: NtpState::Waiting, clock_answer: Ok(ClockSet::Saved), ..Default::default() };
        let spy = Arc::new(Spy::new(MockHw::new(state).with_zoneinfo("/nonexistent")));
        let dir = TestDir::new("clock-spy");
        let mut s = Sys::new(spy.clone(), dir.to_path_buf(), true);
        s.rocknix_keys = false;
        s.offset_at = |_| 0;
        let now = Instant::now();
        s.open_time(now);
        s.screen = Screen::Time(TimePage::SetClock(Picker::at(a_sane_time(), 0)));
        tap(&mut s, CONFIRM, &SHELF, now);
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while !s.clock_by_hand && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
            s.tick(&SHELF, Instant::now());
        }
        assert!(s.clock_by_hand, "the worker never answered");
        assert_eq!(spy.inner.state().clock_log.len(), 1);
        assert!(!spy.on_ui.lock().unwrap().iter().any(|w| w.starts_with("set_clock")), "set on the UI thread");
    }

    #[test]
    fn android_handheld_view_keeps_brightness_and_volume_and_drops_a_row_android_does_not_answer() {
        let all = Row::ALL.to_vec();
        assert_eq!(android_rows(all.clone(), false, Some(40)), vec![Row::Brightness, Row::Volume], "Linux's radios, profiles and power are Android's");
        assert_eq!(android_rows(all.clone(), true, None), vec![Row::Brightness, Row::Volume], "before the first look both rows stand, with \"…\"");
        assert_eq!(android_rows(all.clone(), false, None), vec![Row::Brightness], "no volume steps from Android: no row, no pretend level");
        assert_eq!(android_rows(vec![Row::Wifi, Row::Power], false, Some(5)), Vec::<Row>::new());
    }

    #[test]
    fn night_volume_steps_below_5_percent_updates_osd_and_notifies_pocket_core() {
        let _guard = crate::audio::GainTestGuard::lock();
        let (mut s, hw) = sys();
        let lines = record_game_osd(&mut s, true);
        hw.set_volume(5);
        let t0 = Instant::now();
        s.poll(false);
        s.tick(&SHELF, t0 + Duration::from_millis(5));
        assert_eq!(s.view.volume, Some(5));
        assert_eq!(s.night_volume(), 0);

        // Step down past 5%: Night 50% -> Night 25% -> Night 10% -> Muted (hardware 0%).
        let expected_down = [
            (1u8, "Night 50%", 5u8, "night-volume 1"),
            (2u8, "Night 25%", 5u8, "night-volume 2"),
            (3u8, "Night 10%", 5u8, "night-volume 3"),
            (0u8, "Muted", 0u8, "night-volume 0"),
        ];
        for (i, (want_step, want_label, want_hw, want_cmd)) in expected_down.into_iter().enumerate() {
            let at = t0 + Duration::from_millis(50 + i as u64 * 40);
            tap(&mut s, Button::VolDown, &SHELF, at);
            assert_eq!(s.night_volume(), want_step, "down #{i}: night step");
            assert_eq!(crate::audio::night_step(), want_step, "down #{i}: global audio night step");
            assert_eq!(hw.volume(), Some(want_hw), "down #{i}: hardware volume");
            assert_eq!(s.osd.as_ref().unwrap().data.value, want_label, "down #{i}: OSD label");
            assert_eq!(s.level_label(Row::Volume, at), want_label, "down #{i}: quick panel label");
            let sent_lines = sent(&lines);
            assert!(sent_lines.iter().any(|l| l == want_cmd), "down #{i}: expected {want_cmd} in {sent_lines:?}");
        }

        // Step up from Muted: wakes gently at Night 10% (never jumping straight to loud 5%!).
        let expected_up = [
            (3u8, "Night 10%", 5u8),
            (2u8, "Night 25%", 5u8),
            (1u8, "Night 50%", 5u8),
            (0u8, "5%", 5u8),
            (0u8, "10%", 10u8),
        ];
        for (i, (want_step, want_label, want_hw)) in expected_up.into_iter().enumerate() {
            let at = t0 + Duration::from_millis(300 + i as u64 * 40);
            tap(&mut s, Button::VolUp, &SHELF, at);
            assert_eq!(s.night_volume(), want_step, "up #{i}: night step");
            assert_eq!(crate::audio::night_step(), want_step, "up #{i}: global audio night step");
            assert_eq!(hw.volume(), Some(want_hw), "up #{i}: hardware volume");
            assert_eq!(s.osd.as_ref().unwrap().data.value, want_label, "up #{i}: OSD label");
        }
    }

    /// The seam of the 0.11.1 H700 zero-volume fix and the night steps, over a pocket-core game where ROCKNIX's
    /// `input_sense` moves the sink (observed keys) and the H700 worker feeds the bar. 0 % stays the silent level: no
    /// night step, no gain, and no press ever brings the floor back (a stale step included). Night steps only damp the
    /// floor in software, the hardware level stays at it. A headphone disconnect mutes the PCM at once without
    /// touching the sink, which the H700 worker alone owns (its route, Line Out and DAC), and resuming restores the step.
    #[test]
    fn h700_zero_volume_stays_silent_while_night_steps_damp_only_above_it() {
        let _guard = crate::audio::GainTestGuard::lock();
        let (mut s, hw) = sys();
        hw.with(|st| st.sound = Sound::Headphones);
        s.quiet_game_osd = true;
        s.set_rocknix_keys(true);
        let lines = record_game_osd(&mut s, true);
        let fed = record_volume_feed(&mut s, true);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let night_cmds = |lines: &[String]| lines.iter().filter(|l| l.starts_with("night-volume ")).cloned().collect::<Vec<_>>();
        let gain = || crate::audio::software_gain();

        // 0 % with a night step left over (a file from before, a reconcile still held back): Vol- never raises it.
        hw.set_volume(0);
        s.poll(false);
        s.tick(&POCKET_CORE, at(5));
        s.night_volume = 2;
        crate::audio::set_night_step(2);
        s.night_lock_until = Some(at(10_000));
        for i in 0..3 {
            tap(&mut s, Button::VolDown, &POCKET_CORE, at(20 + i * 40));
            assert_eq!(hw.volume(), Some(0), "Vol- #{i} at 0 %: the sink stays at 0");
            assert_eq!((s.night_volume(), crate::audio::night_step()), (0, 0), "Vol- #{i} at 0 %: no night step");
            assert_eq!(gain(), 1.0, "Vol- #{i} at 0 %: no night gain at the silent level");
        }
        let after_zero = sent(&lines);
        assert!(night_cmds(&after_zero).iter().all(|l| l == "night-volume 0"), "pocket-core is told no night step: {after_zero:?}");

        // Vol+ from 0 %: ROCKNIX raises the sink to its floor as the key goes down; the night step takes the quietest gain.
        s.night_lock_until = None;
        hw.set_volume(crate::volume_steps::LINUX_FLOOR);
        tap(&mut s, Button::VolUp, &POCKET_CORE, at(400));
        assert_eq!(s.night_volume(), crate::volume_steps::NIGHT_STEPS, "waking from 0 % starts at Night 10%");
        assert!((gain() - 0.10).abs() < 1e-6, "Night 10% gain, got {}", gain());
        let woke = sent(&lines);
        assert!(woke.iter().any(|l| l == "night-volume 3") && woke.iter().any(|l| l.starts_with("osd ") && l.contains("Night 10%")), "{woke:?}");

        // Night steps up and down damp only in software: the sink stays at the floor (restored after ROCKNIX's step).
        s.poll(false);
        s.tick(&POCKET_CORE, at(1_000));
        hw.set_volume(10);
        tap(&mut s, Button::VolUp, &POCKET_CORE, at(1_040));
        assert_eq!((s.night_volume(), hw.volume()), (2, Some(crate::volume_steps::LINUX_FLOOR)), "Night 25% on the floor");
        assert!((gain() - 0.25).abs() < 1e-6);
        s.poll(false);
        s.tick(&POCKET_CORE, at(1_600));
        hw.set_volume(10);
        tap(&mut s, Button::VolUp, &POCKET_CORE, at(1_640));
        assert_eq!((s.night_volume(), hw.volume()), (1, Some(crate::volume_steps::LINUX_FLOOR)), "Night 50% on the floor");
        assert!((gain() - 0.50).abs() < 1e-6);

        // The H700 worker's bar from the keys at 0 % above: the floor it reads now is shown as the night step, not "5%".
        let _ = sent(&lines);
        {
            let fed = fed.lock().unwrap();
            let show = fed.first().expect("the keys at 0 % went to the worker's bar");
            show(crate::volume_steps::LINUX_FLOOR);
        }
        let bar = sent(&lines);
        assert!(bar.len() == 1 && bar[0].contains("Night 50%"), "the worker's bar shows the night step on the floor: {bar:?}");

        // Headphones gone mid-game: PCM silent at once, the sink untouched (the H700 worker owns route, Line Out and DAC).
        crate::audio::set_disconnect_mute(true);
        assert_eq!(crate::audio::effective_gain(), 0.0, "disconnect mute silences the game PCM at once");
        assert_eq!(hw.volume(), Some(crate::volume_steps::LINUX_FLOOR), "the mute writes no volume");
        assert_eq!(hw.muted(), Some(false), "the mute is no sink mute (the worker would read it as the player's)");
        assert_eq!(crate::audio::night_step(), s.night_volume(), "the night step survives the pause");
        crate::audio::set_disconnect_mute(false);
        assert!((crate::audio::effective_gain() - crate::volume_steps::night_gain(s.night_volume())).abs() < 1e-6, "resume restores the night gain");

        // Night 10% and one more Vol-: ROCKNIX drops the sink to 0 and it stays there, silent, without a night step.
        while s.night_volume() < crate::volume_steps::NIGHT_STEPS {
            s.poll(false);
            s.tick(&POCKET_CORE, at(2_000));
            hw.set_volume(0);
            tap(&mut s, Button::VolDown, &POCKET_CORE, at(2_040));
        }
        assert_eq!(hw.volume(), Some(crate::volume_steps::LINUX_FLOOR));
        s.poll(false);
        s.tick(&POCKET_CORE, at(3_000));
        hw.set_volume(0);
        tap(&mut s, Button::VolDown, &POCKET_CORE, at(3_040));
        assert_eq!((hw.volume(), s.night_volume(), crate::audio::night_step()), (Some(0), 0, 0), "past Night 10%: 0 %, the silent level");
        assert_eq!(gain(), 1.0);
        s.poll(false);
        s.tick(&POCKET_CORE, at(4_000));
        assert_eq!((hw.volume(), s.night_volume()), (Some(0), 0), "nothing brings the floor back after the step to 0 %");
        crate::audio::set_night_step(0);
    }

    #[test]
    fn android_volume_levels_step_through_night_substeps_and_reconcile() {
        let _guard = crate::audio::GainTestGuard::lock();
        let hw = Arc::new(MockHw::new(crate::system_ctl::MockState {
            volume_levels: Some(crate::volume_steps::Levels { index: 1, max: 15, muted: false }),
            ..Default::default()
        }));
        let dir = TestDir::new("quick-android-night");
        let mut s = Sys::for_test(hw.clone(), dir.to_path_buf());
        let t0 = Instant::now();
        s.poll(false);
        s.tick(&SHELF, t0 + Duration::from_millis(5));
        assert_eq!(hw.volume_levels().unwrap().index, 1);

        // Down from Android step 1 -> Night 50% -> Night 25% -> Night 10% -> step 0 (Muted).
        for (i, (want_step, want_idx, want_label)) in [(1, 1, "Night 50%"), (2, 1, "Night 25%"), (3, 1, "Night 10%"), (0, 0, "Muted")].into_iter().enumerate() {
            tap(&mut s, Button::VolDown, &SHELF, t0 + Duration::from_millis(40 + i as u64 * 40));
            assert_eq!((s.night_volume(), hw.volume_levels().unwrap().index, s.osd.as_ref().unwrap().data.value.as_str()), (want_step, want_idx, want_label));
        }
        // Up from Muted -> wakes gently at step 1 + Night 10%.
        tap(&mut s, Button::VolUp, &SHELF, t0 + Duration::from_millis(240));
        assert_eq!((s.night_volume(), hw.volume_levels().unwrap().index, s.osd.as_ref().unwrap().data.value.as_str()), (3, 1, "Night 10%"));

        // External Android volume change to step 5 clears stale night step on next poll.
        hw.set_volume_index(5);
        s.volume_changed_elsewhere();
        s.poll(false);
        s.tick(&SHELF, t0 + Duration::from_secs(3) + Duration::from_millis(5));
        assert_eq!(s.night_volume(), 0, "external jump to step 5 must clear night step");
        assert_eq!(crate::audio::night_step(), 0);
    }

    #[test]
    fn h700_speaker_skips_night_steps_and_clears_stale_night_step_while_headphones_and_other_devices_keep_them() {
        let _guard = crate::audio::GainTestGuard::lock();
        let rg40xxv = crate::device::H700_BOARDS.iter().find(|b| b.key == "rg40xx-v").expect("RG40XX V");
        let h700 = Some(crate::device::Model::H700(rg40xxv));

        // 1. H700 built-in speaker in Quick settings / Act mode: 5% -> down -> 0% (night=0), 0% -> up -> 5% (night=0).
        let (mut s, hw) = sys();
        s.set_model_for_test(h700);
        let lines = record_game_osd(&mut s, true);
        hw.with(|st| {
            st.sound = Sound::Speaker;
            st.volume = 5;
        });
        let t0 = Instant::now();
        s.poll(false);
        s.tick(&SHELF, t0 + Duration::from_millis(5));
        assert_eq!((s.view.volume, s.night_volume()), (Some(5), 0));

        tap(&mut s, Button::VolDown, &SHELF, t0 + Duration::from_millis(40));
        assert_eq!((hw.volume(), s.night_volume(), crate::audio::night_step()), (Some(0), 0, 0), "H700 speaker 5% -> down -> 0%");
        assert_eq!(s.osd.as_ref().unwrap().data.value, "Muted");

        tap(&mut s, Button::VolUp, &SHELF, t0 + Duration::from_millis(80));
        assert_eq!((hw.volume(), s.night_volume(), crate::audio::night_step()), (Some(5), 0, 0), "H700 speaker 0% -> up -> 5%");
        assert_eq!(s.osd.as_ref().unwrap().data.value, "5%");

        // 2. H700 built-in speaker with ROCKNIX hardware keys (`observe_night_volume_step`):
        //    5% -> down lets ROCKNIX drop directly to 0% (no floor restore, no night step);
        //    0% -> up lets ROCKNIX step directly to 5% (no night step).
        s.set_rocknix_keys(true);
        hw.set_volume(5);
        s.poll(false);
        s.tick(&POCKET_CORE, t0 + Duration::from_millis(120));
        hw.set_volume(0); // ROCKNIX input_sense steps hardware 5% -> 0% on VolDown
        tap(&mut s, Button::VolDown, &POCKET_CORE, t0 + Duration::from_millis(160));
        s.tick(&POCKET_CORE, t0 + Duration::from_millis(170));
        assert_eq!((hw.volume(), s.night_volume(), crate::audio::night_step()), (Some(0), 0, 0), "H700 ROCKNIX Vol- at 5% goes directly to 0%");

        hw.set_volume(5); // ROCKNIX input_sense steps hardware 0% -> 5% on VolUp
        tap(&mut s, Button::VolUp, &POCKET_CORE, t0 + Duration::from_millis(220));
        s.tick(&POCKET_CORE, t0 + Duration::from_millis(230));
        assert_eq!((hw.volume(), s.night_volume(), crate::audio::night_step()), (Some(5), 0, 0), "H700 ROCKNIX Vol+ at 0% goes directly to 5%");

        // 3. H700 headphones (wired, Bluetooth, USB): all 3 night steps remain active; unplugging back to
        //    Speaker immediately resets night_step=2 to 0, clears the persisted file, and notifies pocket-core.
        s.set_rocknix_keys(false);
        for (hp_idx, hp_sound) in [
            Sound::Headphones,
            Sound::Bluetooth(Some("Earbuds".into())),
            Sound::Usb,
        ]
        .into_iter()
        .enumerate()
        {
            let base = t0 + Duration::from_secs(1 + hp_idx as u64);
            hw.with(|st| {
                st.sound = hp_sound.clone();
                st.volume = 5;
            });
            s.poll(false);
            s.tick(&SHELF, base);
            assert_eq!(s.night_volume(), 0, "H700 {hp_sound:?}: previously cleared night step must not resurrect");
            for (i, (want_step, want_label, want_hw)) in [
                (1u8, "Night 50%", 5u8),
                (2u8, "Night 25%", 5u8),
                (3u8, "Night 10%", 5u8),
                (0u8, "Muted", 0u8),
            ]
            .into_iter()
            .enumerate()
            {
                let at = base + Duration::from_millis(40 + i as u64 * 40);
                tap(&mut s, Button::VolDown, &SHELF, at);
                assert_eq!((s.night_volume(), hw.volume(), s.osd.as_ref().unwrap().data.value.as_str()), (want_step, Some(want_hw), want_label), "H700 {hp_sound:?} down #{i}");
            }
            // Wake from Muted -> Night 10% -> Night 25%.
            tap(&mut s, Button::VolUp, &SHELF, base + Duration::from_millis(240));
            assert_eq!((s.night_volume(), hw.volume()), (3, Some(5)), "H700 {hp_sound:?} wake at Night 10%");
            tap(&mut s, Button::VolUp, &SHELF, base + Duration::from_millis(280));
            assert_eq!((s.night_volume(), hw.volume()), (2, Some(5)), "H700 {hp_sound:?} Night 25%");
            assert_eq!(crate::volume_steps::load_night_step(&s.data_dir), 2);

            // Switch route back to H700 Speaker (headphones unplugged) even with night_lock_until active:
            // stored night_step=2 must be cleared immediately to 0.
            let _ = sent(&lines);
            s.night_lock_until = Some(base + Duration::from_secs(60));
            hw.with(|st| st.sound = Sound::Speaker);
            s.poll(false);
            s.tick(&SHELF, base + Duration::from_millis(320));
            assert_eq!((s.night_volume(), crate::audio::night_step()), (0, 0), "H700 {hp_sound:?} -> Speaker must reset night_step to 0");
            assert_eq!(crate::volume_steps::load_night_step(&s.data_dir), 0, "persisted night-volume cleared on H700 Speaker");
            let cmds = sent(&lines);
            assert!(cmds.iter().any(|l| l == "night-volume 0"), "pocket-core notified on H700 {hp_sound:?} -> Speaker: {cmds:?}");
        }

        // 4. Persisted night_step=2 loaded at startup on H700 Speaker is cleared on first poll.
        let dir = TestDir::new("h700-boot-night-clear");
        crate::volume_steps::save_night_step(&dir, 2);
        let boot_hw = Arc::new(MockHw::new(crate::system_ctl::MockState {
            volume: 5,
            sound: Sound::Speaker,
            ..Default::default()
        }));
        let mut boot_sys = Sys::for_test(boot_hw, dir.to_path_buf());
        boot_sys.set_model_for_test(h700);
        assert_eq!(boot_sys.night_volume(), 2);
        boot_sys.poll(false);
        boot_sys.tick(&SHELF, t0 + Duration::from_secs(2));
        assert_eq!((boot_sys.night_volume(), crate::audio::night_step()), (0, 0), "H700 boot on Speaker clears saved night step");
        assert_eq!(crate::volume_steps::load_night_step(&dir), 0);

        // 5. Non-H700 handhelds (Mini V2, Odin 2, RK3566, Brick) keep all 3 night steps on built-in Speaker.
        #[allow(unused_mut)]
        let mut non_h700_models = vec![
            Some(crate::device::Model::MiniV2),
            Some(crate::device::Model::Odin2),
            Some(crate::device::Model::Rk3566(&crate::device::RK3566_BOARDS[0])),
        ];
        #[cfg(feature = "brick")]
        non_h700_models.push(Some(crate::device::Model::Brick(crate::brick_profile::Board::Brick)));
        for model in non_h700_models {
            let (mut other, other_hw) = sys();
            other.set_model_for_test(model);
            other_hw.with(|st| {
                st.sound = Sound::Speaker;
                st.volume = 5;
            });
            other.poll(false);
            other.tick(&SHELF, t0 + Duration::from_secs(3));
            for (i, want_step) in [1u8, 2, 3, 0].into_iter().enumerate() {
                tap(&mut other, Button::VolDown, &SHELF, t0 + Duration::from_secs(3) + Duration::from_millis(40 + i as u64 * 40));
                assert_eq!(other.night_volume(), want_step, "{model:?} Speaker down #{i}");
            }
            tap(&mut other, Button::VolUp, &SHELF, t0 + Duration::from_secs(4));
            assert_eq!((other.night_volume(), other_hw.volume()), (3, Some(5)), "{model:?} Speaker wakes at Night 10%");
        }
        crate::audio::set_night_step(0);
    }
}
