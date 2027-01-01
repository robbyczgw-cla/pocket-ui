//! pocket-core inside the APK: shared libretro host, save semantics and audio engine on the EGL thread.
use jni::{
    errors::LogErrorAndDefault,
    objects::{JObject, JString},
    sys::{jboolean, jfloat, jint, jlong},
    Env, EnvUnowned,
};
use pocket_ui::{
    core_options::FileOption,
    gfx::Canvas,
    image::Image,
    frozen_phone::StartTurn,
    libretro::{Calm, Core, Resume, StartError, VulkanNote},
    palette::{self, pal},
    pause_head::{self, EDGE, GAP, TARGET_MIN},
    pause_list,
    pause_options,
    text::{Face, Text},
    type_scale,
    touch::Area,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};
#[path = "picture.rs"]
mod picture;
#[path = "player_speed.rs"]
mod player_speed;
use pocket_ui::fsutil;
/// PPSSPP's system files, by the same rules as on Linux (there `hostsys::psp_system`, which isn't part of this library).
#[allow(dead_code)]
#[path = "../../../src/psp_system.rs"]
mod psp_system;
/// The low-battery guard (`low_battery` as on Linux): 5 % warns, 2 % saves and goes back to the shelf.
#[path = "player_battery.rs"]
mod player_battery;
#[path = "menu_pad.rs"]
mod menu_pad;
#[path = "play_cards.rs"]
mod play_cards;
thread_local! {static PLAYER:RefCell<Option<Player>>=const{RefCell::new(None)};}
#[path = "player_live.rs"]
mod player_live;
use player_live::LiveFlag;
use pocket_ui::rewind::{Captured, Rewind};
use pocket_ui::rewind_pace::{frame_ms, Load};
use pocket_ui::rewind_recorder::{frame_hash, Back, Machine, Played};
use pocket_ui::hw_render;
#[path = "core_session.rs"]
mod core_session;
use core_session::{CoreSession, DeliveredPicture, CORE_LEFT};
#[path = "player_graphics.rs"]
mod player_graphics;
use player_graphics::{GamePicture, Graphics};
#[path = "player_video.rs"]
mod player_video;
use player_video::{encode, png};
#[path = "player_touch.rs"]
mod player_touch;
/// A dual-screen handheld's lower display during the game (black, the paused deck, its Continue).
use pocket_ui as ui;
#[path = "player_lower_core.rs"]
mod player_lower_core;
#[path = "player_lower.rs"]
mod player_lower;
/// A DS game over two displays: the second display's surface and what `PlayerSecond.java` found (`ds_dual`).
#[path = "player_dual.rs"]
mod player_dual;
use player_touch::touch_controls;
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Pause,
    /// Confirmation before loading or overwriting a filled save slot.
    SlotConfirm,
    Options,
    Controls,
    Recovery,
    Zoom,
    /// The game's RetroAchievements, as a list to read (a row of the pause menu while signed in).
    Achievements,
}
#[path = "moments.rs"]
mod moments;
#[path = "player_achievements.rs"]
mod player_achievements;
#[cfg(feature = "ra-replay")]
#[path = "ra_replay.rs"]
mod ra_replay;
/// Rewind only touches the core's context in the refreshes that take a state or step back, and leaves the window's current
/// after a state: the picture is swapped next.
impl Machine for CoreSession {
    type Out = <Core as Machine>::Out;
    fn capture(&self, history: &mut Rewind, buf: &mut Vec<u8>, limit: usize) -> Captured {
        let got = self.capture_rewind(history, buf, limit);
        self.frontend_current();
        got
    }
    fn remember(&self, history: &mut Rewind, state: &[u8], buf: &mut Vec<u8>, limit: usize) -> Captured {
        self.core.remember_frame(history, state, buf, limit)
    }
    fn step(&mut self, history: &mut Rewind) -> Option<Self::Out> {
        self.rewind_frame(history)
    }
}
impl moments::States for CoreSession {
    fn snapshot(&mut self) -> Option<Vec<u8>> { self.save_state() }
    fn restore(&mut self, bytes: &[u8]) -> Result<(), (bool, String)> { self.load_state_reached(bytes) }
    fn block_saves(&mut self, blocked: bool) { std::ops::DerefMut::deref_mut(self).block_saves(blocked); }
}
/// How the game's core is loaded, for the start and for a new start of the same game (`Player::start_again`).
type Loader = Box<dyn Fn() -> Result<Core, StartError>>;

struct Player {
    // First, so it is dropped (its session closed) before the core, whose memory it reads, goes.
    ra: Option<player_achievements::Achievements>,
    /// The Achievements page's lines, read from the session's list at most once a second.
    ra_lines: Vec<String>,
    ra_read: Option<Instant>,
    core: CoreSession,
    audio: Option<pocket_ui::audio::Audio>,
    gfx: Graphics,
    text: Text,
    pixels: Vec<u32>,
    overlay_size: Option<(u32, u32)>,
    /// True when the last painted gameplay overlay had zero visible elements (skip GL overlay pass).
    overlay_empty: bool,
    /// Only pressed touch controls changed since the overlay was uploaded: the rows to upload again (`pad_changed`).
    pad_band: Option<(i32, i32)>,
    touch_visible: bool,
    /// Raw libretro software frame uploaded directly to GLES (zero per-frame RGB/Image copies); converted lazily to `frame` on demand.
    cpu_frame: Option<pocket_ui::libretro::Frame>,
    cpu_frame_seq: u64,
    frame: Option<std::sync::Arc<Image>>,
    hw_picture: Option<pocket_ui::hw_render::Picture>,
    /// Per-10s diagnostic samples of `glClear` idle wait and paint thread CPU time (microseconds).
    paint_wait_us: Vec<u32>,
    paint_cpu_us: Vec<u32>,
    /// The album's camera (`pocket_ui::album`) for a game from the Handheld view: its album, caches and switch are the
    /// view's (`<data>/handheld`). None with Photos of big moments off.
    album: Option<pocket_ui::album::Camera>,
    /// A picture every 2 s while the camera reads this game: a moment's photo shows the game from before its save menu.
    album_ring: std::collections::VecDeque<(Instant, std::sync::Arc<Image>)>,
    game_area: Option<Area>,
    /// Where the touch pad reaches (a frame stays clear of it): for the layout it was measured on (size, picture, system,
    /// density), computed once per layout.
    pad_extent: Option<(((u32, u32), (i32, i32, i32, i32)), String, u32, (i32, i32))>,
    /// The window's size at the last frame, in pixels (the launcher's way back places the last picture by it).
    window: (u32, u32),
    stylus_finger: Option<i32>,
    stylus: pocket_ui::platform::android_pointer::Pointer,
    /// While a gamepad plays: a double tap brings the touch controls back, a single touch does nothing (`android_pads`).
    touch_reveal: pocket_ui::android_pads::TouchReveal,
    title: String,
    system: String,
    /// The game's file name without its extension: a screenshot's name, as the gallery groups them (`screenshot_name`).
    rom_stem: String,
    base: PathBuf,
    data: PathBuf,
    key: String,
    /// What this session's states are made with (`frozen_phone`), written beside the auto state.
    mark: Option<pocket_ui::frozen::Mark>,
    // Declared after core: drop the core before closing its source and removing its path.
    _document: Option<pocket_ui::platform::android_content::DirectGame>,
    /// Lines over the game's first moments about its start (`frozen_phone`), where they are and until when.
    note: Vec<String>,
    note_until: Option<Instant>,
    /// Mystery Box gentle one-time 5-minute reminder (seconds until nudge, start instant, sent flag).
    mystery_trial_secs: Option<u32>,
    mystery_started: Instant,
    mystery_nudged: bool,
    /// pocket-ui's level bar after a volume key (`nativeVolumeKey`), and until when: Android's panel stays away, as on Linux.
    level_bar: Option<(pocket_ui::osd::Data, Instant)>,
    /// The battery is empty (`player_battery`): the pill says so this frame, the next one saves and closes.
    battery_close: bool,
    note_area: Area,
    /// Where the achievement card was painted last (the accessibility tree names it).
    card_area: Area,
    card_label: String,
    first_frame: bool,
    opening: Option<player_video::Opening>,
    paused: bool,
    resumed: bool,
    suspended: bool,
    /// The pause menu was open when the player went to the background (`nativeSuspend`): waking keeps it (`android_wake`).
    menu_at_suspend: bool,
    control_names: Vec<pocket_ui::controls::Target>,
    hold_button: Option<u8>,
    /// The brightness START or HOME + Vol set last (`nativeBrightnessKey`): the next press steps from it, whatever the
    /// window has applied yet. None until the first such press, which asks the Activity.
    brightness: Option<u8>,
    /// Active sub-floor night volume step below Android hardware step 1 (`0..=volume_steps::NIGHT_STEPS`).
    night_volume: u8,
    /// Settings › Screen & sound › Headphone pause (`headphone_pause_off` in launch prefs): auto-pause & mute on disconnect.
    headphone_pause: bool,
    held: pocket_ui::controls::HoldToggle,
    ds_pad: pocket_ui::ds_pad::Pad,
    /// A DS game split over two displays (`player_dual`, `pocket_ui::ds_dual`).
    dual: player_dual::Dual,
    haptics: bool,
    text_size: pocket_ui::text_size::TextSize,
    last_font_scale: f32,
    reminder: Option<pocket_ui::where_was_i::Card>,
    zoom: play_cards::Zoom,
    zoom_fingers: HashMap<i32, (f32, f32)>,
    zoom_distance: Option<f32>,
    crt_started: Option<Instant>,
    crt_done: bool,
    light: bool,
    menu: Menu,
    row: usize,
    /// Save's and Load's places (`pause_list::Cursors`): apart in the list menu, as Linux's, so Load reopening on the slot
    /// loaded last never moves where Save writes. The touch sheet has one picker for both buttons (`load_place`).
    cur: pause_list::Cursors,
    filled_slots: [bool; 8],
    /// Moments set aside with every slot taken: the picker's places after the slots (`frozen_phone::kept`).
    kept: Vec<PathBuf>,
    undo: pocket_ui::slots::undo::Undo,
    slot_icon: Option<pocket_ui::system_art::Sprite>,
    sounds: pocket_ui::ui_sound::Config,
    sounds_muted: bool,
    /// The game's own sound is off (the companion deck's Mute): silence goes out instead, so the sound keeps its pace.
    game_muted: bool,
    /// The silence pushed for a muted frame, kept between frames.
    silence: Vec<i16>,
    message: String,
    quit: bool,
    picture: picture::Settings,
    options: Vec<FileOption>,
    buttons: u16,
    pulses: u16,
    /// Player 1's held keys and the joypad bit each went down as: its release lets go of that bit, also when the pad's
    /// arrangement changed meanwhile (the roster came, Game buttons); else B could stay held.
    /// Keyed by the device and the key: a second pad pressed before the first roster seated it presses as player 1, and its
    /// release must let player 1's bit go, wherever its seat is by then.
    pressed_as: std::collections::HashMap<(i32, i32), u16>,
    /// The device of the key `key` handles now (`key_of`); `i32::MIN` for keys from elsewhere (touch, the menu).
    key_device: i32,
    /// Monotonic Java `SystemClock.uptimeMillis` timestamp of the current `key_of` event.
    key_uptime_ms: u64,
    stick_buttons: u16,
    /// L2/R2 when the pad reports them as axes (`pad::android::Trigger`); their bits join `stick_buttons`.
    triggers: [pocket_ui::pad::android::Trigger; 2],
    /// The gamepads, who plays which player, and the buttons of players 2 to 4 (`android_pads`).
    pads: pocket_ui::android_pads::Pads,
    /// Where the pad behind the event being handled has its A/B/X/Y (`Pads::arrangement_of`).
    arrangement: pocket_ui::pad::android::Arrangement,
    /// The buttons the core was given last (a change is logged: what the pads did, as the game saw it).
    last_given: [u16; 4],
    /// Each pad's D-pad, as keys and as a hat or stick: one step a press in the pause menu.
    menu_pad: menu_pad::MenuPad,
    /// A direction held on a hat or stick in the pause menu repeats like a held key (`pad::android::DirectionRepeat`);
    /// `clock` is its time.
    hat_repeat: pocket_ui::pad::android::DirectionRepeat,
    clock: Instant,
    menu_drag: Option<(i32, f32, f32)>,
    // Touch pause menu: the finger whose tap only revealed it, the Options page's pixel scroll and its drag, and the
    // targets of the last paint (slot arrows, option arrows `(area, row, step, label)`).
    swallow: Option<i32>,
    scroll: i32,
    scroll_max: i32,
    /// The options page's "Advanced (this emulator)" group is open.
    advanced_open: bool,
    /// Overlay pixels per dp (from the last frame's density).
    dp: f32,
    /// The touch D-pad: its centre and radius in overlay pixels (8-way from the finger's angle).
    dpad: Option<(f32, f32, f32)>,
    scroll_base: i32,
    dragging: bool,
    slot_arrows: [Area; 2],
    /// The pause sheet's buttons and slot as last painted (`pause_head::places`): the D-pad walks them as they look.
    pad_places: Vec<(usize, Area)>,
    /// The column a run of Up/Down keeps on the pause sheet, with the row it belongs to (`pause_head::grid_step`).
    pad_anchor: Option<(usize, i32)>,
    option_arrows: Vec<(Area, usize, i32, String)>,
    fingers: HashMap<i32, u16>,
    controls: Vec<(Area, u16)>,
    menu_button: Area,
    hits: Vec<(Area, usize, String)>,
    semantics: String,
    top: i32,
    view: (i32, i32, i32, i32),
    logical: (u32, u32),
    /// Core frames per display refresh, Linux's rule (`core_pacing`): one per refresh near the display's rate.
    pacer: pocket_ui::core_pacing::Pacer,
    /// The `player pacing:` line's numbers (every 10 s with the audio line).
    pacing: pocket_ui::core_pacing::Stats,
    /// The core's thread off the little cores while a game plays (`core_pacing::Placement`): a light SNES frame placed on
    /// a little core missed the refresh (Original Mode 7, Mini V2, 17.11.2026).
    placement: pocket_ui::core_pacing::Placement,
    /// Android 13+: the core thread's work per refresh for the system's performance hint (ADPF, `perf_hint`).
    hint: pocket_ui::perf_hint::Hint,
    display_hz: f64,
    frames: u64,
    /// Fresh pictures delivered by the core, separate from emulation ticks and display presentations.
    video_frames: u64,
    /// Monotonic counter bumped whenever the displayed game picture changes (core delivery or loaded state preview).
    picture_gen: u64,
    diagnostic_buttons_seen: u16,
    last_flush: Instant,
    /// A panel with a mode of 80 Hz or more (the frame-rate vote went through, or it runs that fast now): its rate is
    /// read every second.
    fast_panel: bool,
    /// When a fast panel's rate was last read.
    rate_checked: Instant,
    /// Until then a fast panel's rate is read every tenth of a second, not every second: a vote (the game's start, a core
    /// that changes its rate) is when Android switches the panel, and a pacer counting the old rate shows frames twice or
    /// skips them until it knows.
    rate_watch_until: Instant,
    save_trouble: Option<pocket_ui::save_trouble::Trouble>,
    moment_failed: bool,
    /// The core's save states are off (`state_policy::core_no_states`): what Save, Load and Quit say instead.
    no_states: Option<&'static str>,
    timeline: pocket_ui::timeline::Timeline,
    timeline_paused: Option<Instant>,
    cheats: Option<pocket_ui::cheats::CheatMenu>,
    recovery_required: bool,
    /// The game's file as its core opened it.
    game_path: PathBuf,
    /// The game's core by name (`frozen_phone::core_of`).
    core_id: String,
    /// Loads it again for a start of the same game that needs a new instance (`start_again`).
    load: Loader,
    /// This start has a moment to go on from that the core hasn't been given yet: it says itself when it can have it
    /// (`boot_turn`). Until that is decided nothing of the game is anyone's progress.
    moment_due: bool,
    /// The card of a game continued after a long break, shown once the moment is in it.
    reminder_due: Option<pocket_ui::where_was_i::Card>,
    /// Save & quit couldn't save, at this time: until the menu closes its row is Quit without saving.
    quit_unsaved: Option<Instant>,
    /// Kids Mode disables manual save-slot changes in the player as well.
    kids_mode: bool,
    /// Pending confirmation before loading or overwriting a filled save slot.
    slot_confirm: Option<pocket_ui::lower_deck::SlotConfirm>,
    /// A game from the Handheld view has the handhelds' pause menu (`pause_list`): the rows under each other, the
    /// save's picture beside them, Zoom and Screenshot under Options. The Mobile view keeps its touch sheet.
    list_menu: bool,
    /// The row of `list_rows` the list menu is on.
    list_sel: usize,
    /// Load is on its last stop, From the start (`pause_list::step_load`); `slot` keeps Save's slot meanwhile.
    /// Earlier's moments of this game, newest first (`refresh_earlier`), and the one Earlier is on.
    earlier_row: pocket_ui::timeline::Row,
    /// The slots' and Earlier's pictures, read once while the menu is open.
    previews: HashMap<PathBuf, Option<std::sync::Arc<Image>>>,
    /// The paused picture in the game's shape for the menu's window (`shaped`), with the frame it was made from.
    shaped_frame: Option<(std::sync::Arc<Image>, std::sync::Arc<Image>)>,
    /// Where the list menu's rows were painted, for a finger (`pause_list::Out`).
    list_hits: Vec<(Area, usize)>,
    /// The list menu's hint keys as painted: a finger on "B Back" goes back, on "A OK" does the row.
    list_hint_hits: Vec<(Area, pocket_ui::pad::Button)>,
    /// Zoom was opened from Options (the list menu): B goes back there.
    from_options: bool,
    /// The list menu's Options pages (`pause_options::OptNav`, Linux's): the page, the selected row (an index of
    /// `list_option_rows`), the Emulator page's category, and where B goes back to.
    nav: pause_options::OptNav,
    /// Restore defaults or Restart game was pressed once: the next A on it does it, any other key or a finger on another
    /// row takes it back (Linux's).
    asked: pause_options::Question,
    /// The core's categories of options (`Core::options_snapshot`), for the Emulator page.
    option_categories: Vec<pocket_ui::core_options::FileCategory>,
    /// Player-friendly summary of the active per-game profile (`game_profiles`), when one applies.
    profile_summary: Option<String>,
    /// A game of several discs: the Disc row of the main page, on the disc it shows (`pocket_ui::disc`).
    disc_row: Option<pocket_ui::disc::DiscRow>,
    /// The last action of the sheet (`activate`) worked: Save and Load go back to the game, as Linux's.
    last_ok: bool,
    /// The Picture page's live preview (`preview::Live`, Linux's): the game drawn with the Picture choices as they are now
    /// (`Graphics::render_preview`), for this key of choices and layout; pending while a frame is still being made.
    live: pocket_ui::preview::Live,
    /// The Picture values (Linux's, `VideoSettings`: Look, frame and its finish, scaling) and the layout the preview was made for.
    live_key: Option<(usize, pocket_ui::video::VideoSettings, Option<pocket_ui::ds_dual::Half>, ((i32, i32, i32, i32), (u32, u32), (u32, u32), (i32, i32, i32, i32)))>,
    live_pending: bool,
    live_tries: u32,
    /// The screen's density as the last frame reported it.
    density: f32,
    /// The window less the safe insets (x, y from the bottom, w, h): where the game's overlay goes, also while the
    /// handhelds' menu fills the whole window (`view`).
    game_view: (i32, i32, i32, i32),
    /// Options → Zoom in the handhelds' menu (`open_list_zoom`): the part in view, and the screen it is a part of with the
    /// game's rectangle in it.
    list_zoom: Option<pocket_ui::zoom::Zoom>,
    zoom_shot: Option<(Image, pocket_ui::preview::GameRect)>,
    /// Save with Animations on Cozy and Motion on Full (`save_fill`, Linux's): the saved picture flies into its slot, the
    /// game stays paused meanwhile and goes on after `save_fill::LEN` or at any button; the line it says then, and
    /// whether the click as it lands has played.
    saving: Option<pocket_ui::save_fill::Saving>,
    saving_said: String,
    saving_click: bool,
    /// The selected achievement on Linux's Achievements page (the handhelds' menu).
    ach_sel: usize,
    /// Options › Controls, Linux's page (`controls::ControlsPage`): what each of the handheld's buttons presses, the
    /// sticks' rows, Hold to toggle; the choices are `ctl.*` in the game's settings (`picture`, Linux's files and Keep for).
    pad_page: pocket_ui::controls::ControlsPage,
    /// The left stick as the last motion left it, for D-pad as left stick (`controls::dpad_to_stick`).
    axes: [i16; 4],
    /// The touch pad's presses too short for a frame: the console's own buttons, not translated (`pulses` are the pad's).
    touch_pulses: u16,
    /// Over the game → FPS (`fps_line`), counted while the game runs.
    fps: pocket_ui::fps_line::Counter,
    /// Fast-forward and rewind, Linux's (`player_speed`, `play_speed`): HOME + R2, HOME + L2 held, HOME's tap.
    speed: player_speed::Speed,
    /// Last physical pause/chord button received ("BACK" or "HOME"), so the controls help card names the real key.
    pause_key: &'static str,
    /// External PSP memory stick bridge (`android_psp_memstick`): syncs `PSP/SAVEDATA` back on pause saves and teardown.
    psp_memstick: Option<pocket_ui::android_psp_memstick::PspMemstickBridge>,
    /// This game's lock (`save_copy::lock_game`) while it plays: a restore of its saves waits until it ends. Last, so it
    /// goes after the core has written its save.
    /// The only way to this game's Continue (`pocket_ui::moments`). It holds the game's save lock.
    session: pocket_ui::moments::Session,
    /// Drops after `session` and its lock so `PLAYER_ALIVE` flips false only once the `flock` is released.
    _live: LiveFlag,
}

/// How long a start waits for a restore of its game's saves (`save_copy::lock_game`). It waits on the GL thread, which
/// Android's `onPause` waits for: short, well under the 5 s of an unresponsive app.
const RESTORE_WAIT: Duration = Duration::from_secs(2);
/// What a row of the list menu's Options page does (`Player::list_option_rows`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum OptTarget {
    /// A row of the top page.
    Top(pause_options::Entry),
    /// One of the Picture page's rows (the player's picture lists in the Handheld view's words).
    /// A row of the Picture page: Linux's setting (`option_table`), by its key (`pause_options::picture_settings`).
    Picture(&'static str),
    /// Row `n` of `display_options` (an emulator option, Hold to toggle).
    Option(usize),
    /// One of the core's categories on the Emulator page: opens its page (Linux's `emu_menu::Entry::Category`).
    Category(usize),
    /// Row `n` of the cheats (`CheatMenu::rows`).
    Cheat(usize),
    /// Row `n` of the Controls page (`controls::ControlsPage::rows`).
    Control(usize),
}
/// Where a pad's hat stands, else its left stick.
fn hat_or_stick(axes: [f32; 4], hat: [f32; 2]) -> (f32, f32) {
    let one = |i: usize| if hat[i].abs() > 0.5 { hat[i] } else { axes[i] };
    (one(0), one(1))
}
/// PPSSPP's system files for the core in the APK, at every PSP start: after an update of the app the files of the version
/// before make way, and the player's own stay. The APK is only unpacked when the folder isn't of this app's version, or lacks
/// a file no game should start without. Only when there is still nothing under such a name after that, the game doesn't start:
/// an empty file is the player's, and a warning in the log.
fn prepare_psp_files(bios: &Path) -> Result<(), StartError> {
    let set = pocket_ui::platform::android::strings("pspAssetSet", &[]).unwrap_or_default();
    if !set.is_empty() && psp_system::holds(bios, &set) {
        return Ok(());
    }
    let missing = match pocket_ui::platform::android::strings("preparePspAssets", &[]) {
        Ok(folder) if folder.starts_with('/') => {
            let folder = Path::new(&folder);
            let id = if set.is_empty() { psp_system::set_id(folder) } else { set };
            let report = psp_system::install(folder, bios, &id, psp_system::Mode::Update);
            if let Err(e) = std::fs::remove_dir_all(folder) {
                log::warn!("PPSSPP system files: {} not removed: {e}", folder.display());
            }
            log::info!("PPSSPP system files: {} new, {} updated, {} of the player's, {} failed", report.added, report.replaced, report.kept.len(), report.failed.len());
            report.missing
        }
        error => {
            log::warn!("PPSSPP system files not unpacked: {error:?}");
            psp_system::missing_in(bios)
        }
    };
    if !missing.is_empty() {
        log::warn!("PPSSPP system files missing or empty: {}", missing.join(", "));
    }
    if psp_system::gone_in(bios).is_empty() {
        return Ok(());
    }
    Err("The emulator's files could not be prepared.".into())
}
impl Player {
    fn new(core_path: &str, rom: &str, system: String, key: String, title: String, light: bool, frozen: bool) -> Result<Self, StartError> {
        if key.len() != 16 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("Invalid game identity".into());
        }
        let data = pocket_ui::platform::data_dir();
        // Decode shared effects beside core loading, before the first visible-frame CRT hook.
        pocket_ui::ui_sound::start();
        // A restore bringing this game's saves back from the chosen folder holds its lock. The
        // core would start with no save and later write over what came back, so the start waits for it a moment, and
        // says so when it takes longer. Without the lock no game starts: a start that can't make it can't know.
        let save_lock = match pocket_ui::save_copy::lock_game(&data, &key, RESTORE_WAIT) {
            Ok(Some(lock)) => lock,
            Ok(None) => return Err(pocket_ui::save_copy::RESTORE_RUNNING.into()),
            // An import isn't finished with this game. The shelf finishes it, or asks (`App::import_first`).
            Err(e) if pocket_ui::save_import::ImportPending::of(&e).is_some() => return Err(e.to_string().into()),
            Err(e) => {
                log::warn!("player: no save lock for {key}: {e}");
                return Err(pocket_ui::save_trouble::START_FAILED.into());
            }
        };
        let saves = data.join("saves").join(&key);
        let states = data.join("states").join(&key);
        let downloaded_system = Path::new(core_path).parent().unwrap_or(Path::new("")).join("system");
        let bios = if system == "psp" && downloaded_system.join("PPSSPP").is_dir() {
            downloaded_system
        } else if matches!(system.as_str(), "gamecube" | "wii") && downloaded_system.join("dolphin-emu/Sys").is_dir() {
            downloaded_system
        } else {
            data.join("bios")
        };
        for path in [&saves, &states, &bios] {
            std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
        }
        // Not beside a downloaded core that brings files of its own.
        if system == "psp" && bios == data.join("bios") {
            prepare_psp_files(&bios)?;
        }
        let descriptor = pocket_ui::platform::android::string("gameDocumentFd");
        let document = if descriptor.is_empty() { None } else {
            use std::os::fd::FromRawFd;
            let fd = descriptor.parse::<i32>().ok().filter(|fd| *fd >= 0).ok_or_else(|| "The game's document could not be opened".to_string())?;
            let source = unsafe { std::fs::File::from_raw_fd(fd) };
            Some(pocket_ui::platform::android_content::DirectGame::new(source, &data.join("direct-content").join(&key), Path::new(rom).file_name().and_then(|n| n.to_str()).unwrap_or_default()).map_err(|e| e.to_string())?)
        };
        // The game as the shelf named it, for its cover (a game opened through a document plays from a copy's path).
        let shelf_rom = PathBuf::from(rom);
        let rom = document.as_ref().map_or(Path::new(rom), |d| d.path());
        let rom = rom.to_str().ok_or("Invalid ROM path")?;
        // DSperate, arqGBA and GBA DS keep their moments apart from the other cores' (`frozen_phone::namespace`).
        let base = pocket_ui::frozen_phone::namespace(&states.join(Path::new(rom).file_stem().unwrap_or_default()), &pocket_ui::frozen_phone::core_of(Path::new(core_path)));
        // A crashed session's Before load is gone at the next start, as in Linux's resume_moment.
        let undo = pocket_ui::slots::undo::Undo::new(&base);
        undo.clear();
        // The Picture, Controls (`ctl.*`) and Core Options (`opt.*`) as Linux keeps them (`game_settings`): a game from
        // the Handheld view reads and writes the view's files (its This game page shows the same), handed its effective
        // values; a Mobile game uses the player's own `game-settings`, keyed by the game's stable key.
        let launch: serde_json::Value = serde_json::from_str(&pocket_ui::platform::android::string("playerSettings")).unwrap_or_default();
        let handed: std::collections::BTreeMap<String, String> = launch["picture"].as_object().map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
        let (settings_dir, settings_rom, handed) = match (launch["settings_dir"].as_str(), launch["settings_rom"].as_str()) {
            (Some(dir), Some(game)) => (PathBuf::from(dir), PathBuf::from(game), handed),
            _ => {
                picture::migrate_old(&data, &system, &key);
                (data.clone(), PathBuf::from(&key), picture::mobile_start())
            }
        };
        // One-time atomic migration from legacy per-system `core-options/<system>[-core].json` into `game-settings`.
        let legacy_options = data.join("core-options").join(picture::legacy_core_options_name(&system, Path::new(core_path)));
        if picture::migrate_core_options(&settings_dir, &system, &legacy_options) {
            log::info!("player options: migrated legacy {} into game-settings", legacy_options.display());
        }
        let mut picture = picture::Settings::load(&settings_dir, &system, &settings_rom, handed).with_legacy_options(legacy_options);
        let core_name = pocket_ui::core_options::core_id(Path::new(core_path));
        let saved_opt_pairs = picture.core_options();
        let mut selected: Vec<(&str, &str)> = saved_opt_pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        // Layers 3 & 4: device-tier defaults + matched per-game compatibility profile (`game_profiles`).
        let tier = pocket_ui::device_tier::here();
        let caps = pocket_ui::game_profiles::Capabilities::here();
        let rom_id = pocket_ui::game_profiles::RomIdentity::from_rom_and_name(&system, Path::new(rom), &settings_rom, Some(&data));
        let resolved_profile = pocket_ui::game_profiles::resolve(&system, &core_name, &rom_id, tier, caps);
        if let Some(line) = resolved_profile.log_line(&core_name, &rom_id) {
            log::info!("{line}");
        }
        let mut recommended = resolved_profile.tier_owned_pairs();
        let game_profile = resolved_profile.game_owned_pairs();
        let profile_summary = resolved_profile
            .profile
            .filter(|_| !game_profile.is_empty())
            .map(|p| p.summary.to_string());
        // External PSP memory stick bridge: mirror plugins and HD textures from the ROM folder's `PSP/` tree into
        // app-private saves, offer `ppsspp_texture_replacement=enabled` in `recommended` when real textures exist,
        // and import missing or newer `PSP/SAVEDATA` files before PPSSPP boots.
        let psp_memstick = if system == "psp" && core_name == "ppsspp" {
            let mut candidates: Vec<&Path> = Vec::new();
            if let Some(s) = launch["settings_rom"].as_str() {
                candidates.push(Path::new(s));
            }
            candidates.push(shelf_rom.as_path());
            if document.is_none() {
                candidates.push(Path::new(rom));
            }
            pocket_ui::android_psp_memstick::PspMemstickBridge::discover(&candidates, &saves)
        } else {
            None
        };
        if let Some(bridge) = &psp_memstick {
            let report = bridge.sync_in();
            report.apply_recommended(&mut recommended);
            log::info!("{}", report.log_line(bridge.external_root()));
        }
        // Options → Picture → Resolution (N64, PSP, Dreamcast, PlayStation on a handheld measured for it): an explicit
        // choice wins over every other source; the handheld's default goes into `recommended` below saved `opt.*`.
        let scale = picture.start_resolution(pocket_ui::render_scale::here_for_core(&system, &core_name), Path::new(core_path));
        log::info!("resolution: class={:?} tier={:?} system={system} {}", pocket_ui::render_scale::here_class(), tier,
            scale.as_ref().map_or("untouched".to_string(), |s| format!("{} = {}{}", s.key, s.value, if s.first { " (chosen)" } else { " (this handheld's default)" })));
        if let Some(s) = &scale {
            if s.first {
                s.place(&mut selected);
            } else {
                s.place_recommended(&mut recommended);
            }
        }
        // Options → Picture → Mode 7 (Super Nintendo, `mode7_hd`): bsnes's HD Mode 7 at this handheld's factor, the row's
        // choice over a saved Emulator value; the rule pocket-core follows on Linux.
        let mode7_offer = pocket_ui::mode7_hd::here_for(&system);
        let mode7 = pocket_ui::mode7_hd::mode(mode7_offer, picture.values().get(pocket_ui::mode7_hd::KEY).map(String::as_str));
        let mode7_options = mode7_offer.map_or_else(Vec::new, |o| pocket_ui::mode7_hd::core_options(&core_name, mode7, o.scale));
        log::info!("mode 7: {mode7} ({} core options)", mode7_options.len());
        pocket_ui::mode7_hd::place(&mode7_options, &mut selected);
        // Options → Picture → Widescreen (Dreamcast, `dc_widescreen`): Flycast's patches or hack, the row's choice over a
        // saved Emulator value; the rule pocket-core follows on Linux.
        let (dc_ws_mode, dc_ws) = pocket_ui::dc_widescreen::for_start(&system, &core_name, picture.values().get(pocket_ui::dc_widescreen::KEY).map(String::as_str));
        log::info!("widescreen: {dc_ws_mode} ({} core options)", dc_ws.len());
        pocket_ui::dc_widescreen::place(&dc_ws, &mut selected);
        // A dual-screen game (DS, 3DS or GBA DS) that starts with a second display there: its screens stacked with no gap
        // from the first frame, over the saved layout, which stays saved for one screen (`ds_dual::place`).
        let split_at_start = pocket_ui::ds_dual::supports(&system, &core_name) && player_dual::chosen().is_some();
        if split_at_start {
            pocket_ui::ds_dual::place(&core_name, &mut selected);
            log::info!("player ds split: {core_name} starts with its screens stacked");
        }
        let dual = player_dual::Dual { core: core_name.clone(), options: pocket_ui::ds_dual::Override::started(split_at_start), ..Default::default() };
        // Settings → Playing → Console boot screen, as the handheld view hands it (`android_handheld::launch_settings`): a start
        // that loads no moment runs the console's own boot screen when the player's BIOS is in the private BIOS folder (Game check
        // copies it there), and names the file it needs when it isn't; pocket-core's rule on Linux (`boot_screen::for_start`).
        let patch_rom = launch["settings_rom"].as_str().map(Path::new).unwrap_or_else(|| Path::new(rom));
        let patch_data = launch["settings_dir"].as_str().map(Path::new).unwrap_or(data.as_path());
        let active_patches = pocket_ui::softpatch::active_patches(patch_data, patch_rom);
        let legacy_base = base;
        let base = pocket_ui::slots::apply_patch_key(legacy_base.clone(), &active_patches);
        // Every start settles the 0.9 hack beside the game first, the Original's too (`softpatch::legacy_stack`).
        let legacy_patches = pocket_ui::softpatch::legacy_stack(patch_rom);
        if !legacy_patches.is_empty() {
            let hack_base = pocket_ui::slots::apply_patch_key(legacy_base.clone(), &legacy_patches);
            let migrated = pocket_ui::softpatch::migrate_legacy_holding(patch_data, patch_rom, &core_name, &legacy_patches, Some(&saves), Some((&legacy_base, &hack_base)), None, Some(&save_lock));
            if migrated.saves_copied > 0 || migrated.states_copied > 0 {
                log::info!("softpatch: migrated {} saves and {} state files from pre-0.10 layout", migrated.saves_copied, migrated.states_copied);
            }
        }
        let boot_missing = match pocket_ui::boot_screen::for_start(&pocket_ui::boot_screen::Start {
            on: launch["boot_screen"].as_bool().unwrap_or(false),
            auto: &pocket_ui::slots::auto_path(&base),
            skip_resume: false,
            handed_over: false,
            core: &core_name,
            system: &system,
            rom: Path::new(rom),
            bios_dir: &bios,
        }) {
            pocket_ui::boot_screen::Boot::Screen(screen) => {
                pocket_ui::boot_screen::apply(&mut selected, screen);
                log::info!("console boot screen: on");
                None
            }
            pocket_ui::boot_screen::Boot::Missing(file) => Some(file),
            pocket_ui::boot_screen::Boot::NotHere => None,
        };
        let option_layers = pocket_ui::core_options::OptionLayers::for_android(
            &core_name,
            recommended,
            game_profile,
            selected.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        );
        // GLES PPSSPP can start its EmuThread during bootstrap or a state restore.
        // It inherits this thread's affinity at creation, so apply it before either.
        let mut placement = pocket_ui::core_pacing::Placement::of_this_device();
        if core_name == "ppsspp" && placement.fast().is_some_and(|cpus| cpus.len() == 1) {
            placement = pocket_ui::core_pacing::Placement::new(&[]);
        }
        // Some starts end this process, and the next one has to know why (`CoreSession::new`).
        pocket_ui::hw_render::starting(&data.join(VULKAN_NOTES), Path::new(core_path), &core_name, &key);
        if pocket_ui::state_policy::core_boots_on_its_own_thread(&core_name) {
            let (data, key) = (data.clone(), key.clone());
            pocket_ui::hw_render::until_it_shows(move |vulkan| {
                note_failed_start(&data, &key, pocket_ui::save_trouble::START_FAILED, if vulkan { VulkanNote::ThisCore } else { VulkanNote::None });
            });
        }
        let load: Loader = {
            let (core_path, rom, bios, saves, patches) = (PathBuf::from(core_path), PathBuf::from(rom), bios.clone(), saves.clone(), active_patches.clone());
            Box::new(move || Core::start(&core_path, &rom, &bios, &saves, &option_layers, &patches))
        };
        let mut core = CoreSession::start(&load)?;
        // What an import may replace here later: only what this player wrote, by its own notes (`save_import`).
        core.note_battery_saves(data.join(pocket_ui::save_import::NOTES).join(&key));
        if core_name == "ppsspp" && placement.fast().is_some_and(|cpus| cpus.len() > 1) {
            placement.keep(Instant::now());
        }
        log::info!("player placement: fast_cpus={}", placement.label());
        core.input_probe(pocket_ui::platform::android::string("diagnosticAudio") == "true");
        // This player keeps no Previous quit, so there is nothing to read of one before the first frame.
        let mut session = pocket_ui::moments::open(&base, &data, pocket_ui::moments::Rotates::in_player(true)).begin(pocket_ui::moments::PREV_WAIT).locked(save_lock);
        // Before the first resume: a core whose states are unsafe never sees one (`state_policy::core_no_states`). Only
        // length-bounded parsers may receive shorter raw states as they are. The pinned PPSSPP adapter ignores the
        // supplied length and reports a 128 MiB placeholder until its renderer is up: its states are padded to the size
        // asked now instead (`state_policy`). Before the first run, which already counts for a core that says itself when it
        // can have its moment.
        let core_id = pocket_ui::frozen_phone::core_of(Path::new(core_path));
        core.apply_state_policy(&core_id);
        let (initial_frame, _, av, geometry) = core.run(0);
        let initial_frame = core.delivered(initial_frame);
        core.apply_geometry_changes(av, geometry);
        // Frozen games: the file just copied decides, before the core sees a state. A moment for another file or core
        // isn't loaded and goes where it can't be lost; the start says so.
        let start = pocket_ui::frozen_phone::at_start_for_patches(&mut session, &base, Path::new(rom), &core_id, frozen, &active_patches);
        // Players 2 to 4 get a pad in the ports the core lists (couch co-op); a core with one port hears every pad as player 1.
        let mut pads = pocket_ui::android_pads::Pads::default();
        let plugged = core.plug_other_players(false); // plain pads, as player 1 has them here (no DualShock plugged on Android)
        pads.set_multiplayer(!plugged.is_empty());
        for line in &plugged { log::info!("player {line}"); }
        // RetroAchievements' Hardcore: the game starts from its in-game save, never from a state (`achievements::hardcore`).
        let hardcore = pocket_ui::achievements::hardcore::at_start(&data, &system, Path::new(rom));
        // The core has run its first frame, so it takes a state from here on, or says later that it does (`boot_turn`).
        let boot = core.boot(session.epochs());
        let without = launch["without_continue"].as_bool().unwrap_or(false);
        let moment_due = start.resume && !hardcore && !without && core.watched();
        let resume = if moment_due {
            Resume::Handed
        } else if start.resume && !hardcore && !without {
            core.resume(&mut session, &boot)
        } else {
            // The moment stays where it is until the next Quit: Hardcore, or the player chose to play without the
            // Continue that can't be protected now.
            if without { session.without() } else if start.resume { session.leave() }
            pocket_ui::libretro::Resume::NoState
        };
        // The shelf's look was fine and the card says no now. Whether the game goes on without the moment is the player's to
        // say, on the shelf: nothing of this start has been shown yet.
        if launch["pause_menu"].as_str() == Some("handheld") {
            if let Some(question) = pocket_ui::frozen::ask(resume, session.blocked()) {
                return Err(question.into());
            }
        }
        let mut note = start.note;
        // The handheld view's word for this start (`app_android::launch`: a swap, a save that didn't come from RomM).
        if let Some(n) = launch["start_note"].as_str().filter(|n| !n.trim().is_empty()) {
            note.insert(0, n.to_string());
        }
        if let Some(file) = boot_missing {
            note.push(pocket_ui::boot_screen::missing_note(file));
        }
        if hardcore && start.resume {
            note.push(pocket_ui::achievements::hardcore::STARTED_FRESH.into());
        }
        note.extend(pocket_ui::frozen_phone::after_resume(&base, resume, session.put_aside()));
        if let Some(message)=pocket_ui::ds::note_for_current(&base,&core_id) {note.push(message.into());}
        // Switched between arqGBA and another Game Boy core, or SwanStation and PCSX ReARMed: where the other moments are.
        if let Some(message)=pocket_ui::armgba::note_for_system(&system,&base,&core_id) {note.push(message.into());}
        if let Some(message)=pocket_ui::frozen_phone::swanstation_note_for_system(&system,&base,&core_id) {note.push(message);}
        if let Some(message) = play_cards::recovery_note(&core_id, resume) {note.push(message.into());}
        let mark = pocket_ui::frozen::Mark::new_for_patches(pocket_ui::frozen_phone::EMULATOR, &core_id, Path::new(rom), &active_patches, None);
        if document.is_some() {
            // The existing CRC identity has been checked and the core opened the original document.
            // The previous content directory contains only disposable GameCopy payload, never saves.
            let copy = data.join("content").join(&key);
            if copy.is_dir() {
                if let Err(error) = std::fs::remove_dir_all(&copy) { log::warn!("old content copy retained: {error}"); }
            }
            log::info!("content: direct core={} path={} copied_bytes=0", core_id, rom);
        }
        let voted = vote_frame_rate(core.av.timing.fps);
        let display_hz = display_refresh_hz();
        // Fast by the panel's modes, not only by a vote that went through: the first vote finds no surface when the game
        // starts before its window, and Java applies it later.
        let fast_panel = voted || display_hz >= pocket_ui::core_pacing::HIGH_REFRESH_HZ || pocket_ui::platform::android::string("fastPanel") == "true";
        let pacer = pocket_ui::core_pacing::Pacer::new(core.av.timing.fps, display_hz);
        let hint_target = pocket_ui::perf_hint::target_for_core(core.av.timing.fps, display_hz);
        let mut audio = pocket_ui::audio::Audio::open(core.av.timing.sample_rate, pocket_ui::audio::needs_jitter_reserve(&system));
        if let Some(audio) = &mut audio {
            audio.set_paced_timing(core.av.timing.sample_rate, core.av.timing.fps, display_hz);
            if matches!(resume, pocket_ui::libretro::Resume::NoState) { audio.reserve_startup(&system); }
        }
        if audio.is_none() {
            return Err("AAudio output unavailable".into());
        }
        let options = core.options_snapshot().1;
        picture.sync_core_colour(&options);
        core.frontend_current();
        let shared = core.hw.as_ref().is_some_and(|hw| hw.shared());
        let mut gfx = Graphics::new(shared)?;
        if let Some(hw) = core.hw.as_ref().filter(|_| !gfx.can_sample_shared()) {
            hw.use_cpu_capture();
        }
        log::info!(
            "pocket-core in-app: {} {} fps={} sample_rate={} hw=\"{}\" resume={resume:?}",
            core.name,
            core.version,
            core.av.timing.fps,
            core.av.timing.sample_rate,
            core.hw.as_ref().map_or("software", |hw| hw.renderer_label()),
        );
        // Linux's picture pass needs the console's native lines and whether a 3D core renders above them (scanlines).
        gfx.system = system.clone();
        gfx.core = dual.core.clone();
        gfx.upscaled_3d = core.hw.is_some();
        let now = Instant::now();
        let resumed_frame = if matches!(resume, pocket_ui::libretro::Resume::Resumed | pocket_ui::libretro::Resume::ResumedAgain) {
            let (frame, _, av, geometry) = core.run(0);
            let delivered = core.delivered(frame);
            core.apply_geometry_changes(av, geometry);
            delivered
        } else {
            None
        };
        let (hw_picture, cpu_frame, cpu_frame_seq, frame) = match resumed_frame.or(initial_frame) {
            Some(DeliveredPicture::Shared(picture)) => (Some(picture), None, 0, None),
            Some(DeliveredPicture::Cpu(frame)) => (None, Some(frame), 1, None),
            None => (None, None, 0, None),
        };
        if let Err(error) = pocket_ui::timeline::migrate_android(&base) { log::warn!("Earlier migration deferred: {error}"); }
        let mut timeline = pocket_ui::timeline::Timeline::noting(session.captures());
        if picture.earlier_on(&system) {
            if let Some(started) = session.origin() {
                // Non-blocking: let the background writer copy the auto-resume state while Frame 1 starts;
                // `save_auto`, `refresh_earlier` and shutdown wait before overwriting or listing.
                timeline.submit_copy(&base, pocket_ui::timeline::Kind::Started, &started,
                    &pocket_ui::slots::preview_path(&pocket_ui::slots::auto_path(&base)));
            }
        }
        let filled_slots = std::array::from_fn(|i| pocket_ui::slots::state_path(&base, i).is_file());
        let cur = pause_list::Cursors::open(&filled_slots, pocket_ui::slots::last_loaded_slot(&data, &system, &key));
        let kept = pocket_ui::frozen_phone::kept(&base);
        let slot_icon = pocket_ui::system_art::get(&system).map(|sprite| sprite.fitted(26, 26));
        let sounds = pocket_ui::ui_sound::Config::load(&data);
        let control_names: Vec<_> = core.described_inputs().into_iter().map(|t| pocket_ui::controls::Target{id:t.id,label:t.label}).collect();
        if let Err(e)=play_cards::remember_names(&data,&key,&control_names) {log::warn!("Could not remember core button names: {e}");}
        let zoom = play_cards::Zoom::new(&system);
        // RetroAchievements, when an account is signed in: everything slow runs on the session's own threads.
        let ra = player_achievements::Achievements::start(&data, &system, Path::new(rom), &key, &core, hardcore);
        let no_states = pocket_ui::state_policy::core_no_states(&core_id).filter(|_| core.states_off());
        // A fresh boot shows the start view with the cover the shelf shows: the Handheld view keeps covers in its own
        // folder, keyed by its path of the game.
        let opening = matches!(resume, Resume::NoState | Resume::Handed).then(|| {
            let mut places = vec![(data.clone(), shelf_rom.clone()), (data.clone(), PathBuf::from(rom))];
            if let (Some(dir), Some(game)) = (launch["settings_dir"].as_str(), launch["settings_rom"].as_str()) {
                places.insert(0, (PathBuf::from(dir), PathBuf::from(game)));
            }
            player_video::Opening::with_cover(player_video::launch_cover(&places, &system, 1200))
        });
        let mut speed = player_speed::Speed::with_centre_pause(pocket_ui::handheld_profile::current().centre_pause_key);
        speed.set_config(picture.hotkeys);
        Ok(Self {
            ra,
            ra_lines: Vec::new(),
            ra_read: None,
            core,
            audio,
            gfx,
            text: Text::builtin().following_font(),
            pixels: vec![],
            overlay_size: None,
            overlay_empty: false,
            pad_band: None,
            touch_visible: pocket_ui::platform::android::string("hasGamepad") != "true",
            cpu_frame,
            cpu_frame_seq,
            frame,
            hw_picture,
            paint_wait_us: Vec::new(),
            paint_cpu_us: Vec::new(),
            game_area: None,
            pad_extent: None,
            window: (0, 0),
            stylus_finger: None,
            stylus: Default::default(),
            touch_reveal: Default::default(),
            title,
            album: pocket_ui::album::Camera::start(&data.join("handheld"), &system, Path::new(rom), pocket_ui::album::on(&data.join("handheld"))),
            album_ring: std::collections::VecDeque::new(),
            // A game Android hands over as a document (the Mobile view's) has no file name of its own here: its title then.
            rom_stem: if rom.starts_with("content:") || rom.starts_with("/proc/") { String::new() } else { Path::new(rom).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() },
            system,
            base,
            data,
            key,
            mark,
            game_path: PathBuf::from(rom),
            core_id,
            load,
            moment_due,
            reminder_due: None,
            quit_unsaved: None,
            _document: document,
            note,
            note_until: None,
            mystery_trial_secs: launch["mystery_trial_secs"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0),
            mystery_started: Instant::now(),
            mystery_nudged: false,
            level_bar: None,
            battery_close: false,
            note_area: Area::new(0, 0, 0, 0),
            card_area: Area::new(0, 0, 0, 0),
            card_label: String::new(),
            first_frame: false,
            opening,
            paused: false,
            resumed: matches!(resume, pocket_ui::libretro::Resume::Resumed | pocket_ui::libretro::Resume::ResumedAgain),
            suspended: false,
            menu_at_suspend: false,
            control_names,
            hold_button: None,
            brightness: None,
            night_volume: pocket_ui::audio::night_step(),
            headphone_pause: pocket_ui::audio::headphone_pause(),
            held: Default::default(),
            ds_pad: Default::default(),
            dual,
            haptics: false,
            text_size: Default::default(),
            last_font_scale: 0.0,
            reminder: None,
            zoom,
            zoom_fingers: HashMap::new(),
            zoom_distance: None,
            crt_started: None,
            crt_done: false,
            light,
            menu: Menu::Pause,
            row: 0,
            cur,
            filled_slots,
            kept,
            undo,
            slot_icon,
            sounds,
            sounds_muted: false,
            game_muted: false,
            silence: Vec::new(),
            message: String::new(),
            quit: false,
            picture,
            options,
            buttons: 0,
            pulses: 0,
            pressed_as: std::collections::HashMap::new(),
            key_device: i32::MIN,
            key_uptime_ms: 0,
            stick_buttons: 0,
            triggers: Default::default(),
            pads,
            arrangement: Default::default(),
            last_given: [0; 4],
            menu_pad: Default::default(),
            hat_repeat: Default::default(),
            clock: Instant::now(),
            menu_drag: None,
            swallow: None,
            scroll: 0,
            scroll_max: 0,
            advanced_open: false,
            dp: 2.2,
            dpad: None,
            scroll_base: 0,
            dragging: false,
            slot_arrows: [Area::new(0, 0, 0, 0); 2],
            pad_places: vec![],
            pad_anchor: None,
            option_arrows: vec![],
            fingers: HashMap::new(),
            controls: vec![],
            menu_button: Area::new(0, 0, 1, 1),
            hits: vec![],
            semantics: String::new(),
            top: 0,
            view: (0, 0, 1, 1),
            logical: (1, 1),
            pacer,
            pacing: Default::default(),
            placement,
            hint: pocket_ui::perf_hint::Hint::new(hint_target),
            display_hz,
            frames: 0,
            video_frames: 0,
            picture_gen: 1,
            diagnostic_buttons_seen: 0,
            last_flush: now,
            fast_panel,
            rate_checked: now,
            rate_watch_until: now + Duration::from_secs(3),
            save_trouble: None,
            moment_failed: false,
            no_states,
            timeline,
            timeline_paused: None,
            cheats: None,
            list_menu: false,
            list_sel: 0,
            earlier_row: Default::default(),
            previews: HashMap::new(),
            shaped_frame: None,
            list_hits: Vec::new(),
            list_hint_hits: Vec::new(),
            from_options: false,
            nav: Default::default(),
            option_categories: Vec::new(),
            profile_summary,
            disc_row: None,
            last_ok: false,
            live: Default::default(),
            live_key: None,
            live_pending: false,
            live_tries: 0,
            density: 1.0,
            game_view: (0, 0, 1, 1),
            list_zoom: None,
            zoom_shot: None,
            saving: None,
            saving_said: String::new(),
            saving_click: false,
            ach_sel: 0,
            // Filled from the game's own file at the start (`nativeCreate`).
            pad_page: pocket_ui::controls::ControlsPage { mapping: pocket_ui::controls::Mapping::defaults(""), targets: Vec::new(), system: String::new(), browse: None },
            axes: [0; 4],
            touch_pulses: 0,
            asked: Default::default(),
            fps: Default::default(),
            speed,
            pause_key: "BACK",
            psp_memstick,
            recovery_required: false,
            kids_mode: false,
            slot_confirm: None,
            session,
            _live: LiveFlag::claim(),
        })
    }
    fn apply_av_geometry(&mut self, av: Option<pocket_ui::libretro::AvInfo>, geometry: Option<pocket_ui::libretro::Geometry>) {
        if let Some(av) = av {
            // A rate that is no number gets no vote (the pacer keeps the one before, `Pacer::set_rates`).
            if self.fast_panel && av.timing.fps.is_finite() && av.timing.fps != self.core.av.timing.fps {
                vote_frame_rate(av.timing.fps);
                self.rate_watch_until = Instant::now() + Duration::from_secs(3);
            }
            self.pacer.set_rates(av.timing.fps, self.display_hz);
            self.hint.retarget(pocket_ui::perf_hint::target_for_core(av.timing.fps, self.display_hz));
            if let Some(audio) = &mut self.audio {
                audio.set_paced_timing(av.timing.sample_rate, av.timing.fps, self.display_hz);
            }
        }
        self.core.apply_geometry_changes(av, geometry);
        if self.core.hw.as_ref().is_some_and(|hw| hw.is_broken()) {
            self.hw_picture = None;
            self.picture_gen = self.picture_gen.wrapping_add(1).max(1);
        }
    }

    fn accept_picture(&mut self, frame: Option<pocket_ui::libretro::Frame>) {
        let delivered = self.core.delivered(frame);
        if delivered.is_some() {
            pocket_ui::hw_render::it_shows();
        }
        // The game's own boot isn't what this start goes on with: the start view stays until that is decided.
        if self.start_open() && self.opening.is_some() {
            return;
        }
        match delivered {
            Some(DeliveredPicture::Shared(picture)) => {
                self.hw_picture = Some(picture);
                self.cpu_frame = None;
                self.gfx.shared_picture_changed();
                self.frame = None;
            }
            Some(DeliveredPicture::Cpu(frame)) => {
                self.hw_picture = None;
                // The frame shown before goes back to the core for its next one (`Core::recycle`).
                let shown_before = self.cpu_frame.replace(frame);
                self.core.recycle(shown_before, Vec::new());
                self.cpu_frame_seq = self.cpu_frame_seq.wrapping_add(1).max(1);
                self.frame = None;
            }
            None => return,
        }
        self.video_frames += 1;
        self.picture_gen = self.picture_gen.wrapping_add(1).max(1);
    }

    /// Cache the same game picture for the pause sheet, previews and screenshots.
    fn capture_picture(&mut self) {
        if self.frame.is_none() {
            if let Some((hw, picture)) = self.core.hw.as_ref().zip(self.hw_picture) {
                self.frame = Some(player_video::image(hw.capture(picture)));
            } else if let Some(frame) = self.cpu_frame.as_ref() {
                self.frame = Some(player_video::image_ref(frame));
            }
        }
    }

    fn state(&mut self, path: &Path) -> Result<(), String> {
        if let Some(line) = self.no_states { return Err(line.into()); }
        if self.recovery_required { return Err(moments::RECOVERY_MESSAGE.into()); }
        if !self.core.may_report() { return Err(pocket_ui::save_trouble::STILL_STARTING.into()); }
        self.capture_picture();
        let bytes = self.core.save_state().ok_or("This core could not save its state")?;
        // A slot. The Continue has its own way (`moment`), which doesn't write over what is there.
        if pocket_ui::moments::is_guarded(path) { return Err(format!("{} is not a slot", path.display())); }
        if let Err(error) = pocket_ui::state_file::write(path, &bytes) {
            self.note_save_trouble(Some(pocket_ui::save_trouble::Trouble::of(&error)));
            return Err(error.to_string());
        }
        // The save's own picture, or none: a picture an earlier save left there would show another moment.
        let preview = pocket_ui::slots::preview_path(path);
        let painted = match &self.frame {
            Some(image) => png(&preview, image).map_err(|error| log::warn!("Saved moment without preview: {error}")).is_ok(),
            None => false,
        };
        if !painted {
            let _ = std::fs::remove_file(&preview);
        }
        self.session.captures().note(path, &bytes);
        self.refresh_slots();
        log::info!("player state saved: {} bytes={}", path.display(), bytes.len());
        // The frame's power light flashes once for a save, as on Linux (frames without a light ignore it).
        self.gfx.flash_frame_light();
        Ok(())
    }
    /// The running state with its picture becomes Continue, read back from the card (`moments::Session::save`), or the one
    /// before it stays.
    fn moment(&mut self, battery_unsaved: bool) -> Result<(), String> {
        use pocket_ui::resume_gate::MomentSaved;
        let failed = |player: &mut Player, trouble: Option<pocket_ui::save_trouble::Trouble>| {
            if trouble.is_some() {
                player.note_save_trouble(trouble);
            }
            Err(pocket_ui::save_trouble::MOMENT_FAILED.to_string())
        };
        let boot = self.core.boot(self.session.epochs());
        let attempt = match self.session.attempt(&boot) {
            Ok(a) => a,
            Err((_, why)) => {
                log::warn!("player moment: the older one couldn't be put away: {}", why.as_ref().map_or_else(String::new, |w| w.to_string()));
                return failed(self, why.map(|w| w.trouble()));
            }
        };
        self.capture_picture();
        let Some(bytes) = self.core.save_state() else {
            log::warn!("player moment: the core gave no state");
            return failed(self, None);
        };
        let picture = self.frame.as_ref().and_then(|image| encode(image).map_err(|error| log::warn!("Saved moment without preview: {error}")).ok());
        let done = match pocket_ui::moments::Packed::new(&bytes, picture) {
            Ok(new) => self.session.save(attempt, &boot, new.battery_unsaved(battery_unsaved)),
            Err(error) => return failed(self, Some(pocket_ui::save_trouble::Trouble::of(&error))),
        };
        self.refresh_slots();
        if done.saved() != MomentSaved::Written {
            return failed(self, done.trouble());
        }
        log::info!("player moment saved: bytes={}", bytes.len());
        // The frame's power light flashes once for a save, as on Linux (frames without a light ignore it).
        self.gfx.flash_frame_light();
        Ok(())
    }
    /// Each frame: the album's camera gets its picture when it found a moment, and a copy every 2 s is kept for it.
    fn album_frame(&mut self) {
        let Some(cam) = self.album.as_ref() else { return };
        if !cam.armed() {
            return;
        }
        let now = Instant::now();
        let wants_picture = cam.wants_picture();
        let keep = self.album_ring.back().is_none_or(|(t, _)| now.duration_since(*t) >= Duration::from_secs(2));
        if keep || (wants_picture && self.album_ring.is_empty()) {
            self.capture_picture();
        }
        if wants_picture {
            if let Some((cam, picture)) = self.album.as_ref().zip(self.album_picture(now)) {
                cam.picture(picture);
            }
        }
        if keep {
            if let Some(f) = self.frame.clone() {
                self.album_ring.push_back((now, f));
                while self.album_ring.len() > 5 {
                    self.album_ring.pop_front();
                }
            }
        }
    }

    /// The picture for a moment: the game about 4 s before (before its save menu opened), else the oldest kept, else now.
    fn album_picture(&self, now: Instant) -> Option<pocket_ui::album::Picture> {
        let kept = self.album_ring.iter().rev().find(|(t, _)| now.duration_since(*t) >= Duration::from_secs(4)).or(self.album_ring.front());
        kept.map(|(_, f)| f.clone()).or_else(|| self.frame.clone()).map(pocket_ui::album::Picture::Image)
    }

    /// The game ends (or the app goes): the camera compares the save written now and keeps its photo first.
    fn album_finish(&self) {
        let Some(cam) = self.album.as_ref() else { return };
        let now = Instant::now();
        cam.finish(self.core.sram_written(), || self.album_picture(now), Duration::from_millis(1500));
    }

    /// The save of a quit, a suspend or an end from outside. An error: what was played is not on the card, and the shelf hears
    /// so should the game end now (`report_moment`). That goes for a save that is there and couldn't be read as well.
    fn automatic(&mut self) -> Result<Left, String> {
        let notice = pocket_ui::platform::data_dir().join("player-save-error");
        if self.recovery_required {
            pocket_ui::save_trouble::report_moment(&notice, false, self.save_trouble);
            return Err(moments::RECOVERY_MESSAGE.into());
        }
        // A moment on its way into the core: the core runs on from it first, or never will.
        if self.core.handed() {
            let resume = self.core.settle_now(&mut self.session);
            self.start_decided(resume);
        }
        // Nothing was played yet: everything on the card is still the right one, and asking the core for a state now can hang it.
        if self.nothing_played() {
            return Ok(Left::Unplayed);
        }
        let path = pocket_ui::slots::auto_path(&self.base);
        // The battery save first, so the state is never older than it (`Core::resume`), as pocket-core's exit does.
        self.capture_picture();
        let battery = self.core.write_sram();
        self.sync_psp_memstick_out();
        self.album_finish();
        if let Some(mark) = self.mark.as_ref().filter(|_| self.no_states.is_none()) {
            pocket_ui::frozen_phone::write_mark(&self.base, mark);
        }
        self.note_save_trouble(battery.err().or(self.core.save_trouble()));
        // States off: the battery save is all there is to keep, and the next start begins the game afresh.
        if self.no_states.is_some() {
            self.moment_failed = false;
            self.overlay_size = None;
            return battery.map(|()| Left::Saved).map_err(|e| e.line().to_string());
        }
        // Finish any pending session-start copy reading `auto_path` before overwriting it.
        self.timeline.wait();
        let unsaved = self.core.newer_than_card(battery);
        let moment = self.moment(unsaved);
        if moment.is_ok() {
            if self.picture.earlier_on(&self.system) && self.timeline.due() {
                self.timeline.submit_copy(&self.base, pocket_ui::timeline::Kind::Every, &path, &pocket_ui::slots::preview_path(&path));
            }
        }
        let result = moment.and_then(|()| battery.map_err(|e| e.line().to_string()));
        self.moment_failed = result.is_err();
        self.overlay_size = None;
        pocket_ui::save_trouble::report_moment(&notice, result.is_ok(), self.save_trouble);
        result.map(|()| Left::Saved)
    }
    /// Save & quit's save, and the way back to the shelf when there is nothing left to lose. An error keeps the game open, with
    /// everything as it was.
    fn save_and_quit(&mut self) -> Result<(), String> {
        let left = self.automatic()?;
        self.quit = true;
        self.audio.take();
        self.leave_last_picture(left == Left::Saved);
        Ok(())
    }
    /// Quit without saving, chosen in the menu after Save & quit failed there: the game's own save is still written if the card
    /// takes it, and the next start goes on from the moment this one did.
    fn quit_without_saving(&mut self) {
        let battery = self.core.write_sram();
        self.sync_psp_memstick_out();
        self.album_finish();
        self.timeline.wait();
        self.note_save_trouble(battery.err().or(self.core.save_trouble()));
        self.session.give_back();
        pocket_ui::save_trouble::report_moment(&pocket_ui::platform::data_dir().join("player-save-error"), self.save_trouble.is_none(), self.save_trouble);
        log::info!("player quits without saving");
        self.quit = true;
        self.audio.take();
        self.leave_last_picture(false);
    }
    /// Whether what this start goes on from is still open.
    fn start_open(&self) -> bool {
        self.moment_due || self.core.handed()
    }
    /// Nothing was played: the start's moment waits for the core, no part of it is in there.
    fn nothing_played(&self) -> bool {
        self.moment_due && !self.core.handed() && !self.core.needs_fresh()
    }
    /// After the frames of a refresh: a core that says itself how far it is gets its moment, runs on from it, or never will.
    fn boot_turn(&mut self) {
        if !self.core.watched() { return; }
        // The core's context is current until something is painted.
        let core: &mut Core = &mut self.core;
        match pocket_ui::frozen_phone::start_turn(core, &mut self.session, &mut self.moment_due, Instant::now()) {
            StartTurn::Going => {}
            StartTurn::Decided(resume) => self.start_decided(resume),
            // The game or the core ended itself. Its files are as they were.
            StartTurn::Died => self.leave_core(),
        }
        if self.core.needs_fresh() && !self.quit {
            self.start_again(Again::Refused);
        }
    }
    /// What became of the start's moment, for a core that got it while it ran. Nothing about it is told or shown before.
    fn start_decided(&mut self, resume: Resume) {
        self.moment_due = false;
        self.opening = None;
        self.overlay_size = None;
        log::info!("player resume={resume:?}");
        if self.list_menu {
            // Whether the game goes on without the moment is the player's to say, on the shelf.
            if let Some(question) = pocket_ui::frozen::ask(resume, self.session.blocked()) {
                pocket_ui::save_trouble::report_start_failed(&pocket_ui::platform::data_dir().join("player-start-error"), &question);
                self.quit = true;
                self.audio.take();
                return;
            }
        }
        self.resumed = matches!(resume, Resume::Resumed | Resume::ResumedAgain);
        self.note.extend(pocket_ui::frozen_phone::after_resume(&self.base, resume, self.session.put_aside()));
        if let Some(message) = play_cards::recovery_note(&self.core_id, resume) { self.note.push(message.into()); }
        self.note_until = None;
        // The boot belongs to another timeline than the moment.
        self.speed.forget();
        if let Some(ra) = &mut self.ra { ra.reset(); }
        self.refresh_slots();
        if self.resumed {
            if self.picture.earlier_on(&self.system) {
                if let Some(started) = self.session.origin() {
                    self.timeline.submit_copy(&self.base, pocket_ui::timeline::Kind::Started, &started, &pocket_ui::slots::preview_path(&pocket_ui::slots::auto_path(&self.base)));
                }
            }
            self.reminder = self.reminder_due.take();
        }
    }
    /// A new instance of the core, for the same game under the same lock: this one can't go on, or can't be reset. Nothing is
    /// saved between the decision and the new start.
    fn start_again(&mut self, how: Again) {
        log::info!("player starts the core again: {how:?}");
        self.audio.take();
        self.timeline.wait();
        pocket_ui::rumble::stop();
        self.core.finish_writes();
        if self.core.calm() != Calm::Proven {
            self.leave_core();
        }
        match how {
            // Everything this start could go on from stays, out of the next one's way.
            Again::Refused => { let _ = self.session.set_all_aside(); }
            // The Continue stays until the next Quit.
            Again::Over => self.session.leave(),
        }
        self.session.epochs().raise();
        self.moment_due = false;
        // They read the core's memory.
        let hardcore = self.hardcore();
        let signed_in = self.ra.take().is_some();
        self.hw_picture = None;
        self.cpu_frame = None;
        self.disc_row = None;
        let options = self.core.options_snapshot().1;
        if let Err(e) = self.core.again(&*self.load) {
            // Without a core there is no game to go back to.
            end_failed_start(&self.data, &self.key, e);
        }
        hw_render::before_any_end(self.left());
        for o in &options { self.core.set_option(&o.key, &o.current); }
        self.core.note_battery_saves(self.data.join(pocket_ui::save_import::NOTES).join(&self.key));
        self.core.apply_state_policy(&self.core_id);
        self.pads.set_multiplayer(!self.core.plug_other_players(false).is_empty());
        if let Some(cheats) = &self.cheats { self.core.set_cheats(&cheats.codes()); }
        if signed_in {
            self.ra = player_achievements::Achievements::start(&self.data, &self.system, &self.game_path, &self.key, &self.core, hardcore);
        }
        self.resumed = false;
        self.moment_failed = false;
        self.speed.forget();
        self.held = Default::default();
        self.buttons = 0;
        self.core.set_analog([0; 4]);
        let av = self.core.core.av;
        self.pacer.set_rates(av.timing.fps, self.display_hz);
        if !self.paused {
            self.audio = pocket_ui::audio::Audio::open(av.timing.sample_rate, pocket_ui::audio::needs_jitter_reserve(&self.system));
            if let Some(audio) = &mut self.audio {
                audio.set_paced_timing(av.timing.sample_rate, av.timing.fps, self.display_hz);
            }
        }
        self.refresh_slots();
        self.overlay_size = None;
        self.core.frontend_current();
    }
    /// The core can't be taken down (it ended itself, hangs, or lost its context): everything of the player ends first, what was
    /// copied out of the core reaches the card and the launcher's note, then the process goes. The save lock is held until then.
    fn leave_core(&mut self) -> ! {
        log::warn!("player: the core is left as it is, the process ends");
        self.audio.take();
        self.timeline.wait();
        pocket_ui::rumble::stop();
        drop(self.ra.take());
        self.core.finish_writes();
        self.sync_psp_memstick_out();
        if self.quit {
            // Said already (`automatic`, `quit_without_saving`, `start_decided`).
        } else if self.start_open() {
            pocket_ui::save_trouble::report_start_failed(&pocket_ui::platform::data_dir().join("player-start-error"), pocket_ui::save_trouble::START_FAILED);
        } else if !self.suspended {
            no_moment_kept();
        }
        note_saves(&self.key);
        end_stuck_core()
    }
    /// What brings everything that was written for this game where it belongs, without a call into the core: the writes handed over
    /// on the card, the PSP's saves in the player's folder, the launcher's note.
    fn left(&self) -> impl Fn() + Send + Sync + 'static {
        let (rest, bridge, key) = (self.core.core.writes_left(), self.psp_memstick.clone(), self.key.clone());
        move || {
            rest.wait();
            if let Some(bridge) = &bridge {
                let report = bridge.sync_out();
                log::info!("{}", report.log_line(bridge.external_root()));
            }
            note_saves(&key);
        }
    }
    fn sync_psp_memstick_out(&self) {
        if let Some(bridge) = &self.psp_memstick {
            let report = bridge.sync_out();
            log::info!("{}", report.log_line(bridge.external_root()));
        }
    }
    fn note_save_trouble(&mut self, now: Option<pocket_ui::save_trouble::Trouble>) {
        if self.save_trouble != now {
            self.save_trouble = now;
            self.overlay_size = None;
            pocket_ui::save_trouble::publish_to(&pocket_ui::platform::data_dir().join("player-save-trouble"), now);
        }
    }
    /// Hardcore's rules hold for this game now (`player_achievements::Achievements::hardcore`).
    fn hardcore(&self) -> bool {
        self.ra.as_ref().is_some_and(|r| r.hardcore())
    }
    fn load(&mut self, path: &Path) -> Result<(), String> {
        // Every load comes here (Load, Earlier): none in Hardcore, none for a core without states.
        if self.hardcore() {
            return Err(pocket_ui::achievements::hardcore::NO_LOAD.into());
        }
        if let Some(line) = self.no_states {
            return Err(line.into());
        }
        if !self.core.may_report() && !self.recovery_required {
            return Err(pocket_ui::save_trouble::STILL_STARTING.into());
        }
        // The Continue gets its mark first, as at a start: another program's could be there by now.
        let handover = self.session.before_load(path).map_err(|why| {
            log::warn!("player load: {}: {why}", path.display());
            pocket_ui::frozen_phone::UNPROTECTED.to_string()
        })?;
        let bytes = pocket_ui::state_file::read(path).map_err(|e| e.to_string())?;
        self.capture_picture();
        let loaded_picture = pocket_ui::image::load_png(&pocket_ui::slots::preview_path(path));
        let result = if self.recovery_required { moments::recover(&mut self.core, &bytes) }
        else { self.undo.load(&mut self.core, &bytes, |preview| {
            if let Some(image) = &self.frame {
                let _ = png(preview, image);
            }
        }) };
        handover.done(result.is_ok());
        if let Err(error) = result {
            self.recovery_required |= error.recovery;
            if error.recovery {
                self.refresh_slots();
                self.menu = Menu::Recovery;
                self.note = vec![error.message.clone()];
                self.scroll = 0;
            }
            return Err(error.message);
        }
        self.refresh_slots();
        self.recovery_required = false;
        // The loaded moment can't unlock anything by itself: achievements wait for the game to move on.
        if let Some(ra) = &mut self.ra { ra.reset(); }
        // Rewind's history is the past of the game left, not of the moment loaded (pocket-core clears it too).
        self.speed.forget();
        self.core.set_analog([0; 4]);
        self.stylus.clear();
        self.stylus_finger = None;
        self.core.set_pointer(None);
        // The last visible image stays behind the menu until the new state delivers a frame.
        self.hw_picture = None;
        if let Some(image) = loaded_picture {
            self.cpu_frame = None;
            self.frame = Some(std::sync::Arc::new(image));
            self.picture_gen = self.picture_gen.wrapping_add(1).max(1);
        }
        self.held = Default::default();
        self.buttons = 0;
        self.fingers.clear();
        self.pulses = 0;
        self.touch_pulses = 0;
        log::info!("player state loaded: {}", path.display());
        Ok(())
    }
    /// The low-battery guard's news (`player_battery`), as pocket-core acts on Linux's: the warning in the pill over the
    /// game (shown when the menu closes if it is open), and at the critical level "Battery empty. Saving…" for one frame,
    /// then Save & quit's way back to the shelf. A save that fails keeps the game open with the failure said: closing
    /// then would lose the progress the player can still save by hand.
    fn battery(&mut self) {
        if self.battery_close {
            self.battery_close = false;
            // Read now: a charger plugged in since the critical reading (up to 30 s old) keeps the game open.
            let fresh = pocket_ui::low_battery::parse_android(&pocket_ui::platform::android::string("batteryLevel"));
            if !pocket_ui::low_battery::still_switch_off(fresh) {
                log::info!("player battery: a charger came after the critical reading; the game stays open");
                // "Battery empty. Saving…" no longer holds; the guard asks again should the charger go.
                if self.note.iter().any(|line| line == pocket_ui::low_battery::EMPTY_TEXT) {
                    self.note.clear();
                    self.note_until = None;
                    self.overlay_size = None;
                }
                player_battery::rearm();
                return;
            }
            log::info!("player battery: empty, saving and closing");
            if self.recovery_required { self.quit = true; self.audio.take(); self.leave_last_picture(false); return; }
            match self.save_and_quit() {
                Ok(()) => {}
                Err(e) => {
                    log::error!("player battery: save failed, the game stays open: {e}");
                    // Over the game in the pill, and in the pause menu's own line when it is open (the pill shows only
                    // over a running game), as Save & quit says it.
                    self.message = said(e, pocket_ui::save_trouble::MOMENT_FAILED);
                    self.last_ok = false;
                    self.note = vec![self.message.clone()];
                    // Zoom and the achievements list paint no message line: back to the menu's page that
                    // does, as B would go there.
                    if matches!(self.menu, Menu::Zoom | Menu::Achievements) {
                        self.menu = Menu::Pause;
                        self.scroll = 0;
                        self.zoom_fingers.clear();
                    }
                    self.note_until = None;
                    self.overlay_size = None;
                }
            }
            return;
        }
        // No look at `suspended`: that is also set by a lost audio focus while the game stays on screen in its pause
        // menu (emulator, 26.11.: Critical(2) waited there and nothing was saved). In the background no frame runs at all.
        let Some(alert) = player_battery::take() else { return };
        let line = match pocket_ui::low_battery::player_act(alert) {
            pocket_ui::low_battery::PlayerAct::Say(line) => line,
            pocket_ui::low_battery::PlayerAct::SaveAndClose => {
                self.battery_close = true;
                // The saying frame is drawn now; the next one acts.
                let _ = pocket_ui::platform::android::strings("wakeFrame", &[]);
                pocket_ui::low_battery::EMPTY_TEXT.to_string()
            }
        };
        self.note = vec![line];
        self.note_until = None;
        self.overlay_size = None;
    }
    /// Save & quit: the launcher's way back gets the game's last picture (the auto state's preview, just written) and
    /// where it stood on the screen (`eject::LastPicture`). The time is the quit's, for its measurement in the log.
    fn leave_last_picture(&self, saved: bool) {
        self.undo.clear();
        log::info!("quit: saved={saved} at {:.1}", pocket_ui::platform::android::monotonic_ms());
        let preview = pocket_ui::slots::preview_path(&pocket_ui::slots::auto_path(&self.base));
        let (left, _, vw, vh) = self.view;
        let (lw, lh) = (self.logical.0.max(1) as f32, self.logical.1.max(1) as f32);
        // The game's rectangle is in the overlay's logical pixels; the view starts `top` down from the window's top.
        let rect = self.game_area.map(|a| {
            let (kx, ky) = (vw as f32 / lw, vh as f32 / lh);
            (left + (a.x as f32 * kx).round() as i32, self.top + (a.y as f32 * ky).round() as i32, (a.w as f32 * kx).round() as i32, (a.h as f32 * ky).round() as i32)
        });
        let note = pocket_ui::eject::LastPicture {
            key: self.key.clone(),
            picture: (saved && self.frame.is_some() && preview.is_file()).then_some(preview),
            rect,
            window: self.window,
            saved,
            at_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
        };
        if let Err(error) = note.write(&self.data) {
            log::warn!("quit: no last picture for the way back: {error}");
        }
    }
    fn refresh_slots(&mut self) {
        self.filled_slots = std::array::from_fn(|i| pocket_ui::slots::state_path(&self.base, i).is_file());
        self.kept = pocket_ui::frozen_phone::kept(&self.base);
        if self.undo.path().is_file() { self.kept.push(self.undo.path().to_owned()); }
    }
    /// The Achievements page's lines from the session's list (the file it wrote when the menu opened), at most once a
    /// second: the list is still loading when the menu opens in a game's first seconds.
    fn refresh_achievements(&mut self, now: bool) {
        let Some(ra) = &self.ra else { return };
        if !now && self.ra_read.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) { return; }
        self.ra_read = Some(Instant::now());
        ra.menu_opened();
        self.ra_lines = pocket_ui::achievements_page::list_lines(&ra.list());
    }
    fn sound(&self, sound: pocket_ui::ui_sound::Sound) {
        // The shared mixer uses Android AAudio and the app sound preference; Android owns master volume.
        let _ = pocket_ui::ui_sound::play(
            sound,
            &pocket_ui::ui_sound::Ctx {
                config: pocket_ui::ui_sound::Config {
                    on: self.sounds.on && !self.sounds_muted,
                    ..self.sounds
                },
                in_game: true,
                pause_menu: true,
                asleep: false,
            },
        );
    }
    fn pause(&mut self, on: bool) {
        if !on && self.recovery_required { return; }
        // Reopened, the menu offers Save & quit again.
        self.quit_unsaved = None;
        if on { self.core.boot_rests(); }
        // The menu stops every motor, as pocket-core's (a rumble left on is a lease that runs out anyway).
        if on {
            self.capture_picture();
            pocket_ui::rumble::stop();
        }
        if !on {self.suspended=false;self.fps.restart();}
        if !on && self.audio.is_none() {
            self.audio = pocket_ui::audio::Audio::open(self.core.av.timing.sample_rate, pocket_ui::audio::needs_jitter_reserve(&self.system));
        }
        if !on {
            if let Some(audio) = &mut self.audio {
                audio.set_paced_timing(self.core.av.timing.sample_rate, self.core.av.timing.fps, self.display_hz);
            }
        }
        if on {
            self.crt_done = true;
            self.refresh_slots();
            self.sounds = pocket_ui::ui_sound::Config::load(&self.data);
        }
        self.sound(if on {
            pocket_ui::ui_sound::Sound::Menu
        } else {
            pocket_ui::ui_sound::Sound::Back
        });
        self.timeline.stop();
        self.timeline_paused = on.then(Instant::now);
        self.paused = on;
        PLAYER_UNPAUSED.store(!on, std::sync::atomic::Ordering::Release);
        if !on {
            pocket_ui::audio::set_disconnect_mute(false);
        }
        self.reminder = None;
        self.held = Default::default();
        self.zoom_fingers.clear();
        self.zoom_distance = None;
        self.overlay_size = None;
        self.buttons = 0;
        self.pulses = 0;
        self.touch_pulses = 0;
        self.stick_buttons = 0;
        self.pads.release_all();
        self.speed.release_all();
        self.menu_pad.turned();
        self.hat_repeat = Default::default();
        self.core.set_analog([0; 4]);
        self.stylus.clear();
        self.core.set_pointer(None);
        self.stylus_finger = None;
        self.menu_drag = None;
        self.fingers.clear();
        self.pacer.restart();
        self.pacing.pause();
        self.placement.again();
        if let Some(audio) = &self.audio {
            audio.pause(on);
        }
        self.menu = Menu::Pause;
        self.slot_confirm = None;
        self.row = 0;
        self.scroll = 0;
        self.swallow = None;
        self.list_sel = 0;
        self.cur.start = false;
        self.from_options = false;
        self.previews.clear();
        self.nav.reset();
        self.live_key = None;
        self.live_pending = false;
        if on {
            // A game of several discs: the Disc row, on the disc in the drive (Linux's `app_disc`).
            self.disc_row = self.core.disc().and_then(|(at, count)| pocket_ui::disc::DiscRow::new(pocket_ui::disc::Discs::from_core(at, count)));
            self.refresh_earlier();
            // The list menu starts without the last pause's line ("Saved to slot 1"), as Linux's.
            if self.list_menu {
                self.message.clear();
            }
        }
        log::info!("player paused={on}");
    }
    /// Pause and mute immediately when wired or wireless headphones disconnect while playing.
    /// Both the touch pause sheet and the handheld list menu keep the calm disconnect notice visible.
    fn headphones_disconnected(&mut self) {
        if !self.headphone_pause || self.paused || self.suspended {
            pocket_ui::audio::set_disconnect_mute(false);
            return;
        }
        pocket_ui::audio::set_disconnect_mute(true);
        let quiet = std::mem::replace(&mut self.sounds_muted, true);
        self.pause(true);
        self.sounds_muted = quiet;
        // Set after `pause(true)` because the handheld list menu clears stale messages when opening.
        self.message = pocket_ui::i18n::tr(pocket_ui::audio::HEADPHONES_DISCONNECTED_MSG);
        log::info!("player auto-paused: headphones disconnected");
    }
    /// A key of one device. In the game a pad that plays player 2 to 4 only holds its own buttons; the keys that
    /// open the pause menu, and every key while a menu is open, are anybody's.
    fn key_of(&mut self, device: i32, key: i32, down: bool, now_ms: u64) -> bool {
        // Followed in the game too, so the menu knows what is held as it opens.
        let takes = self.menu_pad.key(device, key, down);
        // A release whose press went to player 1 lets player 1's bit go, also when the roster seated the pad elsewhere
        // since.
        if !down {
            if let Some(bit) = self.pressed_as.remove(&(device, key)) {
                self.buttons &= !(1 << bit);
                if !self.paused {
                    let _ = self.speed.in_game_key(device, key, false, now_ms);
                }
                return !self.paused;
            }
        }
        // The pad's hat made this step already.
        if self.paused && !takes {
            return self.hat_repeat.held();
        }
        let is_pause_key = matches!(key, 4 | 82 | 110)
            || (self.speed.centre_pause_enabled() && player_speed::is_centre_pause_key(key));
        if !self.paused && !is_pause_key {
            match self.pads.player_of(device) {
                Some(0) => (),
                Some(_) => {
                    self.pads.key(device, key, down);
                    return true;
                }
                None => return true,
            }
        }
        self.arrangement = self.pads.arrangement_of(device);
        self.key_device = device;
        self.key_uptime_ms = now_ms;
        let goes_on = self.key(key, down);
        self.key_device = i32::MIN;
        goes_on
    }
    /// The sticks, hat and triggers of one device, as `key_of`.
    fn analog_of(&mut self, device: i32, axes: [f32; 4], hat: [f32; 2], triggers: [f32; 2]) -> bool {
        let (x, y) = hat_or_stick(axes, hat);
        let steer = self.menu_pad.axis(device, pocket_ui::pad::android::direction_of(x, y));
        if !self.paused {
            match self.pads.player_of(device) {
                Some(0) => (),
                Some(_) => {
                    self.pads.motion(device, axes, hat, triggers, pocket_ui::controls::stick_dpad_default(&self.system));
                    return true;
                }
                None => return true,
            }
        }
        self.analog(axes, hat, triggers, steer)
    }
    fn analog(&mut self, axes: [f32; 4], hat: [f32; 2], triggers: [f32; 2], steer: menu_pad::Steer) -> bool {
        for (i, (latch, value)) in self.triggers.iter_mut().zip(triggers).enumerate() {
            if let Some(down) = latch.update(value) {
                if !self.paused {
                    self.speed.trigger(i == 1, down);
                } else {
                    self.speed.paused_trigger(i == 1, down);
                }
            }
        }
        if axes.iter().chain(hat.iter()).any(|v| v.abs() > 0.55) {
            self.crt_done = true;
        }
        self.axes = axes.map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16);
        self.core.set_analog(self.axes);
        let (x, y) = hat_or_stick(axes, hat);
        // On an analog console the stick stays analog; only its actual hat presses the D-pad.
        // Options › Controls › Left stick as D-pad (Linux's row; the console's default until the player changes it).
        let (game_x,game_y) = if self.pad_page.mapping.stick_dpad {(x,y)} else {(hat[0],hat[1])};
        self.stick_buttons = (if game_x < -0.55 {
            1 << 6
        } else if game_x > 0.55 {
            1 << 7
        } else {
            0
        }) | (if game_y < -0.55 {
            1 << 4
        } else if game_y > 0.55 {
            1 << 5
        } else {
            0
        }) | (if self.triggers[0].down() && !self.speed.trigger_consumed(false) { 1 << 12 } else { 0 })
            | (if self.triggers[1].down() && !self.speed.trigger_consumed(true) { 1 << 13 } else { 0 });
        if self.paused {
            let now = self.clock.elapsed().as_millis() as u64;
            let step = match steer {
                menu_pad::Steer::To(direction) => self.hat_repeat.set(direction, now),
                menu_pad::Steer::Same => self.hat_repeat.due(now),
            };
            if let Some(step) = step {
                self.key(step, true);
            }
        }
        // A held direction in the menu keeps the frames coming (`frame`), which is what repeats it.
        !self.paused || self.hat_repeat.held()
    }
    fn back_or_pause(&mut self) {
        if self.paused && self.menu == Menu::SlotConfirm {
            self.slot_confirm = None;
            self.menu = Menu::Pause;
            self.overlay_size = None;
        } else if self.paused && self.from_options && self.menu == Menu::Zoom {
            // Zoom opened from Options (the list menu) goes back there, onto its row.
            self.menu = Menu::Options;
            self.nav.reset();
            self.nav.sel = self.list_option_rows().1.iter().position(|t| *t == OptTarget::Top(pause_options::Entry::Zoom)).unwrap_or(0);
            self.from_options = false;
            self.zoom_fingers.clear();
        } else if self.paused && self.list_menu && self.menu == Menu::Options && self.opt_back() {
            // A group of Options (the list menu) goes back to the top page, onto its row.
        } else if self.paused && self.menu != Menu::Pause {
            // Back from the achievements list lands on its own row, so the next press doesn't start at the top.
            self.row = if self.menu == Menu::Achievements { self.rows().len().saturating_sub(1) } else { 0 };
            // The list menu: back onto the row the page came from (Options, Achievements).
            let from = if self.menu == Menu::Achievements { pause_list::Item::Achievements } else { pause_list::Item::Options };
            self.list_sel = self.list_rows().iter().position(|r| r.item == from).unwrap_or(0);
            self.menu = Menu::Pause;
            self.scroll = 0;
            self.zoom_fingers.clear();
        } else {
            self.pause(!self.paused);
        }
    }
    /// System Back (`OnBackInvokedCallback` / `onBackPressed`) resolved authoritatively on the GL thread against the
    /// live chord and dedupe state (`player_speed::Speed`).
    fn system_back(&mut self, now_ms: u64) -> bool {
        if self.speed.system_back(now_ms) != player_speed::Outcome::Pause {
            return !self.paused;
        }
        self.crt_done = true;
        if self.saving.is_some() {
            self.end_save_fill();
            return !self.paused;
        }
        if self.reminder.is_some() {
            self.reminder = None;
            self.pacer.restart();
            self.pacing.pause();
            self.overlay_size = None;
            return true;
        }
        self.back_or_pause();
        !self.paused
    }
    fn key(&mut self, key: i32, down: bool) -> bool {
        if down {
            self.crt_done = true;
        }
        // Any button while Save's picture flies: it ends and the game comes back (Linux's `skip_save_fill`).
        if self.saving.is_some() {
            self.speed.note_handled_key(self.key_device, key, down, self.key_uptime_ms);
            if down {
                self.end_save_fill();
            }
            return !self.paused;
        }
        if down && self.reminder.is_some() {
            self.speed.note_handled_key(self.key_device, key, true, self.key_uptime_ms);
            self.reminder = None;
            self.pacer.restart();
            self.pacing.pause();
            self.overlay_size = None;
            return true;
        }
        if down && key == player_speed::HOME_KEY {
            self.pause_key = "HOME";
        } else if down && key == player_speed::BACK_KEY && self.key_device >= 0 {
            self.pause_key = "BACK";
        }
        // In the game, HOME (BUTTON_MODE) and physical BACK (`device >= 0`) share Linux's chord layer (`player_speed`):
        // a tap opens the pause menu when it is let go, + R2 toggles fast-forward and + L2 held rewinds.
        if !self.paused {
            match self.speed.in_game_key(self.key_device, key, down, self.key_uptime_ms) {
                player_speed::Outcome::Pause => {
                    self.pause(true);
                    return !self.paused;
                }
                player_speed::Outcome::Consumed => return !self.paused,
                player_speed::Outcome::Pass => (),
            }
        } else {
            self.speed.note_handled_key(self.key_device, key, down, self.key_uptime_ms);
        }
        let is_pause_key = matches!(key, 4 | 82 | 110)
            || (self.speed.centre_pause_enabled() && player_speed::is_centre_pause_key(key));
        if is_pause_key || (self.paused && matches!(key, 97 | 111)) {
            if down {
                self.back_or_pause();
            }
            return !self.paused;
        }
        if self.paused && self.list_menu && self.menu == Menu::Achievements {
            // Linux's Achievements page: Up/Down go through the achievements (round), each with its line; B is above.
            if down {
                let n = self.ra.as_ref().map_or(0, |ra| pocket_ui::achievements_page::menu_rows(&ra.list()).len()).max(1);
                match key {
                    19 => self.ach_sel = (self.ach_sel + n - 1) % n,
                    20 => self.ach_sel = (self.ach_sel + 1) % n,
                    _ => (),
                }
            }
            return !self.paused;
        }
        if self.paused && matches!(self.menu, Menu::Controls | Menu::Recovery | Menu::Achievements) {
            if down {
                // A long list (a hundred achievements) moves by five lines.
                let step = if self.menu == Menu::Achievements { 5 } else { 1 };
                match key {
                    19 => self.scroll = (self.scroll - step).max(0),
                    20 => self.scroll = (self.scroll + step).min(self.scroll_max),
                    23 | 66 | 96 => { self.back_or_pause(); },
                    _ => (),
                }
            }
            return !self.paused;
        }
        if self.paused && self.menu == Menu::Zoom && self.list_menu && self.from_options {
            // Linux's Zoom page (`zoom::Zoom::press`): the D-pad moves the part, A, L1 and R1 switch 2x and 3x.
            if down {
                use pocket_ui::pad::Button;
                let b = match key {
                    19 => Button::Up,
                    20 => Button::Down,
                    21 => Button::Left,
                    22 => Button::Right,
                    23 | 66 | 96 | 102 | 103 => Button::L1,
                    _ => return false,
                };
                if let Some(zoom) = self.list_zoom.as_mut() {
                    if zoom.press(b, Button::L1, Button::Select) == pocket_ui::zoom::Action::Moved {
                        self.sound(pocket_ui::ui_sound::Sound::Nav);
                    }
                }
            }
            return false;
        }
        if self.paused && self.menu == Menu::Zoom {
            if down {
                match key {
                    19 => self.zoom.pan(0.0,-0.2), 20 => self.zoom.pan(0.0,0.2),
                    21 => self.zoom.pan(-0.2,0.0), 22 => self.zoom.pan(0.2,0.0),
                    23 | 66 | 96 | 102 | 103 => self.zoom.scale = if self.zoom.scale < 2.5 {3.0} else {2.0},
                    _ => (),
                }
            }
            return false;
        }
        if self.paused {
            if !down {
                return false;
            }
            if self.menu == Menu::SlotConfirm {
                match key {
                    19 => {
                        if let Some(confirm) = self.slot_confirm.as_mut() {
                            confirm.step(-1);
                            self.sound(pocket_ui::ui_sound::Sound::Nav);
                        }
                    }
                    20 => {
                        if let Some(confirm) = self.slot_confirm.as_mut() {
                            confirm.step(1);
                            self.sound(pocket_ui::ui_sound::Sound::Nav);
                        }
                    }
                    97 | 111 => {
                        self.slot_confirm = None;
                        self.menu = Menu::Pause;
                        self.overlay_size = None;
                        self.sound(pocket_ui::ui_sound::Sound::Back);
                    }
                    23 | 66 | 96 => self.execute_slot_confirm(),
                    _ => (),
                }
                return !self.paused;
            }
            if matches!(key, 19..=22) {
                self.sound(pocket_ui::ui_sound::Sound::Nav);
            }
            if self.list_menu && self.menu == Menu::Pause && !matches!(key, 97 | 111) {
                self.key_list(key);
                return false;
            }
            if self.list_menu && self.menu == Menu::Options && !matches!(key, 97 | 111) {
                if matches!(key, 102 | 103) {
                    self.sound(pocket_ui::ui_sound::Sound::Nav);
                }
                self.key_list_options(key);
                return false;
            }
            match key {
                19 | 20 if self.menu == Menu::Options => {
                    // Up/Down follow the page's order (by section), then Back.
                    let options = self.display_options();
                    let mut order = option_page(&options, self.advanced_open);
                    order.push(options.len());
                    let at = order.iter().position(|r| *r == self.row).unwrap_or(0);
                    let next = if key == 19 { at.saturating_sub(1) } else { (at + 1).min(order.len() - 1) };
                    self.row = order[next];
                }
                // The pause sheet: the D-pad moves as the sheet looks, Left/Right on the slot change it.
                21 | 22 if self.menu == Menu::Pause && self.row == pause_head::PICKER => {
                    if self.slot_policy().allows_slots() {
                        let places = self.places();
                        self.cur.step_save(places, key == 21);
                    }
                }
                19..=22 if self.menu == Menu::Pause && !self.pad_places.is_empty() => {
                    let dir = match key { 19 => pause_head::Dir::Up, 20 => pause_head::Dir::Down, 21 => pause_head::Dir::Left, _ => pause_head::Dir::Right };
                    let anchor = self.pad_anchor.filter(|(row, _)| *row == self.row).map(|(_, x)| x);
                    let (row, x) = pause_head::grid_step(&self.pad_places, self.row, dir, anchor);
                    (self.row, self.pad_anchor) = (row, Some((row, x)));
                }
                // Before the sheet's first picture: reading order.
                19 | 20 if self.menu == Menu::Pause => self.row = pause_head::pad_step(self.row, self.rows().len(), key == 20),
                19 => self.row = self.row.saturating_sub(1),
                20 => self.row = (self.row + 1).min(self.rows().len().saturating_sub(1)),
                21 | 102 => {
                    if self.menu == Menu::Pause {
                        let allowed = self.slot_policy().allows_slots();
                        if allowed && (key == 21 || pause_list::sheet_shoulder_allowed(self.row, pause_head::PICKER, allowed)) {
                            if key == 102 { self.sound(pocket_ui::ui_sound::Sound::Nav); }
                            self.cur.step_save(self.places(), true);
                        }
                    } else {
                        if key == 102 { self.sound(pocket_ui::ui_sound::Sound::Nav); }
                        self.change_option(-1)
                    }
                }
                22 | 103 => {
                    if self.menu == Menu::Pause {
                        let allowed = self.slot_policy().allows_slots();
                        if allowed && (key == 22 || pause_list::sheet_shoulder_allowed(self.row, pause_head::PICKER, allowed)) {
                            if key == 103 { self.sound(pocket_ui::ui_sound::Sound::Nav); }
                            self.cur.step_save(self.places(), false);
                        }
                    } else {
                        if key == 103 { self.sound(pocket_ui::ui_sound::Sound::Nav); }
                        self.change_option(1)
                    }
                }
                97 | 111 => {
                    if self.menu == Menu::Options {
                        self.menu = Menu::Pause;
                        self.row = 0;
                    } else {
                        self.pause(false)
                    }
                }
                23 | 66 | 96 => self.activate(),
                _ => (),
            }
        } else if let Some(bit) = pocket_ui::pad::android::retro_bit_on(key, self.arrangement) {
            if down {
                self.pressed_as.insert((self.key_device, key), bit);
                self.buttons |= 1 << bit;
                self.pulses |= 1 << bit;
            } else {
                let bit = self.pressed_as.remove(&(self.key_device, key)).unwrap_or(bit);
                self.buttons &= !(1 << bit);
            }
        }
        !self.paused
    }
    /// What the list menu paints this frame, gathered before the canvas holds the pixels: the rows of Linux's pages
    /// (`pause_page`), from the player's own state.
    fn list_paint(&mut self) -> ListPaint {
        if self.menu == Menu::Zoom {
            return ListPaint::Zoom;
        }
        if self.menu == Menu::SlotConfirm {
            let policy = self.slot_policy();
            if let Some(confirm) = self.slot_confirm.clone() {
                if confirm.is_fresh(&self.base, policy) {
                    let path = self.place_path(confirm.slot);
                    let picture = self.preview(&path);
                    let now = pocket_ui::play_time::now_secs();
                    let rows = pocket_ui::lower_deck::ConfirmChoice::ALL
                        .into_iter()
                        .map(|choice| pocket_ui::pause_page::MainRow {
                            label: choice.label().into(),
                            icon: match choice {
                                pocket_ui::lower_deck::ConfirmChoice::Cancel => pocket_ui::retro::Icon::Continue,
                                pocket_ui::lower_deck::ConfirmChoice::Load => pocket_ui::retro::Icon::Load,
                                pocket_ui::lower_deck::ConfirmChoice::Overwrite => pocket_ui::retro::Icon::Save,
                            },
                            enabled: true,
                            opens: false,
                            chip: None,
                            widest: None,
                            arrows: false,
                        })
                        .collect();
                    let window = Some(ListWindow {
                        picture,
                        empty: "No picture",
                        note: confirm.note(now),
                        slots: false,
                    });
                    return ListPaint::Main {
                        title: Some(pocket_ui::i18n::tr(&confirm.title())),
                        rows,
                        sel: confirm.choice.index(),
                        window,
                        note: None,
                        hints: vec![("B", "Cancel"), ("A", "OK")],
                    };
                }
            }
            self.slot_confirm = None;
            self.menu = Menu::Pause;
            self.refresh_slots();
            self.previews.clear();
            self.message = pocket_ui::i18n::tr("Slots changed. Check again.");
        }
        if self.menu == Menu::Achievements {
            // Linux's Achievements page (`achievements_page::menu_rows`, `app_achievements`): the counts under the heading,
            // one row per achievement, its line at the bottom.
            let snap = self.ra.as_ref().map(|ra| ra.list()).unwrap_or_default();
            let rows: Vec<pocket_ui::pause_page::OptRow> = pocket_ui::achievements_page::menu_rows(&snap).into_iter().map(|(n, v, d)| pocket_ui::pause_page::OptRow { fixed: true, ..pocket_ui::pause_page::OptRow::new(n, v, d) }).collect();
            self.ach_sel = self.ach_sel.min(rows.len().saturating_sub(1));
            let counts = (snap.state == pocket_ui::achievements::snapshot::State::Ready && snap.total > 0).then(|| snap.headline());
            return ListPaint::Options { rows, sel: self.ach_sel, footer: None, heading: "Achievements".into(), explanation: false, picture: false, counts };
        }
        if self.menu == Menu::Options {
            let (rows, _) = self.list_option_rows();
            let sel = self.nav.sel.min(rows.len().saturating_sub(1));
            // What the last change said (Restore defaults' question and answer, a screenshot, a setting that couldn't be
            // kept) stands in place of the row's line, as Linux's note on its Options page.
            let footer = if !self.message.is_empty() {
                Some(self.message.clone())
            } else if self.nav.page == Some(pause_options::Entry::Emulator) {
                self.profile_summary.as_ref().map(|summary| {
                    format!("{}: {}", pocket_ui::i18n::tr("Tuned for this game"), pocket_ui::i18n::tr(summary))
                })
            } else {
                None
            };
            let explanation = self.nav.page == Some(pause_options::Entry::Cheats) && self.cheats.as_ref().is_some_and(|c| !c.actionable(sel));
            let heading = match (self.nav.page, self.nav.cat) {
                (None, _) => "Options".to_string(),
                // Linux's category heading: "Emulator   Sound" (`paint_options`).
                (Some(pause_options::Entry::Emulator), Some(cat)) => format!("Emulator   {}", self.option_categories.get(cat).map_or("", |c| c.label.as_str())),
                (Some(page), _) => page.heading(),
            };
            let picture = self.nav.page == Some(pause_options::Entry::Picture);
            return ListPaint::Options { rows, sel, footer, heading, explanation, picture, counts: None };
        }
        let rows = self.list_rows();
        let sel = self.list_sel.min(rows.len().saturating_sub(1));
        let item = rows.get(sel).map(|r| r.item);
        let steps = rows.get(sel).is_some_and(|r| r.steps);
        let now = pocket_ui::play_time::now_secs();
        let age = |p: &Path| {
            let secs = std::fs::metadata(p).and_then(|m| m.modified()).ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(pocket_ui::play_time::ago_from(secs, now))
        };
        let mut step: Option<&'static str> = None;
        let window = match item {
            // From the start: no state, no picture; the window says what the stop does (Linux's).
            Some(pause_list::Item::Load) if self.at_start() => {
                step = Some("Slot");
                let note = if self.message.is_empty() { pause_list::FROM_START_NOTE.to_string() } else { self.message.clone() };
                Some(ListWindow { picture: None, empty: pause_list::FROM_START, note, slots: true })
            }
            Some(item @ (pause_list::Item::Save | pause_list::Item::Load)) => {
                let save = item == pause_list::Item::Save;
                let place = if save { self.cur.save } else { self.load_place() };
                let path = self.place_path(place);
                let saved = if path.is_file() { age(&path) } else { None };
                let picture = if saved.is_some() { self.preview(&path) } else { None };
                let n = place + 1;
                let kept = place >= self.filled_slots.len();
                let note = if !self.message.is_empty() {
                    self.message.clone()
                } else if self.hardcore() {
                    (if save { pocket_ui::achievements::hardcore::NO_SAVE } else { pocket_ui::achievements::hardcore::NO_LOAD }).to_string()
                } else if let Some(line) = self.no_states {
                    line.to_string()
                } else if kept && save {
                    KEPT_ONLY_LOADS.to_string()
                } else if kept {
                    self.place_name(place)
                } else {
                    match (save, &saved) {
                        (true, Some(t)) => format!("Slot {n} · replaces the save from {t}"),
                        (true, None) => format!("Slot {n} · empty"),
                        (false, Some(t)) => format!("Slot {n} · saved {t}"),
                        (false, None) => format!("No save in slot {n} yet"),
                    }
                };
                if steps {
                    step = Some("Slot");
                }
                let empty = if saved.is_some() { "No picture" } else { "Empty" };
                Some(ListWindow { picture, empty, note, slots: true })
            }
            Some(pause_list::Item::Earlier) => {
                let at = self.earlier_row.selected().cloned();
                let picture = at.as_ref().and_then(|e| self.preview(&e.path));
                let empty = if at.is_some() { "No picture" } else { "None yet" };
                let note = if !self.message.is_empty() {
                    self.message.clone()
                } else if self.hardcore() {
                    pocket_ui::achievements::hardcore::NO_LOAD.to_string()
                } else {
                    pocket_ui::timeline::note(at.as_ref(), now, self.earlier_row.zone)
                };
                if steps {
                    step = Some("State");
                }
                Some(ListWindow { picture, empty, note, slots: false })
            }
            _ => None,
        };
        // The line beside the rows (Linux's `menu_note`): what the last action said, Disc's, Save & quit's.
        let note = if window.is_some() {
            None
        } else if !self.message.is_empty() {
            Some(self.message.clone())
        } else {
            match item {
                Some(pause_list::Item::Disc) => self.disc_row.map(|d| d.note()),
                Some(pause_list::Item::SwapScreens) => Some(pocket_ui::ds_dual::split_swap_pause_note(
                    &self.system,
                    &self.pad_page.mapping,
                    pocket_ui::controls::physical_label,
                )),
                // Saves fail: A still tries the save and keeps the menu open if it fails instead of promising the moment.
                Some(pause_list::Item::Quit) if self.quit_unsaved.is_some() => Some(pocket_ui::save_trouble::Unsaved::Stayed(self.save_trouble).rows()[1].1.to_string()),
                Some(pause_list::Item::Quit) if !self.recovery_required && self.save_trouble.is_some() => Some("Saving fails right now. A tries again and stays here if it fails.".to_string()),
                Some(pause_list::Item::Quit) if !self.recovery_required && self.no_states.is_some() => self.no_states.map(str::to_string),
                Some(pause_list::Item::Quit) if !self.recovery_required => Some("Next time, A continues from this moment.".to_string()),
                _ => None,
            }
        };
        // Continue, Swap screens, Options and Save & quit: the paused game in the window, as on Linux (`pause_page::shows_game`); the
        // row's line goes under it, else how long this game ran (the player has no log of the day's other games).
        let kind = match item {
            Some(pause_list::Item::Continue) => pocket_ui::pause_page::RowKind::Continue,
            Some(pause_list::Item::SwapScreens) => pocket_ui::pause_page::RowKind::Swap,
            Some(pause_list::Item::Options) => pocket_ui::pause_page::RowKind::Options,
            Some(pause_list::Item::Quit) => pocket_ui::pause_page::RowKind::Quit,
            _ => pocket_ui::pause_page::RowKind::Other,
        };
        let (window, note) = if window.is_none() && pocket_ui::pause_page::shows_game(kind, false, self.frame.is_some()) {
            let line = note.unwrap_or_else(|| pocket_ui::pause_page::paused_here(None, self.clock.elapsed().as_secs()));
            (Some(ListWindow { picture: self.shaped_frame(), empty: "No picture", note: line, slots: false }), None)
        } else {
            (window, note)
        };
        if item == Some(pause_list::Item::Disc) {
            step = Some("Disc");
        }
        // Linux's hints (`pause_page::main_hints`) without START's quick settings and SELECT's recent games: the player
        // has neither (Android's own Home and recent apps are those), plus X for the live Controls & shortcuts card.
        let mut hints = pocket_ui::pause_page::main_hints(step, item.is_some_and(pause_list::Item::opens_page), false, false);
        let pos = hints.iter().position(|(k, _)| *k == "B").unwrap_or(hints.len());
        hints.insert(pos, ("X", "Controls"));
        // Retro's rows' window is as wide as the widest value a row can show: Save's and Load's longest place.
        let widest_place = (0..self.places()).map(|p| place_name(p, self.filled_slots.len())).max_by_key(|t| t.chars().count());
        let rows = rows
            .into_iter()
            .map(|r| {
                let widest = match r.item {
                    // Load's window is as wide as its longest stop, From the start among them.
                    pause_list::Item::Load if r.steps => widest_place.iter().cloned().chain([pause_list::FROM_START.to_string()]).max_by_key(|t| t.chars().count()),
                    pause_list::Item::Save if r.steps => widest_place.clone().or_else(|| r.chip.clone()),
                    _ => r.chip.clone(),
                };
                pocket_ui::pause_page::MainRow { label: r.label, icon: r.item.icon(), enabled: r.enabled, opens: r.item.opens_page(), chip: r.chip, widest, arrows: r.steps }
            })
            .collect();
        ListPaint::Main { title: None, rows, sel, window, note, hints }
    }
    /// Slot-action guard shared by the pause menu and the lower display.
    fn slot_policy(&self) -> pocket_ui::lower_deck::SlotPolicy {
        pocket_ui::lower_deck::SlotPolicy {
            states_allowed: self.no_states.is_none(),
            hardcore: self.hardcore(),
            kids: self.kids_mode,
            recovery: self.recovery_required,
        }
    }
    /// True while a supported dual-screen core is actively split across two displays.
    pub(super) fn dual_split_active(&self) -> bool {
        pocket_ui::ds_dual::split_swap_available(&self.system, &self.dual.core, self.dual.split.is_some(), self.raw_frame_size())
    }
    /// The list menu's rows (`pause_list`), in Linux's order (`main_items`, `QuickMenu::items`): Continue, Save, Load,
    /// Earlier while it has a row, Disc for a game of several, Swap screens while split, Options, Achievements while signed in, Save & quit. Save
    /// and Load show the slot, Earlier how long ago its moment is, Disc which disc.
    fn list_rows(&self) -> Vec<pause_list::Row> {
        use pause_list::{Item, Row};
        let hardcore = self.hardcore();
        let row = |item, label: &str, chip: Option<String>, steps: bool, enabled: bool| Row { item, label: label.into(), chip, steps, enabled };
        let chip = |place: usize| Some(if hardcore {
            "Off in Hardcore".to_string()
        } else if place >= self.filled_slots.len() {
            self.place_name(place)
        } else {
            (place + 1).to_string()
        });
        let load = self.load_place();
        let steps = !hardcore && self.places() > 1;
        let earlier = self.earlier_row.selected();
        let now = pocket_ui::play_time::now_secs();
        let earlier_chip = if hardcore { Some("Off in Hardcore".to_string()) } else { earlier.map(|e| pocket_ui::timeline::chip(e, now, self.earlier_row.zone)) };
        let earlier_row = self.picture.earlier_on(&self.system) || !self.earlier_row.entries.is_empty();
        // A core without states or Kids Mode hides Save, Load and Earlier (`pause_list::order_for`).
        let states = self.no_states.is_none() && !self.kids_mode;
        pause_list::order_for(states, earlier_row, self.disc_row.is_some(), self.ra.is_some(), self.dual_split_active())
            .into_iter()
            .map(|item| match item {
                Item::Continue => row(item, item.label(), None, false, true),
                Item::Save => row(item, item.label(), chip(self.cur.save), steps, !hardcore && self.cur.save < self.filled_slots.len()),
                Item::Load if self.at_start() => row(item, item.label(), Some(pause_list::FROM_START.into()), true, true),
                Item::Load => row(item, item.label(), chip(load), !hardcore && !self.recovery_required, !hardcore && pocket_ui::slots::load_refusal(&self.filled_slots, load).is_none()),
                // Earlier only while it has a row, as Linux's (`app_earlier`): switched on, or moments of it kept.
                Item::Earlier => row(item, item.label(), earlier_chip.clone(), !hardcore && self.earlier_row.entries.len() > 1, !hardcore && self.earlier_row.loadable()),
                Item::Disc => row(item, item.label(), self.disc_row.map(|d| d.chip()), true, true),
                Item::SwapScreens => row(item, item.label(), None, false, true),
                Item::Options => row(item, item.label(), None, false, true),
                Item::Achievements => row(item, item.label(), None, false, true),
                Item::Quit => row(item, self.quit_label().unwrap_or_else(|| item.shown(self.no_states.is_none())), None, false, true),
            })
            .collect()
    }
    /// The Picture page on a `w`×`h` overlay: how many rows its list shows and where the preview goes, as Linux's
    /// (`pause_page::picture_page`): the same for every console, the list scrolls.
    fn picture_layout(&mut self, w: i32, h: i32) -> (usize, pocket_ui::preview::Layout) {
        let (rows, layout) = pocket_ui::pause_page::picture_page(&mut self.text, w, h);
        // The overlay's canvas is laid out at Linux's size for the menu's viewport (1280x960 on a 640x480 one, `view`, the
        // window less a camera hole) and drawn into it: the preview is asked for and painted in its pixels
        // (`preview::Layout::step`).
        (rows, layout.with_step(pocket_ui::preview::step_for((w, h), (self.view.2.max(1) as u32, self.view.3.max(1) as u32))))
    }
    /// The active dual-screen crop for the main display (`Half::Top` or `Half::Bottom`), or `None` when not split
    /// (single-screen system, second display absent/off/not ready, or a non-stacked frame).
    fn dual_main_crop(&mut self, frame: Option<(u32, u32)>) -> Option<pocket_ui::ds_dual::Half> {
        if !pocket_ui::ds_dual::supports(&self.system, &self.dual.core) {
            return None;
        }
        if self.dual.split.is_some() != player_dual::chosen().is_some() {
            self.dual_step();
        }
        let ready = player_dual::ready().is_some();
        pocket_ui::ds_dual::shown_split_for(&self.dual.core, self.dual.split, frame, ready).map(|s| s.main)
    }
    /// The Picture page's preview for the choices as they are now (Linux: pocket-core's `preview`): the paused game drawn
    /// offscreen as it is played, with the look, the frame and the scaling chosen (`Graphics::render_preview`), then cut
    /// into the whole screen and the 1:1 detail (`preview::from_screen`). Only when a choice, the dual-screen split/swap
    /// state, or the layout changed; a frame still being made on its thread asks for the next frame (`live_pending`).
    fn refresh_live(&mut self, layout: pocket_ui::preview::Layout) {
        let crop = self.dual_main_crop(self.frame.as_ref().map(|f| (f.w, f.h)));
        // Anew when the layout, the dual-screen crop/swap, the size asked, the window or the game's place in it changed.
        let key = (self.picture.scaling, self.picture.video, crop, (layout.detail, layout.asked(), self.window, self.game_view));
        if self.live_key == Some(key) && !self.live_pending {
            return;
        }
        // A new choice starts counting again; a frame that never comes stops asking after two seconds of frames.
        self.live_tries = if self.live_key == Some(key) { self.live_tries + 1 } else { 0 };
        self.live_key = Some(key);
        match self.screen_picture() {
            Some((rgba, drawn, _)) => {
                let (sw, sh) = (self.window.0.max(1), self.window.1.max(1));
                let (aw, ah) = layout.asked();
                let (detail, whole) = pocket_ui::preview::from_screen(&rgba, sw, sh, aw, ah);
                let img = |p: pocket_ui::preview::Pixels| Image { w: p.w, h: p.h, px: p.px };
                self.live.set(img(whole), img(detail));
                self.live_pending = !drawn && self.live_tries < 120;
            }
            None => self.live_pending = false,
        }
    }
    /// Effective display aspect ratio: the core's reported geometry, or the handheld profile's 8:7 default
    /// on square/near-square displays when the core declares no aspect option and the player has not saved one.
    fn display_aspect(&self) -> f32 {
        pocket_ui::handheld_profile::current().display_aspect(
            &self.system,
            self.core.av.geometry.aspect_ratio,
            self.core.has_aspect_option(),
            self.core.has_saved_aspect_option(),
        )
    }
    /// The paused game as the screen shows it in play, with the Picture choices as they are now: drawn offscreen at the
    /// window's size (`Graphics::render_preview`), as RGBA rows of the view (the window less the system bars), whether a
    /// frame asked for was drawn yet, and where the game itself is in it (x, y, w, h), without the black borders or the
    /// frame. None before the first picture or when GLES can't draw offscreen.
    fn screen_picture(&mut self) -> Option<(Vec<u8>, bool, pocket_ui::preview::GameRect)> {
        let image = self.frame.clone()?;
        let split_crop = self.dual_main_crop(Some((image.w, image.h)));
        let (native, aspect, crop) = pocket_ui::ds_dual::main_screen_geometry(
            &self.dual.core,
            (image.w, image.h),
            self.display_aspect() as f64,
            split_crop,
        );
        // The game's place and frame as the game shows them with a controller (no touch pad on screen).
        let game_view = self.game_view;
        let logical = pocket_ui::scaled_layout::mobile_size((game_view.2 as u32, game_view.3 as u32), self.density);
        let (lw, lh) = (logical.0 as i32, logical.1 as i32);
        let window = (self.window.0 as i32, self.window.1 as i32);
        let split = crop.is_some();
        let space = self.picture.place_for(window, game_view, (lw, lh), native, aspect, false, split);
        let frame = if self.picture.frame != 0 {
            let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
            self.picture.frame_plan_for(&self.system, space.size, space.view, room, space.game, native.0, split)
        } else {
            None
        };
        self.gfx.variant = self.picture.variant(&self.system);
        self.gfx.pt_strength = self.picture.video.pt_strength;
        self.core.frontend_current();
        // The whole screen, as Linux's preview reads the whole panel.
        let screen = (0, 0, window.0.max(1), window.1.max(1));
        let Some((rgba, drawn)) = self.gfx.render_preview(window, screen, (&image, space.game), frame.as_ref(), (space.size, space.view), crop) else {
            log::warn!("player screen picture: no offscreen picture");
            return None;
        };
        let (x, y, w, h) = space.on_window(window.1);
        let (vw, vh) = (screen.2, screen.3);
        let (x0, y0) = (x.clamp(0, vw - 1), y.clamp(0, vh - 1));
        let rect = (x0 as u32, y0 as u32, w.clamp(1, vw - x0) as u32, h.clamp(1, vh - y0) as u32);
        Some((rgba, drawn, rect))
    }
    /// Options → Zoom in the handhelds' menu: Linux's page (`pause_page::paint_zoom`) over the screen as the game shows
    /// it, starting where Linux's starts (a handheld's at the bottom edge, where its dialogue boxes are).
    fn open_list_zoom(&mut self) {
        let Some((rgba, _, rect)) = self.screen_picture() else {
            self.message = pocket_ui::i18n::tr("No picture");
            return;
        };
        let shot = pocket_ui::preview::shot_from_screen(&rgba, self.window.0.max(1), self.window.1.max(1));
        self.zoom_shot = Some((Image { w: shot.w, h: shot.h, px: shot.px }, rect));
        let level = self.list_zoom.map_or(pocket_ui::zoom::LEVELS[0], |z| z.level());
        self.list_zoom = Some(if pocket_ui::zoom::starts_low(&self.system) { pocket_ui::zoom::Zoom::low(level) } else { pocket_ui::zoom::Zoom::new(level) });
        self.menu = Menu::Zoom;
        self.from_options = true;
        self.sound(pocket_ui::ui_sound::Sound::Confirm);
    }
    /// Both menus use Linux's timeline row: the ring and session starts, with their names and times intact.
    fn refresh_earlier(&mut self) {
        self.timeline.wait();
        let mut row = pocket_ui::timeline::Row::new(pocket_ui::timeline::entries(&self.base),
            pocket_ui::timeline::Zone::Local);
        if let Some(last) = pocket_ui::slots::last_earlier_raw(&self.data, &self.system, &self.key)
            .as_deref()
            .and_then(pocket_ui::timeline::Name::parse)
        {
            if let Some(pos) = row.entries.iter().position(|e| e.name == last && !e.damaged()) {
                row.at = pos;
            }
        }
        self.earlier_row = row;
    }
    fn load_earlier(&mut self) -> Result<(), String> {
        let listed = self.earlier_row.selected().ok_or(pocket_ui::save_trouble::NOTHING_EARLIER)?;
        let wire = listed.name.wire();
        let entry = pocket_ui::timeline::to_load(&self.base, &wire, Some(listed.secs())).map_err(str::to_string)?;
        let res = self.load(&entry.path);
        if res.is_ok() {
            pocket_ui::slots::set_last_earlier_raw(&self.data, &self.system, &self.key, &wire);
        }
        res
    }
    /// A state's picture, read once while the menu is open. Only a picture at least as new as its state: the moment at
    /// a game's start has none, and an older one beside it would show the wrong moment.
    /// A picture for the pause menu's window in the shape the game is shown at: a core's raw pixels needn't be square
    /// (Nestopia's NES frame was squashed to half its height there, night QA 27.11.2026). The slot pictures on the card
    /// stay as the core gave them; this is only how they are shown.
    fn shaped(&self, image: std::sync::Arc<Image>) -> std::sync::Arc<Image> {
        image.shaped(self.display_aspect()).map(std::sync::Arc::new).unwrap_or(image)
    }
    /// The paused game's picture for the window, made once per frame (the menu paints it every frame).
    fn shaped_frame(&mut self) -> Option<std::sync::Arc<Image>> {
        let frame = self.frame.clone()?;
        if let Some((from, shaped)) = &self.shaped_frame {
            if std::sync::Arc::ptr_eq(from, &frame) { return Some(shaped.clone()); }
        }
        let shaped = self.shaped(frame.clone());
        self.shaped_frame = Some((frame, shaped.clone()));
        Some(shaped)
    }
    fn preview(&mut self, state: &Path) -> Option<std::sync::Arc<Image>> {
        // Only a picture of the game's present shape: a DS moment saved in another screen layout has its own.
        let aspect = self.display_aspect();
        let live = self.frame.as_ref().map(|f| (f.w, f.h));
        self.previews
            .entry(state.to_path_buf())
            .or_insert_with(|| {
                pocket_ui::slots::own_preview(state)
                    .and_then(|png| pocket_ui::image::load_png(&png))
                    .map(|i| std::sync::Arc::new(if live == Some((i.w, i.h)) { i.shaped(aspect).unwrap_or(i) } else { i }))
            })
            .clone()
    }
    /// A on a row of the list menu. Save, Load, Options, Achievements and Quit are the sheet's own actions (`activate`
    /// on their numbers); Earlier loads the moment it is on; Disc puts in the disc it shows. As on Linux, a save or a
    /// load that worked goes back to the game (`resume_game`), and what it did shows over the game.
    fn activate_list(&mut self) {
        let rows = self.list_rows();
        let Some(item) = rows.get(self.list_sel).map(|r| r.item) else { return };
        // Load on its last stop: the game from its start, and back to it (Linux's `SaveAction::Restart`).
        if item == pause_list::Item::Load && self.at_start() {
            self.start_over();
            self.sound(pocket_ui::ui_sound::Sound::Confirm);
            self.back_to_game_saying(pause_list::FROM_START_DONE.into());
            return;
        }
        let legacy = match item {
            pause_list::Item::Continue => 0,
            pause_list::Item::Save if self.kids_mode => return,
            pause_list::Item::Load if self.kids_mode => return,
            pause_list::Item::Save => 1,
            pause_list::Item::Load => 2,
            pause_list::Item::SwapScreens => {
                if self.swap_screens() {
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                    self.message = pocket_ui::i18n::tr("Screens swapped");
                } else {
                    self.sound(pocket_ui::ui_sound::Sound::Error);
                }
                return;
            }
            pause_list::Item::Options => 4,
            pause_list::Item::Achievements => 9,
            pause_list::Item::Quit => 8,
            pause_list::Item::Disc => {
                let Some(disc) = self.disc_row else { return };
                let target = disc.target();
                if self.core.set_disc(target) {
                    log::info!("player disc {} of {}", target + 1, disc.discs.count);
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                    self.pause(false);
                } else {
                    self.sound(pocket_ui::ui_sound::Sound::Error);
                    self.message = pocket_ui::i18n::tr("Couldn't change the disc");
                }
                return;
            }
            pause_list::Item::Earlier => {
                if self.kids_mode { return; }
                let result = if self.hardcore() {
                    Err(pocket_ui::achievements::hardcore::NO_LOAD.to_string())
                } else {
                    self.load_earlier()
                };
                self.sound(if result.is_err() { pocket_ui::ui_sound::Sound::Error } else { pocket_ui::ui_sound::Sound::Confirm });
                // Every error the screen shows goes through `said` (`save_trouble::tests`).
                match result {
                    Ok(()) => self.back_to_game_saying("Loaded an earlier moment".into()),
                    Err(e) => self.message = said(e, pocket_ui::save_trouble::LOAD_FAILED),
                }
                return;
            }
        };
        self.row = legacy;
        self.message.clear();
        self.activate();
        // Options opens on its top page's first row (Picture), as Linux's.
        if self.menu == Menu::Options {
            self.nav.reset();
            self.option_categories = self.core.options_snapshot().0;
        }
        // A save made a new picture: read again.
        self.previews.clear();
        // Save and Load that worked: back to the game, as Linux's (an error stays in the menu, said under the picture).
        if matches!(item, pause_list::Item::Save | pause_list::Item::Load) && self.paused && !self.message.is_empty() && self.last_ok {
            let said = std::mem::take(&mut self.message);
            // Save with Animations on Cozy and Motion on Full: its picture flies into the slot first (`save_fill`).
            if item == pause_list::Item::Save && pocket_ui::motion::cozy() && pocket_ui::motion::level() == pocket_ui::motion::Motion::Full && self.filled_slots.len() > 1 && self.cur.save < self.filled_slots.len() {
                self.saving = Some(pocket_ui::save_fill::Saving::new(self.cur.save, Instant::now()));
                log::info!("player save fill: slot {}", self.cur.save + 1);
                self.saving_said = said;
                self.saving_click = false;
            } else {
                self.back_to_game_saying(said);
            }
        }
    }
    /// A slot card tapped on the lower display's paused deck (`player_lower`): an empty slot saves right away; a filled
    /// slot opens explicit confirmation with its preview (`Menu::SlotConfirm`) instead of loading on a single tap.
    pub(super) fn lower_slot_tap(&mut self, i: usize, shown: u64) -> i32 {
        use pocket_ui::lower_deck::{tapped, SlotConfirm, SlotTapOutcome};
        if !self.paused || self.menu != Menu::Pause {
            return tapped::NOTHING;
        }
        self.refresh_slots();
        let policy = self.slot_policy();
        match SlotConfirm::open(&self.base, shown, i, policy) {
            SlotTapOutcome::Ignored => {
                log::info!("lower display: slot {} tap ignored (stale or locked)", i + 1);
                self.previews.clear();
                tapped::NOTHING
            }
            SlotTapOutcome::SaveEmpty(slot) => {
                log::info!("lower display: saving into empty slot {}", slot + 1);
                self.cur.save = slot;
                self.cur.start = false;
                self.message.clear();
                let ok = if self.list_menu {
                    if let Some(at) = self.list_rows().iter().position(|r| r.item == pause_list::Item::Save) {
                        self.list_sel = at;
                        self.activate_list();
                        true
                    } else {
                        false
                    }
                } else {
                    self.row = 1;
                    self.activate();
                    self.previews.clear();
                    self.last_ok
                };
                self.overlay_size = None;
                if ok { tapped::SLOT } else { tapped::NOTHING }
            }
            SlotTapOutcome::ConfirmFilled(confirm) => {
                log::info!("lower display: filled slot {} tapped; opening confirmation", confirm.slot + 1);
                self.slot_confirm = Some(confirm);
                self.menu = Menu::SlotConfirm;
                self.message.clear();
                self.previews.clear();
                self.overlay_size = None;
                self.sound(pocket_ui::ui_sound::Sound::Nav);
                tapped::CONFIRM
            }
        }
    }
    /// Carries out the chosen action in `Menu::SlotConfirm` (`Cancel`, `Load`, or `Overwrite`), rechecking disk state
    /// and policy first so a stale preview never loads or overwrites the wrong moment.
    fn execute_slot_confirm(&mut self) {
        use pocket_ui::lower_deck::ConfirmAction;
        let Some(confirm) = self.slot_confirm.take() else {
            self.menu = Menu::Pause;
            return;
        };
        let action = confirm.confirm(&self.base, self.slot_policy());
        self.menu = Menu::Pause;
        self.overlay_size = None;
        match action {
            ConfirmAction::Cancelled => {
                self.sound(pocket_ui::ui_sound::Sound::Back);
            }
            ConfirmAction::Stale => {
                self.refresh_slots();
                self.previews.clear();
                self.sound(pocket_ui::ui_sound::Sound::Error);
                self.message = pocket_ui::i18n::tr("Slots changed. Check again.");
            }
            ConfirmAction::Load(slot) => {
                self.previews.clear();
                let path = self.place_path(slot);
                let res = self.load(&path);
                if res.is_ok() {
                    pocket_ui::slots::set_last_loaded_slot(&self.data, &self.system, &self.key, slot);
                    if self.list_menu { self.cur.load = slot; } else { self.cur.save = slot; }
                    self.cur.start = false;
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                    self.back_to_game_saying(format!("Loaded slot {}", slot + 1));
                } else if let Err(e) = res {
                    self.sound(pocket_ui::ui_sound::Sound::Error);
                    self.message = said(e, pocket_ui::save_trouble::LOAD_FAILED);
                }
            }
            ConfirmAction::Overwrite(slot) => {
                self.previews.clear();
                let path = self.place_path(slot);
                let res = self.state(&path);
                if res.is_ok() {
                    self.sync_psp_memstick_out();
                    self.cur.save = slot;
                    self.cur.start = false;
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                    self.back_to_game_saying(format!("Saved to slot {}", slot + 1));
                } else if let Err(e) = res {
                    self.sound(pocket_ui::ui_sound::Sound::Error);
                    self.message = said(e, pocket_ui::save_trouble::MOMENT_FAILED);
                }
            }
        }
    }
    /// The game's picture now as a screenshot: Linux's names (`<system>/<game> <time>.png`) in the app's screenshots
    /// folder, which Android's handheld view reads as its own (`POCKETUI_SCREENSHOTS`): the Screenshots page and the game
    /// card show them. The pause menu's Screenshot and the companion deck's.
    fn screenshot(&mut self) -> Result<(), String> {
        let game = if self.rom_stem.is_empty() { &self.title } else { &self.rom_stem };
        let path = pocket_ui::screenshot_name::target(&self.data.join("screenshots"), &self.system, game, &pocket_ui::screenshot_name::Stamp::now());
        self.capture_picture();
        self.frame.as_deref().ok_or_else(|| "No frame yet".into()).and_then(|image| png(&path, image))
    }
    /// Why the companion deck's slots can't save or load now (`slot_policy`), in the words the pause menu uses; None: they can.
    pub(super) fn companion_no_states(&self) -> Option<&'static str> {
        let policy = self.slot_policy();
        if policy.allows_slots() {
            return None;
        }
        Some(if policy.recovery {
            moments::RECOVERY_MESSAGE
        } else if policy.hardcore {
            pocket_ui::achievements::hardcore::NO_SAVE
        } else if let Some(line) = self.no_states {
            line
        } else {
            "Save slots are off in Kids mode"
        })
    }
    /// What the companion deck shows of the game now: Fast-forward on, the game's sound off, the slots' folder, the title.
    pub(super) fn companion_state(&self) -> (bool, bool, &Path, &str) {
        (self.speed.ff_on, self.game_muted, &self.base, &self.title)
    }
    /// The running game's achievements as the session last wrote them (`running.json`), and that file's path; None
    /// without a session.
    pub(super) fn companion_trophies_file(&self) -> Option<(PathBuf, PathBuf)> {
        self.ra.as_ref().map(|ra| ra.files())
    }
    /// The Achievements tab opened on the companion deck: the session writes its list now, from what it holds (no request).
    pub(super) fn companion_ask_achievements(&self) {
        if let Some(ra) = &self.ra {
            ra.menu_opened();
        }
    }
    /// A save on the companion deck while the game plays: into slot `slot` when the slots still have fingerprint `print`,
    /// the one the deck's cards were read at (`companion_deck::tap`; asked twice for a slot that holds a save), as the
    /// pause menu's Save does. A save that came after the cards were read fails this check, never gets overwritten. The line says
    /// what happened, for the deck and over the game.
    pub(super) fn companion_save(&mut self, slot: usize, print: u64) -> Result<String, String> {
        if let Some(why) = self.companion_no_states() {
            return Err(why.into());
        }
        if pocket_ui::lower_deck::slot_fingerprint(&self.base) != print {
            self.refresh_slots();
            return Err("Slots changed. Check again.".into());
        }
        let path = pocket_ui::slots::state_path(&self.base, slot);
        match self.state(&path) {
            Ok(()) => {
                self.sync_psp_memstick_out();
                self.cur.save = slot;
                self.cur.start = false;
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
                let line = format!("Saved to slot {}", slot + 1);
                self.companion_note(&line);
                Ok(line)
            }
            Err(e) => {
                self.sound(pocket_ui::ui_sound::Sound::Error);
                Err(said(e, pocket_ui::save_trouble::MOMENT_FAILED))
            }
        }
    }
    /// A load on the companion deck (asked twice, `companion_deck::decide`): slot `slot`, when the slots still have
    /// fingerprint `print`, as the pause menu's Load does (Hardcore's refusal and the recovery included).
    pub(super) fn companion_load(&mut self, slot: usize, print: u64) -> Result<String, String> {
        if let Some(why) = self.companion_no_states() {
            return Err(why.into());
        }
        if pocket_ui::lower_deck::slot_fingerprint(&self.base) != print {
            self.refresh_slots();
            return Err("Slots changed. Check again.".into());
        }
        let path = pocket_ui::slots::state_path(&self.base, slot);
        match self.load(&path) {
            Ok(()) => {
                pocket_ui::slots::set_last_loaded_slot(&self.data, &self.system, &self.key, slot);
                self.cur.save = slot;
                self.cur.load = slot;
                self.cur.start = false;
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
                let line = format!("Loaded slot {}", slot + 1);
                self.companion_note(&line);
                Ok(line)
            }
            Err(e) => {
                self.sound(pocket_ui::ui_sound::Sound::Error);
                Err(said(e, pocket_ui::save_trouble::LOAD_FAILED))
            }
        }
    }
    /// The companion deck's Fast forward: on or off as the hotkey's toggle does (its badge over the game included). The
    /// state after.
    pub(super) fn companion_fast_forward(&mut self) -> bool {
        self.speed.toggle_fast_forward();
        log::info!("lower display: fast forward {}", if self.speed.ff_on { "on" } else { "off" });
        self.speed.ff_on
    }
    /// The companion deck's Screenshot, as the pause menu's (its shutter sound included).
    pub(super) fn companion_screenshot(&mut self) -> Result<String, String> {
        match self.screenshot() {
            Ok(()) => {
                self.sound(pocket_ui::ui_sound::Sound::Shutter);
                Ok("Screenshot saved".into())
            }
            Err(e) => Err(said(e, pocket_ui::save_trouble::SCREENSHOT_FAILED)),
        }
    }
    /// The companion deck's Mute: the game's own sound off or on again. The state after.
    pub(super) fn companion_mute(&mut self) -> bool {
        self.game_muted = !self.game_muted;
        log::info!("lower display: game sound {}", if self.game_muted { "off" } else { "on" });
        self.game_muted
    }
    /// The companion deck's Pause menu: the menu opens above as with the pad's pause key.
    pub(super) fn companion_pause(&mut self) {
        if !self.paused {
            self.pause(true);
        }
    }
    /// A line over the game for a while, as the hotkeys say theirs.
    fn companion_note(&mut self, line: &str) {
        self.note = vec![line.to_string()];
        self.note_until = None;
        self.overlay_size = None;
    }
    /// Swap screens: a DS, 3DS or GBA DS game split over two displays shows each screen on the other display. The one way for
    /// the layout button, a 3DS's L3, the pause menu's Swap screens row and the paused deck's Swap. False without a split.
    pub(super) fn swap_screens(&mut self) -> bool {
        if !self.dual_split_active() {
            return false;
        }
        self.dual.swapped = !self.dual.swapped;
        log::info!("player ds split: screens swapped={}", self.dual.swapped);
        // The panel under the stylus no longer shows the touch screen: it lets go before the next core tick.
        pocket_ui::platform::android_pointer::screens_swapped(&mut self.stylus, &mut self.stylus_finger);
        self.core.set_pointer(None);
        self.dual_step();
        self.live_key = None;
        self.overlay_size = None;
        true
    }
    /// While Save's picture flies (`saving`): the click as it lands, and the game back when it is over. True while it
    /// plays (the frames keep coming).
    fn save_fill_tick(&mut self) -> bool {
        let Some(saving) = self.saving else { return false };
        let since = Instant::now().saturating_duration_since(saving.at);
        if !self.saving_click && since >= pocket_ui::save_fill::FLY {
            self.saving_click = true;
            self.sound(pocket_ui::ui_sound::Sound::CardIn);
        }
        if saving.moment(Instant::now()).is_none() {
            self.end_save_fill();
            return false;
        }
        true
    }
    /// Save's picture is over (or a button ended it): the game goes on, saying what the save did.
    fn end_save_fill(&mut self) {
        if self.saving.take().is_some() {
            let said = std::mem::take(&mut self.saving_said);
            self.back_to_game_saying(said);
        }
    }
    /// Back to the game with `line` over it for a moment (the player's note at the top, as a start's).
    fn back_to_game_saying(&mut self, line: String) {
        self.pause(false);
        self.note = vec![line];
        self.note_until = None;
        self.overlay_size = None;
    }
    /// The list menu's keys on its main page: Up/Down go through the rows (round), Left/Right step the slot on Save and
    /// Load, the moment on Earlier and the disc on Disc, L/R step the slot only while Save or Load is focused, A does the
    /// row. B and Back are the sheet's (Continue).
    fn key_list(&mut self, key: i32) {
        let rows = self.list_rows();
        let n = rows.len().max(1);
        self.list_sel = self.list_sel.min(n - 1);
        let item = rows.get(self.list_sel).map(|r| r.item);
        match key {
            19 => {
                self.message.clear();
                self.list_sel = (self.list_sel + n - 1) % n;
            }
            20 => {
                self.message.clear();
                self.list_sel = (self.list_sel + 1) % n;
            }
            21 | 22 | 102 | 103 => {
                let kind = if matches!(key, 102 | 103) { pause_list::StepKind::Shoulder } else { pause_list::StepKind::Arrow };
                let back = matches!(key, 21 | 102);
                let places = self.places();
                let slots_allowed = self.slot_policy().allows_slots();
                let has_earlier = !self.earlier_row.entries.is_empty();
                let slots_len = self.filled_slots.len();
                let effect = pause_list::step_row(
                    &mut self.cur,
                    item,
                    kind,
                    back,
                    slots_len,
                    places,
                    slots_allowed,
                    has_earlier,
                );
                match effect {
                    pause_list::StepEffect::None => {}
                    pause_list::StepEffect::Slot => {
                        self.message.clear();
                        if kind == pause_list::StepKind::Shoulder { self.sound(pocket_ui::ui_sound::Sound::Nav); }
                    }
                    pause_list::StepEffect::Earlier(delta) => {
                        self.message.clear();
                        self.earlier_row.step(delta);
                    }
                    pause_list::StepEffect::Disc(delta) => {
                        self.message.clear();
                        if let Some(disc) = self.disc_row.as_mut() {
                            disc.step(delta);
                        }
                    }
                }
            }
            23 | 66 | 96 => self.activate_list(),
            99 => {
                self.menu = Menu::Controls;
                self.scroll = 0;
            }
            _ => (),
        }
    }
    /// What the game has for the Options page's rows, as Linux decides it (`opt_entries`): Emulator when the core has
    /// options, Controls always (Hold to toggle), Cheats when the game has any.
    fn opt_has(&self) -> pause_options::Has {
        // Restart game where From the start can be, and in Hardcore (a reset is allowed there). Kids Mode has no Load.
        pause_options::Has { emulator: !self.options.is_empty(), controls: true, cheats: self.cheats.is_some(), restart: !self.kids_mode && !self.recovery_required }
    }
    /// The page the list menu shows under Options, Linux's (`pause_options`, `main.rs` `paint_options`): the top page
    /// (Picture ›, Emulator ›, Controls ›, Cheats ›, Speed, rumble, fan ›, Zoom ›, Keep for, Restore defaults, Screenshot)
    /// or the page it opened, each row with its value and line, and what it does.
    fn list_option_rows(&self) -> (Vec<pocket_ui::pause_page::OptRow>, Vec<OptTarget>) {
        use pocket_ui::pause_page::OptRow;
        let mut rows = Vec::new();
        let mut targets = Vec::new();
        let keep_game = self.picture.for_game();
        let Some(page) = self.nav.page else {
            for entry in pause_options::top(self.opt_has()) {
                let value = match entry {
                    pause_options::Entry::Keep => pause_options::keep_label(keep_game).to_string(),
                    // A page's row ends in its angle with a value too ("2 on ›"), as Linux's Cheats row.
                    pause_options::Entry::Cheats => match self.cheats.as_ref().map_or(0, |c| c.enabled()) {
                        0 => ">".to_string(),
                        on => format!("{on} on >"),
                    },
                    e if e.opens() => ">".to_string(),
                    _ => String::new(),
                };
                let (label, desc) = if entry == pause_options::Entry::Restore && self.profile_summary.is_some() {
                    ("Reset to recommended", "Clears your changes and restores the recommended settings for this game.")
                } else {
                    (entry.label(), entry.desc(keep_game))
                };
                rows.push(OptRow::new(label, value, desc));
                targets.push(OptTarget::Top(entry));
            }
            return (rows, targets);
        };
        match page {
            pause_options::Entry::Picture => {
                // Linux's Picture rows for this console and these values (sub-rows such as the frame's finish only under their row's value).
                let values = self.picture.values();
                let range = pocket_ui::render_scale::here_for_core(&self.system, &self.dual.core);
                let core = (!self.dual.core.is_empty()).then_some(self.dual.core.as_str());
                for setting in pause_options::picture_settings_for(&self.system, core, range, &values) {
                    let value = pause_options::setting_value_of(setting.key, &self.system, range, &values);
                    let label = pocket_ui::option_table::label_in(setting, value, true);
                    rows.push(OptRow::new(setting.name, label, pause_options::setting_desc(setting.key, &self.system, range, &values)));
                    targets.push(OptTarget::Picture(setting.key));
                }
            }
            pause_options::Entry::Extras => {
                for entry in pause_options::EXTRAS_ROWS {
                    let value = match entry {
                        pause_options::Entry::FastForward => pause_options::ff_label(self.picture.ff_speed),
                        pause_options::Entry::FastForwardButton => self.picture.hotkeys.ff_trigger.label(),
                        pause_options::Entry::FastForwardMode => self.picture.hotkeys.ff_mode.label(),
                        pause_options::Entry::Rewind => pause_options::earlier_label(self.picture.rewind),
                        pause_options::Entry::RewindButton => self.picture.hotkeys.rw_trigger.label(),
                        pause_options::Entry::Earlier => pause_options::earlier_label(self.picture.earlier_on(&self.system)),
                        pause_options::Entry::Rumble => pause_options::rumble_label(self.picture.value(pause_options::RUMBLE_KEY)),
                        _ => pause_options::over_game_label(self.picture.over_game),
                    };
                    let desc: std::borrow::Cow<'static, str> = match entry {
                        pause_options::Entry::FastForward => pause_options::ff_desc_for(self.picture.hotkeys).into(),
                        pause_options::Entry::Rewind => pause_options::rewind_desc_for(self.picture.hotkeys).into(),
                        _ => entry.desc(keep_game).into(),
                    };
                    rows.push(OptRow::new(entry.label(), value, desc));
                    targets.push(OptTarget::Top(entry));
                }
            }
            pause_options::Entry::Emulator => {
                // Linux's Emulator page (`core_options::page_rows`): the core's categories as pages, then its options.
                let shown = pocket_ui::core_options::page_rows(&self.option_categories, &self.options, self.nav.cat, pocket_ui::core_options::RESTART_NOTE, |o| o.current.clone());
                let entries = pocket_ui::core_options::page_entries(&self.option_categories, &self.options, self.nav.cat);
                for ((name, value, desc), entry) in shown.into_iter().zip(entries) {
                    rows.push(OptRow::new(name, value, desc));
                    targets.push(match entry {
                        pocket_ui::core_options::PageEntry::Category(c) => OptTarget::Category(c),
                        // The core's option `k` is row `ROWS + 1 + k` of `display_options` (after the picture's and Hold to toggle).
                        pocket_ui::core_options::PageEntry::Option(k) => OptTarget::Option(picture::ROWS + 1 + k),
                    });
                }
            }
            pause_options::Entry::Controls => {
                // Linux's Controls page (`controls::ControlsPage`, the rows `emu_menu` shows): the sticks, each button,
                // Hold to toggle, Reset controls.
                for (i, (name, value, desc)) in self.pad_page.rows_in(self.dual_split_active()).into_iter().enumerate() {
                    rows.push(OptRow::new(name, value, desc));
                    targets.push(OptTarget::Control(i));
                }
            }
            pause_options::Entry::Cheats => {
                if let Some(cheats) = &self.cheats {
                    for (i, row) in cheats.rows().into_iter().enumerate() {
                        rows.push(OptRow { fixed: !cheats.actionable(i), ..OptRow::new(row.name, row.value, row.desc) });
                        targets.push(OptTarget::Cheat(i));
                    }
                }
            }
            _ => (),
        }
        (rows, targets)
    }
    /// The selected row's target, the selection kept on the page (never past the end).
    fn opt_target(&mut self) -> Option<OptTarget> {
        let (_, targets) = self.list_option_rows();
        if self.nav.sel >= targets.len() {
            self.nav.sel = 0;
        }
        targets.get(self.nav.sel).copied()
    }
    /// The Options page's keys: Up/Down go through the rows (round), Left/Right change a value (L1/R1 five values at a
    /// time on a long list, as Linux's), A opens a page or does the row, B goes back (`opt_back`).
    fn key_list_options(&mut self, key: i32) {
        let (_, targets) = self.list_option_rows();
        let n = targets.len();
        if n == 0 {
            return;
        }
        let at = self.nav.sel.min(n - 1);
        // Restore defaults and Restart game ask twice: only an A on the row right after the first one does it, once the
        // question could be read (`pause_options::Question`).
        let asked = std::mem::take(&mut self.asked);
        if !matches!(key, 23 | 66 | 96) {
            self.message.clear();
        }
        match key {
            19 => self.nav.step(-1, n),
            20 => self.nav.step(1, n),
            21 | 22 | 102 | 103 => {
                self.nav.sel = at;
                let delta = if matches!(key, 21 | 102) { -1 } else { 1 };
                // L1 and R1 skip five values of a long list (`core_options::LONG_LIST`), as the row's line says.
                let long = matches!(targets[at], OptTarget::Option(i) if self.display_options().get(i).is_some_and(|o| o.values.len() > pocket_ui::core_options::LONG_LIST));
                self.opt_change(if matches!(key, 102 | 103) && long { delta * pocket_ui::core_options::LONG_STEP } else { delta });
            }
            23 | 66 | 96 => {
                self.nav.sel = at;
                self.asked = asked;
                if asked == Default::default() {
                    self.message.clear();
                }
                self.opt_activate();
            }
            _ => (),
        }
    }
    /// Left/Right on the selected row: a value steps; a page, Zoom and Screenshot have none.
    fn opt_change(&mut self, delta: i32) {
        match self.opt_target() {
            Some(OptTarget::Picture(key)) => {
                // Linux's next value of the row (a Look its sharpness and effect), kept as Keep for says.
                let pairs = pause_options::setting_step(key, &self.system, pocket_ui::render_scale::here_for_core(&self.system, &self.dual.core), &self.picture.values(), delta);
                if let Err(error) = self.picture.set_values(&pairs) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
                self.overlay_size = None;
            }
            Some(OptTarget::Top(pause_options::Entry::Earlier)) => {
                let on = !self.picture.earlier_on(&self.system);
                if let Err(error) = self.picture.set_earlier(on) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
                // On again: the first moment comes 5 minutes of play from now.
                self.timeline.stop();
            }
            Some(OptTarget::Top(pause_options::Entry::FastForward)) => {
                let speed = pause_options::ff_step(self.picture.ff_speed, delta);
                if let Err(error) = self.picture.set_ff_speed(speed) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
            }
            Some(OptTarget::Top(pause_options::Entry::FastForwardButton)) => {
                let trigger = self.picture.hotkeys.ff_trigger.step(delta);
                if let Err(error) = self.picture.set_ff_trigger(trigger) {
                    self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED);
                } else {
                    self.speed.set_config(self.picture.hotkeys);
                }
            }
            Some(OptTarget::Top(pause_options::Entry::FastForwardMode)) => {
                let mode = self.picture.hotkeys.ff_mode.step(delta);
                if let Err(error) = self.picture.set_ff_mode(mode) {
                    self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED);
                } else {
                    self.speed.set_config(self.picture.hotkeys);
                }
            }
            Some(OptTarget::Top(pause_options::Entry::Rewind)) => {
                let on = !self.picture.rewind;
                if let Err(error) = self.picture.set_rewind(on) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
                // Off: the history goes (as pocket-core's `apply_settings`); on: it starts from this moment.
                self.speed.rewind.switch(self.picture.rewind);
            }
            Some(OptTarget::Top(pause_options::Entry::RewindButton)) => {
                let trigger = self.picture.hotkeys.rw_trigger.step(delta);
                if let Err(error) = self.picture.set_rw_trigger(trigger) {
                    self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED);
                } else {
                    self.speed.set_config(self.picture.hotkeys);
                }
            }
            Some(OptTarget::Top(pause_options::Entry::Rumble)) => {
                let next = pause_options::rumble_step(self.picture.value(pause_options::RUMBLE_KEY), delta);
                if let Err(error) = self.picture.set_values(&[(pause_options::RUMBLE_KEY, next.to_string())]) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
                pocket_ui::rumble::set_strength(pocket_ui::rumble::Strength::parse(next));
            }
            Some(OptTarget::Top(pause_options::Entry::OverGame)) => {
                let on = !self.picture.over_game;
                if let Err(error) = self.picture.set_over_game(on) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
                self.fps.restart();
            }
            // Keep for: the picture's "Save settings for" (this console, this game).
            Some(OptTarget::Top(pause_options::Entry::Keep)) => {
                if let Err(error) = self.picture.change(3, delta) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
            }
            Some(OptTarget::Option(i)) => {
                self.row = i;
                self.change_option(delta);
            }
            Some(OptTarget::Cheat(i)) => self.press_cheat(i),
            Some(OptTarget::Control(i)) => self.step_control(i, delta),
            _ => return,
        }
        self.sound(pocket_ui::ui_sound::Sound::Nav);
    }
    /// The Controls choices as kept from 17.11. until they moved into the game's settings (`ctl.*`, 18.11.): read once.
    fn legacy_control_path(&self) -> PathBuf {
        self.data.join("android-controls").join(format!("{}.ctl.json", self.key))
    }
    /// A step on the Controls page (`ControlsPage::step`, Linux's): applied at once, kept as `ctl.*` in the game's settings
    /// where it differs from the default and where Keep for says (this game or the console), as Linux keeps it.
    fn step_control(&mut self, row: usize, delta: i32) {
        let before = (self.pad_page.mapping, self.hold_button);
        let prefix = pocket_ui::controls::KEY_PREFIX;
        let kept = match self.pad_page.step(row, delta) {
            pocket_ui::controls::ControlsChange::Set(entries) => {
                let (mut set, mut remove) = (Vec::new(), Vec::new());
                for (key, value, default) in entries {
                    if default { remove.push(format!("{prefix}{key}")) } else { set.push((format!("{prefix}{key}"), value)) }
                }
                self.picture.set_controls(&set, &remove, false)
            }
            pocket_ui::controls::ControlsChange::Reset => self.picture.set_controls(&[], &[], true),
        };
        self.hold_button = self.pad_page.mapping.hold_toggle;
        self.held = Default::default();
        self.buttons = 0;
        if let Err(e) = kept {
            (self.pad_page.mapping, self.hold_button) = before;
            self.pad_page.browse = None;
            self.message = said(e, pocket_ui::save_trouble::SETTING_FAILED);
        }
    }
    /// The Controls choices from the game's settings (`ctl.*`), the older files of 17.11. taken over once.
    fn load_controls(&mut self) {
        let prefix = pocket_ui::controls::KEY_PREFIX;
        let has_ctl = |v: &std::collections::BTreeMap<String, String>| v.keys().any(|k| k.starts_with(prefix));
        let legacy = self.legacy_control_path();
        let hold_path = self.data.join("android-controls").join(format!("{}.json", self.key));
        if !has_ctl(&self.picture.values()) {
            let mut set: Vec<(String, String)> = pocket_ui::fsutil::read_json_or_backup::<std::collections::BTreeMap<String, String>>(&legacy).unwrap_or_default().into_iter().filter(|(k, _)| k.starts_with(prefix)).collect();
            // Hold to toggle from its own older file, Linux's way of writing it (`Mapping::hold_value`).
            if let Some(b) = pocket_ui::fsutil::read_json_or_backup::<Option<u8>>(&hold_path).flatten().filter(|b| *b < 16 && !(2..8).contains(b)) {
                let mut m = pocket_ui::controls::Mapping::defaults(&self.system);
                m.hold_toggle = Some(b);
                set.push((format!("{prefix}{}", pocket_ui::controls::HOLD_KEY), m.hold_value().to_string()));
            }
            if !set.is_empty() {
                match self.picture.set_controls(&set, &[], false) {
                    Ok(()) => log::info!("player controls: {} older choices moved into the game's settings", set.len()),
                    // Kept where they are: tried again at the next start.
                    Err(e) => {
                        log::warn!("player controls: older choices not moved: {e}");
                        return self.controls_from_settings();
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&legacy);
        let _ = std::fs::remove_file(&hold_path);
        self.controls_from_settings();
    }
    /// The Controls page and the pad's input from the game's settings as they are now.
    fn controls_from_settings(&mut self) {
        self.pad_page.system = self.system.clone();
        self.pad_page.mapping = pocket_ui::controls::Mapping::from_values(&self.system, &self.picture.values());
        self.pad_page.targets = play_cards::targets(&self.system, &self.control_names);
        self.hold_button = self.pad_page.mapping.hold_toggle;
        self.pad_page.browse = None;
    }
    /// A cheat's row: on or off (a line that only explains does nothing), the codes to the core at once.
    fn press_cheat(&mut self, i: usize) {
        if let Some(cheats) = self.cheats.as_mut() {
            match cheats.try_press(i) {
                Ok(true) => {
                    let codes = cheats.codes();
                    self.core.set_cheats(&codes);
                }
                Err(e) => self.message = said(e.into(), pocket_ui::save_trouble::SETTING_FAILED),
                _ => (),
            }
        }
    }
    /// A on the selected row.
    fn opt_activate(&mut self) {
        match self.opt_target() {
            Some(OptTarget::Top(entry @ (pause_options::Entry::Picture | pause_options::Entry::Emulator | pause_options::Entry::Controls | pause_options::Entry::Cheats | pause_options::Entry::Extras))) => {
                // Opening Controls starts fresh: no earlier row's steps are undone by the next one.
                if matches!(entry, pause_options::Entry::Controls) { self.pad_page.browse = None; }
                self.nav.open(entry);
                self.live_key = None;
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
            }
            Some(OptTarget::Category(cat)) => {
                self.nav.open_category(cat);
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
            }
            Some(OptTarget::Top(pause_options::Entry::Zoom)) => self.open_list_zoom(),
            Some(OptTarget::Top(pause_options::Entry::Restore)) => {
                let now = Instant::now();
                if !self.asked.answered(now) {
                    self.asked.ask(now);
                    self.message = pause_options::RESTORE_ASK.into();
                } else {
                    self.asked = Default::default();
                    self.restore_defaults();
                }
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
            }
            Some(OptTarget::Top(pause_options::Entry::RestartGame)) => {
                let now = Instant::now();
                if !self.asked.answered(now) {
                    self.asked.ask(now);
                    self.message = pause_options::RESTART_ASK.into();
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                } else {
                    // The same as Load → From the start.
                    self.asked = Default::default();
                    self.start_over();
                    self.sound(pocket_ui::ui_sound::Sound::Confirm);
                    self.back_to_game_saying(pause_list::FROM_START_DONE.into());
                }
            }
            Some(OptTarget::Top(pause_options::Entry::Screenshot)) => {
                // The sheet's Screenshot (its sound and line), then back on this row.
                self.menu = Menu::Pause;
                self.row = 5;
                self.activate();
                self.menu = Menu::Options;
            }
            Some(OptTarget::Cheat(i)) => self.press_cheat(i),
            Some(OptTarget::Top(_) | OptTarget::Picture(_) | OptTarget::Option(_) | OptTarget::Control(_)) => {
                self.opt_change(1);
            }
            None => (),
        }
    }
    /// Restore defaults (Linux's): the picture's, Earlier's, Over the game's and `opt.*` choices for the console and
    /// the game go, and every emulator option reloads back to its recommended default (device tier + game profile +
    /// curation + core default). Resolution's default comes with the next start.
    fn restore_defaults(&mut self) {
        let failed = self.picture.restore_defaults().err();
        self.speed.set_config(self.picture.hotkeys);
        pocket_ui::rumble::set_strength(pocket_ui::rumble::Strength::Medium);
        let mut reset_saved: Vec<(String, String)> = Vec::new();
        let (_, ws) = pocket_ui::dc_widescreen::for_start(&self.system, &self.dual.core, None);
        reset_saved.extend(ws.into_iter().map(|(k, v)| (k.to_string(), v)));
        if self.dual.split.is_some() {
            let mut forced: Vec<(&str, &str)> = Vec::new();
            pocket_ui::ds_dual::place(&self.dual.core, &mut forced);
            reset_saved.extend(forced.into_iter().map(|(k, v)| (k.to_string(), v.to_string())));
        }
        self.core.reload_options(&reset_saved);
        (self.option_categories, self.options) = self.core.options_snapshot();
        self.picture.sync_core_colour(&self.options);
        self.hold_button = None;
        self.held = Default::default();
        // Controls back to the console's own (their `ctl.*` went with the game's settings), as Linux's
        // `emu_menu::restored`.
        self.pad_page.mapping = pocket_ui::controls::Mapping::defaults(&self.system);
        self.pad_page.browse = None;
        self.overlay_size = None;
        self.fps.restart();
        self.message = failed.map_or_else(|| pause_options::RESTORE_DONE.into(), |error| said(error, pocket_ui::save_trouble::SETTING_FAILED));
        log::info!("player options: restored defaults");
    }
    /// B on the Options page: a category goes back to the Emulator page onto its row, a page to the top page onto its
    /// row; the top page is the caller's (the pause menu).
    fn opt_back(&mut self) -> bool {
        self.message.clear();
        self.nav.back()
    }
    fn display_options(&self) -> Vec<FileOption> {
        let mut options = self.picture.options();
        let choices = play_cards::targets(&self.system, &self.control_names);
        let mut values = vec![pocket_ui::core_options::FileValue {value:"none".into(), label:"Off".into()}];
        values.extend(choices.iter().filter(|t| pocket_ui::controls::can_hold(t.id)).map(|t| pocket_ui::core_options::FileValue {value:t.id.to_string(),label:t.label.clone()}));
        options.push(FileOption {key:"hold_toggle".into(), label:"Hold to toggle".into(), current:self.hold_button.map_or("none".into(),|b|b.to_string()), values, category:Some("Controls".into()), ..Default::default()});
        // The emulator's options in a player's words where we have them ("Less sprite flicker", not "PPU No sprite limit").
        options.extend(self.options.iter().cloned().map(|mut o| { pocket_ui::core_options::make_plain(&mut o); o }));
        for (row, option) in options.iter_mut().enumerate() { option.category = Some(Self::section(row).into()); }
        if let Some(cheats) = &self.cheats {
            for (i, row) in cheats.rows().into_iter().enumerate() {
                let actionable = cheats.actionable(i);
                options.push(FileOption { key:format!("cheat.{i}"), label:row.name, info:row.desc, current:row.value,
                    values: if actionable { ["Off", "On"].into_iter().map(|s| pocket_ui::core_options::FileValue {value:s.into(),label:s.into()}).collect() } else {vec![]},
                    category:Some("Cheats".into()), ..Default::default() });
            }
        }
        // A game of several discs (an `.m3u`, a multi-disc `.pbp`): which one is in, as the handhelds' Disc row
        // (`pocket_ui::disc`). Last, so the rows above keep their places.
        if let Some((at, count)) = self.core.disc().filter(|(_, count)| *count > 1) {
            options.push(FileOption { key: DISC_ROW.into(), label: "Disc".into(), current: at.to_string(),
                values: (0..count).map(|i| pocket_ui::core_options::FileValue { value: i.to_string(), label: format!("Disc {} of {}", i + 1, count) }).collect(),
                category: Some("Controls".into()), ..Default::default() });
        }
        options
    }
    fn section(row: usize) -> &'static str {
        if row < picture::ROWS { "Picture" } else if row == picture::ROWS { "Controls" } else { "Emulator" }
    }
    fn rows(&self) -> Vec<String> {
        if self.menu == Menu::Options {
            let mut rows: Vec<_> = self.display_options().iter().map(|o| format!("{} · {}", o.label, o.label_of(&o.current))).collect();
            rows.push("Back".into());
            return rows;
        }
        // Hardcore: Save, Load and Earlier stay in their places (the rows are matched by number), grey, and say why.
        let place = if self.hardcore() { "Off in Hardcore".to_string() } else { self.place_name(self.cur.save) };
        let mut rows: Vec<String> = vec![
            "Continue".into(),
            format!("Save · {place}"),
            format!("Load · {place}"),
            "Earlier".into(),
            "Options".into(),
            "Screenshot".into(),
            "Controls".into(),
            "Zoom".into(),
            self.quit_label().unwrap_or("Save & quit").into(),
        ];
        // Only in a game with an account signed in (RetroAchievements); the row comes last so the others keep their numbers.
        if self.ra.is_some() { rows.push("Achievements".into()); }
        rows
    }
    /// The last row where it isn't Save & quit.
    fn quit_label(&self) -> Option<&'static str> {
        if self.recovery_required { Some("Return to library") } else { self.quit_unsaved.map(|_| pocket_ui::save_trouble::QUIT_WITHOUT_SAVING) }
    }
    fn place_name(&self, place: usize) -> String {
        if self.place_path(place) == self.undo.path() { "Before load".into() }
        else { place_name(place, self.filled_slots.len()) }
    }
    /// Where Load reads: its own cursor in the list menu (Linux's `load_at`), the one picker on the touch sheet, whose Save
    /// and Load buttons share it.
    fn load_place(&self) -> usize {
        if self.list_menu { self.cur.load } else { self.cur.save }
    }
    /// The slot picker's places: the slots, then the kept moments.
    fn places(&self) -> usize {
        self.filled_slots.len() + self.kept.len()
    }
    /// The file at a picker place (`cur.save` for Save, `load_place` for Load).
    fn place_path(&self, place: usize) -> PathBuf {
        match place.checked_sub(self.filled_slots.len()) {
            Some(kept) => self.kept.get(kept).cloned().unwrap_or_default(),
            None => pocket_ui::slots::state_path(&self.base, place),
        }
    }
    /// The list menu's Load is on From the start, where it can be: not in Hardcore (Linux's Load row is gone there) and
    /// not while a load waits to be recovered.
    fn at_start(&self) -> bool {
        self.cur.start && self.list_menu && !self.hardcore() && !self.recovery_required
    }
    /// Load → From the start, as pocket-core's `start_over`: the console's reset button and nothing else. The battery save
    /// and the cartridge clock stay (`Core::restart`), so do the slots and the moment on the card until the next Save &
    /// quit replaces it; no Before load is written. Achievements wait for the game again, and rewind forgets the timeline
    /// left behind. A core that can't be reset starts again instead (`start_again`).
    fn start_over(&mut self) {
        self.cur.start = false;
        if self.core.watched() {
            self.start_again(Again::Over);
            return;
        }
        self.core.restart();
        if let Some(ra) = &mut self.ra { ra.reset(); }
        self.speed.forget();
        self.held = Default::default();
        self.buttons = 0;
        self.core.set_analog([0; 4]);
        log::info!("player started over");
    }
    fn change_option(&mut self, delta: i32) {
        // Back, Advanced and the list menu's Zoom and Screenshot have no value to change.
        if self.row >= self.display_options().len() {
            return;
        }
        let cheats = self.cheats.as_ref().map_or(0, |c| c.rows().len());
        if self.row == self.options.len() + picture::ROWS + 1 + cheats {
            // The Disc row: the tray opens, the other disc goes in, it closes (`Core::set_disc`).
            if let Some((at, count)) = self.core.disc().filter(|(_, count)| *count > 1) {
                let next = (at as i32 + delta).rem_euclid(count as i32) as u32;
                if self.core.set_disc(next) {
                    log::info!("player disc {} of {count}", next + 1);
                } else {
                    self.message = pocket_ui::i18n::tr("Couldn't change the disc");
                }
            }
            return;
        }
        if self.row < picture::ROWS {
            if let Err(error) = self.picture.change(self.row, delta) { self.message = said(error, pocket_ui::save_trouble::SETTING_FAILED); }
            self.overlay_size = None;
            return;
        }
        if self.row == picture::ROWS {
            let choices = play_cards::targets(&self.system, &self.control_names);
            let ids: Vec<_> = std::iter::once(None).chain(choices.iter().filter(|t| pocket_ui::controls::can_hold(t.id)).map(|t| Some(t.id))).collect();
            let at = ids.iter().position(|id| *id == self.hold_button).unwrap_or(0);
            let before=self.hold_button;
            self.hold_button = ids[(at as i32 + delta).rem_euclid(ids.len() as i32) as usize];
            self.held = Default::default();
            // Linux's ctl.hold_toggle in the game's settings, as the handhelds' Controls page keeps it (`ControlsPage`).
            self.pad_page.mapping.hold_toggle = self.hold_button;
            let key = format!("{}{}", pocket_ui::controls::KEY_PREFIX, pocket_ui::controls::HOLD_KEY);
            let kept = if self.hold_button == pocket_ui::controls::Mapping::defaults(&self.system).hold_toggle {
                self.picture.set_controls(&[], &[key], false)
            } else {
                self.picture.set_controls(&[(key, self.pad_page.mapping.hold_value().to_string())], &[], false)
            };
            if let Err(e) = kept {self.hold_button=before;self.pad_page.mapping.hold_toggle=before;self.message = said(e, pocket_ui::save_trouble::SETTING_FAILED);}
            return;
        }
        let cheat_start = self.options.len() + picture::ROWS + 1;
        if self.row >= cheat_start {
            if let Some(cheats) = self.cheats.as_mut() {
                match cheats.try_press(self.row - cheat_start) {
                    Ok(true) => { let codes = cheats.codes(); self.core.set_cheats(&codes); },
                    Err(e) => self.message = said(e.into(), pocket_ui::save_trouble::SETTING_FAILED),
                    _ => (),
                }
            }
            return;
        }
        let Some(option) = self.options.get_mut(self.row - picture::ROWS - 1) else { return };
        if option.values.is_empty() {
            return;
        }
        let at = option.values.iter().position(|v| v.value == option.current).unwrap_or(0);
        let i = (at as i32 + delta).rem_euclid(option.values.len() as i32) as usize;
        let value = option.values[i].value.clone();
        let key = option.key.clone();
        if self.core.set_option(&key, &value) {
            if pocket_ui::render_scale::CORE_KEYS.contains(&key.as_str()) {
                self.speed.rewind.rearm();
            }
            let prev = std::mem::replace(&mut option.current, value.clone());
            let kept = self.picture.keep_core_option(option, &value);
            if let Err(e) = kept {
                self.core.set_option(&key, &prev);
                if let Some(opt) = self.options.get_mut(self.row - picture::ROWS - 1) {
                    opt.current = prev;
                }
                self.message = said(e, pocket_ui::save_trouble::SETTING_FAILED);
            }
            self.picture.sync_core_colour(&self.options);
        }
    }
    fn activate(&mut self) {
        if self.menu == Menu::Options {
            if self.row == self.display_options().len() + 1 {
                // "Advanced (this emulator)": opens or closes its group.
                self.advanced_open = !self.advanced_open;
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
            } else if self.row == self.display_options().len() {
                self.menu = Menu::Pause;
                self.row = 0;
            } else {
                self.change_option(1);
                self.sound(pocket_ui::ui_sound::Sound::Confirm);
            }
            return;
        }
        let result = match self.row {
            0 => {
                self.pause(false);
                return;
            }
            // The slot picker: A there chooses nothing (Left/Right change the slot), and never falls to Save & quit below.
            pause_head::PICKER => return,
            1 | 2 | 3 if self.kids_mode => return,
            1 | 2 | 3 if self.hardcore() => Err(if self.row == 1 { pocket_ui::achievements::hardcore::NO_SAVE } else { pocket_ui::achievements::hardcore::NO_LOAD }.into()),
            1 | 2 | 3 if self.no_states.is_some() => Err(self.no_states.unwrap_or_default().into()),
            // A kept moment is the only copy of it: never written over.
            1 if self.cur.save >= self.filled_slots.len() => Err(KEPT_ONLY_LOADS.into()),
            1 => {
                let path = self.place_path(self.cur.save);
                let res = self.state(&path);
                if res.is_ok() {
                    self.sync_psp_memstick_out();
                }
                res
            }
            // An empty slot has nothing to load: its button is grey and says why, as Linux's Load row does.
            // On the touch sheet (no preview beside the rows), loading a filled manual slot asks for confirmation first.
            2 => match pocket_ui::slots::load_refusal(&self.filled_slots, self.load_place()) {
                Some(why) => Err(why),
                None => {
                    let place = self.load_place();
                    if !self.list_menu && place < self.filled_slots.len() {
                        if let Some(confirm) = pocket_ui::lower_deck::SlotConfirm::open_direct(&self.base, place, self.slot_policy()) {
                            self.slot_confirm = Some(confirm);
                            self.menu = Menu::SlotConfirm;
                            self.message.clear();
                            self.previews.clear();
                            self.overlay_size = None;
                            self.sound(pocket_ui::ui_sound::Sound::Nav);
                            return;
                        }
                    }
                    let path = self.place_path(place);
                    let res = self.load(&path);
                    // Remembered for Load's cursor only: Save still opens on its own slot (`pause_list::Cursors`).
                    if res.is_ok() && place < self.filled_slots.len() {
                        pocket_ui::slots::set_last_loaded_slot(&self.data, &self.system, &self.key, place);
                    }
                    res
                }
            },
            3 => {
                if !self.earlier_row.entries.iter().any(|e| !e.damaged()) {
                    Err(pocket_ui::save_trouble::NOTHING_EARLIER.into())
                } else {
                    // Touch has one Earlier button: successive presses move back through the same row as the pad.
                    while !self.earlier_row.loadable() { self.earlier_row.step(1); }
                    let loaded = self.load_earlier();
                    if loaded.is_ok() { self.earlier_row.step(1); }
                    loaded
                }
            }
            4 => {
                (self.option_categories, self.options) = self.core.options_snapshot();
                self.picture.sync_core_colour(&self.options);
                self.menu = Menu::Options;
                self.row = 0;
                self.scroll = 0;
                return;
            }
            5 => self.screenshot(),
            6 => {
                self.menu = Menu::Controls;
                self.scroll = 0;
                return;
            }
            7 => {
                self.menu = Menu::Zoom;
                self.zoom = play_cards::Zoom::new(&self.system);
                return;
            }
            9 if self.ra.is_some() => {
                self.menu = Menu::Achievements;
                self.scroll = 0;
                self.refresh_achievements(true);
                return;
            }
            _ => {
                if self.recovery_required { self.quit = true; self.audio.take(); self.leave_last_picture(false); return; }
                match self.quit_unsaved {
                    // The press that failed may still be held or come twice: the new meaning of the row needs one of its own.
                    Some(since) if since.elapsed() < QUIT_AGAIN_AFTER => return,
                    Some(_) => {
                        self.quit_without_saving();
                        return;
                    }
                    None => {}
                }
                let saved = self.save_and_quit();
                if saved.is_err() {
                    self.quit_unsaved = Some(Instant::now());
                    // Continue is chosen, as in Linux's question: the game goes on unless the player picks the row below.
                    self.list_sel = 0;
                }
                saved
            }
        };
        self.sound(if result.is_err() {
            pocket_ui::ui_sound::Sound::Error
        } else if self.row == 5 {
            pocket_ui::ui_sound::Sound::Shutter
        } else {
            pocket_ui::ui_sound::Sound::Confirm
        });
        let slot = self.cur.save + 1;
        let load = self.load_place();
        self.last_ok = result.is_ok();
        self.message = match (result, self.row) {
            (Ok(()), 1) => format!("Saved to slot {slot}"),
            (Ok(()), 2) if load >= self.filled_slots.len() => "Loaded the kept moment".into(),
            (Ok(()), 2) => format!("Loaded slot {}", load + 1),
            (Ok(()), 3) => "Loaded an earlier moment".into(),
            (Ok(()), 5) => "Screenshot saved".into(),
            (Ok(()), _) => "Saved".into(),
            (Err(e), row) => said(e, match row {
                2 | 3 => pocket_ui::save_trouble::LOAD_FAILED,
                5 => pocket_ui::save_trouble::SCREENSHOT_FAILED,
                _ => pocket_ui::save_trouble::MOMENT_FAILED,
            }),
        };
    }
    fn input_mode(&mut self, touch: bool) {
        if self.touch_visible != touch {
            self.touch_visible = touch;
            self.overlay_size = None;
            self.release_touch();
            // The touch controls coming back never let go of what the gamepad holds: its own releases do that (a tap on a
            // handheld with buttons let go of every held button, an Android analysis 02.12.2026). A gamepad taking over
            // starts from nothing held.
            if !touch {
                self.buttons = 0;
                self.stick_buttons = 0;
                self.held = Default::default();
                self.core.set_analog([0;4]);
                self.pulses = 0;
            }
        }
    }
    /// What the fingers hold lets go: the touch pad's presses, the DS stylus, a drag on the menu. The gamepad's buttons stay.
    fn release_touch(&mut self) {
        self.fingers.clear();
        self.touch_pulses = 0;
        self.stylus.clear();
        self.core.set_pointer(None);
        self.stylus_finger = None;
        self.menu_drag = None;
    }
    fn slot_controls(&self) -> Vec<(Area, i32, &'static str)> {
        if !self.paused || self.menu != Menu::Pause {
            return Vec::new();
        }
        // The sheet's slot picker arrows, for touch and controller alike.
        vec![
            (self.slot_arrows[0], 102, "Previous slot"),
            (self.slot_arrows[1], 103, "Next slot"),
        ]
    }
    fn touch(&mut self, id: i32, x: f32, y: f32, phase: i32) -> bool {
        // Which fingers are down, for the double tap that brings the touch controls back (`TouchReveal`): every finger,
        // also one that went down while the controls were shown or a menu was open.
        match phase {
            0 => self.touch_reveal.down(id),
            2 => self.touch_reveal.lift(id),
            _ => (),
        }
        if phase == 0 && self.reminder.take().is_some() {
            self.pacer.restart();
            self.pacing.pause();
            self.swallow = Some(id);
            self.overlay_size = None;
            return true;
        }
        if phase == 0 {
            self.crt_done = true;
        }
        if phase == 3 {
            // Android cancelled the touches (palm rejection, a system gesture): only what the fingers held lets go.
            self.release_touch();
            self.touch_reveal.cancel();
            if self.touch_visible {
                // The touch pad's analog stick (`play_cards::touch_analog`) lives in the core's analog state.
                self.core.set_analog([0;4]);
            }
            self.swallow = None;
            self.dragging = false;
            self.zoom_fingers.clear();
            self.zoom_distance = None;
            self.overlay_size = None;
            return !self.paused;
        }
        if phase == 0 && !self.touch_visible && !self.paused {
            // A gamepad plays: a single touch never lets go of its held buttons nor brings the touch controls up (a palm, a
            // thumb on the screen's edge). On the DS's touch screen the press is the stylus's (below); a double tap brings
            // the controls back on purpose. A paused game's menu takes taps as it is, the controls staying hidden.
            let (lx, ly) = self.logical_point(x, y);
            let on_ds_screen = pocket_ui::ds_dual::is_dual_system(&self.system) && self.stylus_area().is_some_and(|a| a.contains(lx, ly));
            match self.touch_reveal.press(Instant::now(), id, lx, ly, on_ds_screen) {
                pocket_ui::android_pads::HiddenTouch::Stylus => {}
                pocket_ui::android_pads::HiddenTouch::Reveal => {
                    self.input_mode(true);
                    // The second tap only reveals: it fires no button that was invisible a moment ago.
                    self.swallow = Some(id);
                    return true;
                }
                pocket_ui::android_pads::HiddenTouch::Nothing => {
                    self.swallow = Some(id);
                    return true;
                }
            }
        }
        if self.swallow == Some(id) {
            if phase == 2 {
                self.swallow = None;
            }
            return false;
        }
        let (x, y) = self.logical_point(x, y);
        // The list menu (a game from the Handheld view) and slot confirmation: a tap on a row acts, on a hint key sends that key.
        if self.paused && (self.menu == Menu::SlotConfirm || (self.list_menu && (matches!(self.menu, Menu::Pause | Menu::Options | Menu::Achievements) || (self.menu == Menu::Zoom && self.from_options)))) {
            // Only a finger pressed on the open menu taps it: one that was down before (on the game, the Pause pill or a
            // second finger on the touch pad) lifts without doing anything (`pause` clears `menu_drag`).
            if phase == 0 {
                self.menu_drag = Some((id, x, y));
            }
            if let Some((_, down_x, down_y)) = self.menu_drag.filter(|&(finger, _, _)| phase == 2 && finger == id) {
                self.menu_drag = None;
                let (down, up) = ((down_x, down_y), (x, y));
                if let Some(b) = player_touch::tapped(&self.list_hint_hits, down, up) {
                    // The pill's key as the pad sends it: B, A and both halves of "< > Slot" / "< > Change" (04.12.2026:
                    // only B and A took a tap).
                    if let Some(key) = pocket_ui::pad::android::key(b) {
                        self.key(key, true);
                    }
                } else if let Some(i) = player_touch::tapped(&self.list_hits, down, up) {
                    if self.menu == Menu::SlotConfirm {
                        if i < pocket_ui::lower_deck::ConfirmChoice::ALL.len() {
                            let choice = pocket_ui::lower_deck::ConfirmChoice::from_index(i);
                            if let Some(confirm) = self.slot_confirm.as_mut() {
                                confirm.choice = choice;
                            }
                            self.execute_slot_confirm();
                        }
                    } else if self.menu == Menu::Achievements {
                        self.ach_sel = i;
                    } else if self.menu == Menu::Pause {
                        let rows = self.list_rows();
                        if self.list_sel != i && rows.get(i).is_some_and(|r| pause_list::touch_selects_first(r.item)) {
                            // Tapping Save or Load from another row selects it first so its slot and preview show before acting.
                            self.list_sel = i;
                            self.message.clear();
                            self.sound(pocket_ui::ui_sound::Sound::Nav);
                        } else {
                            self.list_sel = i;
                            self.activate_list();
                        }
                    } else if self.list_option_rows().1.get(i).is_some() {
                        // A finger on another row takes a question back, as moving there with the pad does.
                        if self.nav.sel != i {
                            self.asked = Default::default();
                            self.message.clear();
                        }
                        self.nav.sel = i;
                        self.opt_activate();
                    }
                }
            }
            // A tap that went back to the game (Continue, a save, a load, From the start): true asks Java to draw
            // continuously again, else the game stood still until the next touch.
            return !self.paused;
        }
        if self.paused && self.menu == Menu::Zoom {
            if phase == 2 && self.hits.iter().any(|(a,_,_)| a.contains(x,y)) {
                self.key(4,true);
                return false;
            }
            let previous = self.zoom_fingers.insert(id,(x,y));
            if phase == 1 {
                let points:Vec<_>=self.zoom_fingers.values().copied().collect();
                if points.len() == 2 {
                    let distance=((points[0].0-points[1].0).powi(2)+(points[0].1-points[1].1).powi(2)).sqrt();
                    if let Some(before)=self.zoom_distance {if before > 1.0 {self.zoom.magnify(distance/before);}}
                    self.zoom_distance=Some(distance);
                } else if let Some((px,py))=previous {
                    let travel=(self.zoom.scale-1.0).max(0.1);
                    self.zoom.pan((px-x)/self.logical.0 as f32/travel,(py-y)/self.logical.1 as f32/travel);
                }
            }
            if phase == 2 {self.zoom_fingers.remove(&id);self.zoom_distance=None;}
            return false;
        }
        if self.paused && matches!(self.menu, Menu::Controls | Menu::Recovery | Menu::Achievements) {
            if phase == 0 {self.menu_drag=Some((id,x,y));}
            if phase == 2 {
                if let Some((_,_,sy))=self.menu_drag.take() {
                    if (y-sy).abs()>30.0 {self.scroll=(self.scroll + if y<sy {3} else {-3}).clamp(0,self.scroll_max);}
                    else if self.hits.iter().any(|(a,_,_)|a.contains(x,y)) {self.key(4,true);}
                }
            }
            return !self.paused;
        }
        if self.paused {
            // A tap activates directly. A finger that travelled is a drag: it scrolls the Options page, else it is nothing.
            if phase == 0 {
                self.menu_drag = Some((id, x, y));
                self.scroll_base = self.scroll;
                self.dragging = false;
            }
            if phase == 1 {
                if let Some((_, _, sy)) = self.menu_drag.filter(|(finger, _, _)| *finger == id) {
                    if self.dragging || (y - sy).abs() > 24.0 {
                        self.dragging = true;
                        if self.menu == Menu::Options {
                            let scroll = (self.scroll_base as f32 - (y - sy)) as i32;
                            self.scroll = scroll.clamp(0, self.scroll_max);
                        }
                    }
                }
            }
            if phase == 2 {
                let drag = self.menu_drag.take().filter(|(finger, _, _)| *finger == id);
                let moved = drag.is_some_and(|(_, sx, sy)| self.dragging || (x - sx).abs().max((y - sy).abs()) > 35.0);
                self.dragging = false;
                if drag.is_none() || moved {
                    return false;
                }
                if let Some(key) = self.slot_controls().iter().find(|(a, _, _)| a.contains(x, y)).map(|(_, key, _)| *key) {
                    self.key(key, true);
                } else if let Some((row, step)) = self.option_arrows.iter().find(|(a, _, _, _)| a.contains(x, y)).map(|(_, row, step, _)| (*row, *step)) {
                    if self.menu == Menu::Options {
                        self.row = row;
                        self.change_option(step);
                        self.sound(pocket_ui::ui_sound::Sound::Nav);
                    }
                } else if let Some(row) = self.hits.iter().find(|(a, _, _)| a.contains(x, y)).map(|(_, row, _)| *row) {
                    self.row = row;
                    self.activate();
                }
            }
            return !self.paused;
        }
        if phase == 0 && self.menu_button.contains(x, y) {
            self.pause(true);
            // The finger that opened the menu lifts over it: that lift is no tap on the menu. In landscape the Pause pill
            // sits where the Handheld view's list menu draws Continue and Save, and the lift saved the game and went back
            // to it (0.8.1, Galaxy A06, Discord 02.12.2026). `pause` clears the swallow, so it is set after.
            self.swallow = Some(id);
            return false;
        }
        // Hidden controls press nothing (their areas and the D-pad's circle stay from their last paint).
        let control_bits = if self.touch_visible { self.bits_at(x, y) } else { 0 };
        if pocket_ui::ds_dual::is_dual_system(&self.system) {
            if phase == 0 && control_bits == 0 && self.stylus_finger.is_none() && self.stylus_area().is_some_and(|a| a.contains(x, y)) {
                self.stylus_finger = Some(id);
            }
            if self.stylus_finger == Some(id) {
                let point = if phase == 2 {
                    None
                } else if let Some(a) = self.stylus_area().filter(|_| self.gfx.crop.is_some()) {
                    // Split: this display shows the DS or 3DS lower screen alone (`ds_dual::pointer_for`).
                    let profile = self.dual_frame_size()
                        .and_then(pocket_ui::ds_dual::profile)
                        .unwrap_or(if self.system == "3ds" { pocket_ui::ds_dual::DualProfile::N3ds } else { pocket_ui::ds_dual::DualProfile::Nds });
                    pocket_ui::ds_dual::pointer_for(profile, pocket_ui::ds_dual::Half::Bottom, pocket_ui::ds_dual::Rect::new(a.x, a.y, a.w, a.h), (x, y), true)
                } else {
                    self.stylus_area().filter(|a| a.contains(x, y)).map(|a| {
                        (
                            ((x - a.x as f32) / a.w.max(1) as f32 * 65534.0 - 32767.0) as i16,
                            ((y - a.y as f32) / a.h.max(1) as f32 * 65534.0 - 32767.0) as i16,
                        )
                    })
                };
                self.stylus.event(point);
                if phase == 2 {
                    self.stylus_finger = None;
                }
                return true;
            }
        }
        if phase == 2 {
            if let Some(bits) = self.fingers.remove(&id) {
                if bits != 0 {
                    self.pad_changed(bits);
                }
            }
        } else {
            let bits = control_bits;
            let before = self.fingers.insert(id, bits).unwrap_or(0);
            self.touch_pulses |= bits & !before;
            if self.haptics && bits & !before != 0 {
                // A tick for each new press (and for sliding onto another direction or button).
                let _ = pocket_ui::platform::android::strings("haptic", &[]);
            }
            if bits != before {
                // The pressed control lights up: the cached overlay is painted again, and only its rows are uploaded.
                self.pad_changed(bits ^ before);
            }
        }
        !self.paused
    }
    /// Pressed touch controls `changed` (pad bits): the overlay is painted again, but only the rows of those controls go to
    /// the GPU again (`pad_band`). The whole overlay is a window-sized texture (800x1872 on a 720x1600 phone); uploading it
    /// for every press or D-pad direction cost a weak phone a refresh, and with it a frame of sound (Galaxy A06, 02.12.2026).
    /// Whether the overlay shows only the touch pad: no note, save warning, achievement card, FPS or speed badge, reminder,
    /// held button or level bar (each of those repaints the whole overlay when it comes or goes).
    fn overlay_only_pad(&self) -> bool {
        self.touch_visible && self.reminder.is_none() && self.note.is_empty() && self.save_trouble.is_none() && !self.moment_failed
            && self.card_label.is_empty() && !(self.picture.over_game && !self.fps.line().is_empty()) && self.speed.badge.is_empty()
            && self.held.held().is_none() && self.level_bar.is_none()
    }
    /// The pad's rows `y0..y1` painted again (cleared, then the pad drawn clipped to them, `player_touch::clipped_to`).
    /// False when the pad's layout came out different from the one uploaded: the caller then paints it all.
    fn paint_pad_band(&mut self, (w, h): (i32, i32), game: Option<Area>, y0: i32, y1: i32) -> bool {
        if self.pixels.len() != (w * h) as usize || !(0 <= y0 && y0 < y1 && y1 <= h) {
            return false;
        }
        self.pixels[(y0 * w) as usize..(y1 * w) as usize].fill(0);
        let pressed = self.fingers.values().fold(0u16, |v, b| v | b);
        let mut c = Canvas::new(&mut self.pixels, w as u32, h as u32);
        let out = player_touch::clipped_to((y0, y1), || touch_controls(&mut c, &mut self.text, &self.system, (w, h), self.dp, game, pressed));
        (out.0 == self.controls && out.1 == self.dpad && out.2 == self.menu_button)
    }
    fn pad_changed(&mut self, changed: u16) {
        if self.overlay_size.is_none() {
            return;
        }
        // The D-pad's bits (up, down, left, right: 4-7) light its circle; the other bits their buttons' areas.
        let dpad = self.dpad.filter(|_| changed & 0xf0 != 0).map(|(_, cy, r)| ((cy - r * 1.5) as i32, (r * 3.0) as i32));
        let spans = self.controls.iter().filter(|(_, bit)| changed & (1 << bit) != 0).map(|(a, _)| (a.y, a.h)).chain(dpad);
        match pocket_ui::damage::band(spans, PAD_GLOW, self.logical.1 as i32) {
            Some((y0, y1)) => self.pad_band = Some(self.pad_band.map_or((y0, y1), |(a, b)| (a.min(y0), b.max(y1)))),
            None => self.overlay_size = None,
        }
    }
    /// The pad bits under (x, y): the buttons' areas, and the D-pad by the finger's angle from its centre (8 ways;
    /// a small dead middle; generous edges so a thumb can slide round it).
    fn bits_at(&self, x: f32, y: f32) -> u16 {
        let mut bits = self.controls.iter().filter(|(a, _)| a.contains(x, y)).fold(0u16, |v, (_, bit)| v | 1 << bit);
        if let Some((cx, cy, r)) = self.dpad {
            let (dx, dy) = (x - cx, y - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d > r * 0.18 && d < r * 1.35 {
                let sector = ((dy.atan2(dx).to_degrees() + 360.0 + 22.5) % 360.0 / 45.0) as u8;
                // 0 right, 1 down-right, 2 down, 3 down-left, 4 left, 5 up-left, 6 up, 7 up-right.
                let (right, down, left, up) = (1 << 7, 1 << 5, 1 << 6, 1 << 4);
                bits |= [right, right | down, down, down | left, left, left | up, up, up | right][sector as usize % 8];
            }
        }
        bits
    }
    fn input_top(&self) -> f32 {
        self.top as f32
    }
    /// A touch's window pixels in the overlay's logical pixels (where `hits`, `controls` and `game_area` live).
    fn logical_point(&self, x: f32, y: f32) -> (f32, f32) {
        let x = (x - self.view.0 as f32) * self.logical.0 as f32 / self.view.2.max(1) as f32;
        // View stores the bottom inset for GL; input's top inset is kept in menu_button's map by frame().
        let y = (y - self.input_top()) * self.logical.1 as f32 / self.view.3.max(1) as f32;
        (x, y)
    }
    /// The game ran `ticks` frames in this refresh, which took `work`: rewind takes its state if one is due and fits
    /// (`rewind_recorder`), and says it when it has to stop for this game.
    fn rewind_played(&mut self, work: Duration, ticks: u32, fast_forward: bool) {
        if !self.core.may_report() { return; }
        // The GPU starts on the picture now instead of after the state (a hardware core's change of context does the same).
        // Once rewind has stopped for this game no state follows.
        if self.core.hw.is_none() && self.speed.rewind.active() {
            self.gfx.flush();
        }
        let load = Load {
            work_ms: work.as_secs_f32() * 1000.0,
            period_ms: frame_ms(&self.pacer, (1000.0 / self.display_hz) as f32),
            fast_forward,
        };
        let played = Played { ran: ticks, load, rendered: self.video_frames > 0, ahead: None };
        let picture = &self.cpu_frame;
        self.speed.rewind.played(&self.core, played, || picture.as_ref().map(|f| frame_hash(&f.data)));
        if let Some(line) = self.speed.rewind.take_notice() {
            log::info!("player rewind off: {line}");
            self.note = vec![line.to_string()];
            self.note_until = None;
            self.overlay_size = None;
        }
    }
    fn timeline_play(&mut self) {
        use pocket_ui::timeline::Moment;
        if !self.picture.earlier_on(&self.system) || self.hardcore() || !self.core.may_report() { self.timeline.stop(); return; }
        self.timeline.play(Instant::now());
        if !self.timeline.due() || !self.core.state_ready() { return; }
        let core = &self.core;
        if self.timeline.moment(self.core.hw.is_some(), None, || core.state_size(), 1000.0 / self.core.av.timing.fps as f32) == Moment::InPlay {
            self.timeline_capture(Moment::InPlay);
        }
    }
    fn timeline_capture(&mut self, moment: pocket_ui::timeline::Moment) {
        if !self.core.has_states() || !self.core.may_report() { self.timeline.skip(); return; }
        self.capture_picture();
        let started = Instant::now();
        let Some(bytes) = self.core.save_state() else { self.timeline.failed(); return; };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        let frame = self.frame.as_deref().map(|image| pocket_ui::libretro::Frame {
            width: image.w, height: image.h, pitch: image.w as usize * 4,
            format: pocket_ui::libretro::PIXEL_XRGB8888,
            data: image.px.iter().flat_map(|p| p.to_ne_bytes()).collect(),
        });
        self.timeline.submit_state(&self.base, bytes, frame, ms, moment);
    }
    fn timeline_quiet(&mut self) {
        if self.paused && self.timeline_paused.is_some_and(|at| at.elapsed() >= pocket_ui::timeline::QUIET_AFTER)
            && self.picture.earlier_on(&self.system) && !self.hardcore() && self.timeline.due() && !self.recovery_required {
            self.timeline_capture(pocket_ui::timeline::Moment::Quiet);
        }
    }
    fn mystery_tick(&mut self) {
        if self.paused || self.mystery_nudged {
            return;
        }
        let Some(secs) = self.mystery_trial_secs else { return };
        if self.mystery_started.elapsed() >= Duration::from_secs(secs as u64) {
            self.mystery_nudged = true;
            self.note = vec![pocket_ui::i18n::tr(pocket_ui::mystery_box::NUDGE_TEXT)];
            self.note_until = Some(Instant::now() + Duration::from_secs(7));
            self.overlay_size = None;
        }
    }

    fn frame(&mut self, w: i32, h: i32, density: f32, insets: [i32; 4], hole: [i32; 4], font_scale: f32) -> i32 {
        self.battery();
        self.mystery_tick();
        if self.quit {
            self.timeline.wait();
            return 2;
        }
        self.timeline_quiet();
        if self.hw_picture.is_some() && self.core.hw.as_ref().is_some_and(|hw| !hw.shared()) {
            self.capture_picture();
            self.hw_picture = None;
            self.picture_gen = self.picture_gen.wrapping_add(1).max(1);
        }
        if self.last_font_scale != font_scale {self.overlay_size=None;self.last_font_scale=font_scale;}

        pocket_ui::type_scale::set_system_scale(font_scale);
        let size = play_cards::text_size(self.text_size, font_scale);
        pocket_ui::type_scale::set(size);
        let [left, top, right, bottom] = insets;
        let inset = (left, bottom, (w - left - right).max(1), (h - top - bottom).max(1));
        self.game_view = inset;
        // The handhelds' pause menu fills the panel as Linux's does (its own 30 px margins), not the safe insets Android
        // reports round the Mini V2's corners (60/48/60/64 px: the menu stood shrunk in the middle, 17.11.); only a
        // phone's camera hole is kept clear (`menu_view`, 19.11.). The game and the touch controls keep the safe insets.
        let menu = self.paused && (self.list_menu || self.menu == Menu::SlotConfirm);
        let (view, menu_top) = pocket_ui::scaled_layout::menu_view((w, h), hole);
        let view = if menu { view } else { inset };
        self.top = if menu { menu_top } else { top };
        if self.view != view || (self.density - density).abs() > 0.001 {
            log::info!("player viewport: physical={w}x{h} insets={insets:?} hole={hole:?} density={density} menu={menu}");
            pocket_ui::type_scale::refresh_android_display(|| pocket_ui::platform::android::string("displayDensity"));
        }
        self.density = density;
        self.view = view;
        self.window = (w.max(0) as u32, h.max(0) as u32);
        pocket_ui::handheld_profile::set_android_screen(self.window.0, self.window.1);
        // The handhelds' pause menu is laid out as Android's handheld view lays it out (`logical_size_for(..., true)`:
        // 1440x1440 on 720x720, 1:1 on 1240x1080/1920x1080, 1080 lines on QHD+ tablets/phones); the game and touch
        // controls keep the density's layout.
        self.logical = if menu {
            pocket_ui::scaled_layout::logical_size_for((self.view.2 as u32, self.view.3 as u32), true)
        } else {
            pocket_ui::scaled_layout::mobile_size((self.view.2 as u32, self.view.3 as u32), density)
        };
        // Tell Departure Mono and type_scale the exact canvas-to-panel step (e.g. 2 on a 720x720 RG Rotate laid out at
        // 1440x1440), as Linux's ScaledFrame does before every paint: without this, step stays 1 and Departure Mono
        // rasterizes odd-width strokes that break on small panels.
        pocket_ui::scaled_layout::set_step(self.logical, (self.view.2.max(1) as u32, self.view.3.max(1) as u32));
        // Overlay pixels per dp: the touch controls are sized in dp (at least 56 dp a button).
        self.dp = self.logical.0 as f32 / (self.view.2.max(1) as f32 / density.max(0.5));
        // The compositor can run below the core rate (notably SwiftShader on high-DPI phones).
        // Catch up bounded emulation ticks before painting once; audio must not lose samples when
        // a presentation misses vsync. Core calls remain on the EGL thread for hardware cores.
        // One core frame per display refresh near the display's rate, as pocket-core on Linux (`core_pacing`): the
        // wall clock against the core's own rate repeated and doubled pictures for seconds every ten (SNES, 17.11.).
        // A fast panel's rate again every second, before the pacer counts: it may switch to 60 Hz for the game's vote
        // (`vote_frame_rate`) or back, and a pacer that counts 60 Hz while the calls come at 120 runs the game twice as
        // fast until it knows. A 60 Hz panel keeps its look every ten seconds (below), as before 01.12.2026.
        let rate_every = if Instant::now() < self.rate_watch_until { Duration::from_millis(100) } else { Duration::from_secs(1) };
        if self.fast_panel && self.rate_checked.elapsed() >= rate_every {
            self.rate_checked = Instant::now();
            let hz = display_refresh_hz();
            if (hz - self.display_hz).abs() > 0.01 {
                log::info!("player display rate: {:.2} Hz (was {:.2})", hz, self.display_hz);
                self.display_hz = hz;
                self.hint.retarget(pocket_ui::perf_hint::target_for_core(self.core.av.timing.fps, hz));
                self.pacer.set_rates(self.core.av.timing.fps, hz);
                if let Some(audio) = &mut self.audio {
                    audio.set_paced_timing(self.core.av.timing.sample_rate, self.core.av.timing.fps, hz);
                }
            }
        }
        let call = Instant::now();
        let due = if !self.paused && self.reminder.is_none() { self.pacer.due(call) } else { 0 };
        if due > 0 {
            self.placement.keep(call);
        }
        let mut ticks = 0;
        let mut core_time = Duration::ZERO;
        // Fast-forward and rewind, as pocket-core runs them (`play_speed`): HOME + L2 held steps one state back per refresh,
        // HOME + R2 runs several frames in one, the sound muted meanwhile. The pacer is untouched: it still says when a
        // refresh is due; only what runs in it changes.
        let rewind_held = due > 0 && self.speed.rewind_held();
        self.speed.rewind.switch(self.picture.rewind);
        let turn = if due > 0 {
            let hardcore = rewind_held && self.hardcore();
            // Rewind stopped for this game (too slow here, too much memory): the shortcut says so, the game goes on.
            let no_rewind = self.no_states.or_else(|| self.speed.rewind.off_notice().filter(|_| !hardcore));
            self.speed.hold.turn_with(rewind_held, self.picture.rewind, hardcore, no_rewind)
        } else {
            Default::default()
        };
        if let Some(line) = turn.notice {
            self.note = vec![line.to_string()];
            self.note_until = None;
            self.overlay_size = None;
        }
        if let Some(rewound) = turn.ended {
            log::info!("player rewound {rewound} states, {} left in the history", self.speed.rewind.len());
            // The moment rewound to can't unlock anything by itself.
            if let Some(ra) = &mut self.ra { ra.reset(); }
        }
        let back = turn.back;
        let ff = if back || due == 0 { None } else { self.speed.fast_forward(self.picture.ff_speed) };
        let runs = if back { due.min(1) } else { pocket_ui::play_speed::runs(ff, due) };
        if back {
            // Real-time reverse: a state back stands for the refreshes it was away from the next one; at the oldest the
            // picture holds.
            if let Back::Step((frame, _, av, geometry)) = self.speed.rewind.back(&mut self.core) {
                self.accept_picture(frame);
                self.apply_av_geometry(av, geometry);
                if let Some(ra) = &mut self.ra { ra.idle(); }
                self.speed.hold.rewound += 1;
            } else if self.core.saves_blocked() {
                self.recovery_required = true;
                self.pause(true);
                self.menu = Menu::Recovery;
                self.note = vec![moments::RECOVERY_MESSAGE.into()];
                self.scroll = 0;
            }
            if let Some(audio) = &mut self.audio {
                audio.set_steady_pacing(false);
                self.silence.clear();
                self.silence.resize(self.speed.nominal_samples, 0);
                audio.push(&self.silence);
            }
        }
        // Fast-forward skips picture and sound where the core supports GET_AUDIO_VIDEO_ENABLE. Hardware cores can
        // duplicate an intermediate delivery, so keep each GPU picture and present only once per refresh.
        let skip = ff.is_some() && self.core.hw.is_none();
        let mut ff_samples = 0;
        while ticks < runs && !back {
            ticks += 1;
            let touch = self.fingers.values().fold(self.touch_pulses, |v, b| v | b);
            // The handheld's buttons as Options › Controls sets them (Linux's `Mapping::translate`), a press too short for
            // a frame (`pulses`) as well; the touch pad's are the console's own.
            // D-pad as left stick: the D-pad's presses move the stick instead (`controls::pad_input`). While HOME is down the
            // pad's buttons belong to the shortcuts, not the game (pocket-core's rule).
            let (held, pulses, stick) = if self.speed.home_held() {
                (0, 0, 0)
            } else {
                let mask = !self.speed.suppressed_trigger_bits();
                (self.buttons, self.pulses, self.stick_buttons & mask)
            };
            // Split over two displays: resolve the split before input handling so NDS never sends R3 or cycles layouts while split.
            let split = self.dual_step();
            let ds = if self.speed.home_held() {
                let raw = self.buttons | self.pulses | self.stick_buttons;
                self.ds_pad.suppress(raw);
                self.dual.buttons.suppress(self.pad_page.mapping.translate(raw));
                pocket_ui::ds_pad::Frame::plain(0, self.axes)
            } else {
                self.ds_pad.apply_in(&self.system, &self.pad_page.mapping, held | pulses | stick, self.axes, split)
            };
            let (mut buttons, sticks) = pocket_ui::controls::pad_input(&self.pad_page.mapping, ds.raw, 0, 0, touch, ds.axes);
            self.core.set_analog(sticks.unwrap_or(ds.axes));
            if let Some(stylus) = ds.changed {
                self.held.clear(); self.overlay_size = None;
                self.note = vec![pocket_ui::i18n::tr(if stylus { "Stylus mode" } else { "D-pad mode" })];
                self.note_until = None;
            }
            if ds.swap && split {
                self.swap_screens();
            } else if ds.swap {
                for (key, value) in pocket_ui::ds_pad::swap_options(|k| self.core.option_value(k)) {
                    self.core.set_option(&key, value);
                    // Options shows the swapped value, as the core has it now.
                    if let Some(o) = self.options.iter_mut().find(|o| o.key == key) { o.current = value.into(); }
                }
            }
            self.pulses = 0;
            self.touch_pulses = 0;
            if self.touch_visible {
                if let Some((axes, consumed)) = play_cards::touch_analog(&self.system, touch) {
                    // The touch pad's arrows steer the stick; an axis no touch arrow holds keeps the gamepad's (a held stick
                    // stays held when a double tap brings the touch controls back).
                    let pad = sticks.unwrap_or(ds.axes);
                    self.core.set_analog(std::array::from_fn(|i| if axes[i] != 0 { axes[i] } else { pad[i] }));
                    buttons &= !consumed;
                }
            }
            let was_held = self.held.held();
            buttons = self.held.apply(buttons,self.hold_button) | ds.buttons;
            if let Some(profile) = pocket_ui::ds_dual::DualProfile::for_system(&self.system) {
                let (filtered, swap) = self.dual.buttons.apply(profile, split, buttons);
                buttons = filtered;
                if swap {
                    self.swap_screens();
                }
            }
            self.diagnostic_buttons_seen |= buttons;
            if was_held != self.held.held() {self.overlay_size = None;}
            self.core.set_pointer(self.stylus.sample());
            pocket_ui::mark!("android-core-run", "phase=begin frame={}", self.frames);
            for player in 1..4 {
                let (bits, sticks) = self.pads.player(player);
                self.core.set_player(player, bits, sticks);
            }
            let given = [buttons, self.pads.player(1).0, self.pads.player(2).0, self.pads.player(3).0];
            if given != self.last_given {
                log::info!("player input: p1={:04x} p2={:04x} p3={:04x} p4={:04x}", given[0], given[1], given[2], given[3]);
                self.last_given = given;
            }
            let run_started = Instant::now();
            let last = ff.is_none() || pocket_ui::play_speed::last_run(ff, ticks - 1, runs, call.elapsed().as_secs_f32() * 1000.0);
            let enable = match (skip, last) {
                (false, _) => pocket_ui::libretro::AV_ALL,
                (true, true) => pocket_ui::libretro::AV_VIDEO,
                (true, false) => 0,
            };
            let (active, fill, low) = self.audio.as_ref().map_or((false, 0, false), pocket_ui::audio::Audio::buffer_status);
            let sounding = enable & pocket_ui::libretro::AV_AUDIO != 0;
            self.core.audio_buffer_status(active && sounding, fill, low && sounding);
            let (mut frame, samples, av, geometry) = self.core.run_with(buttons, enable);
            core_time += run_started.elapsed();
            pocket_ui::mark!("android-core-run", "phase=end frame={} samples={}", self.frames, samples.len() / 2);
            if last || self.core.hw.as_ref().is_some_and(|hw| hw.shared()) {
                pocket_ui::mark!("android-picture-handoff", "phase=begin frame={}", self.frames);
                self.accept_picture(if last { frame.take() } else { None });
                pocket_ui::mark!("android-picture-handoff", "phase=end frame={}", self.frames);
            }
            self.apply_av_geometry(av, geometry);
            self.album_frame();
            if ff.is_some() {
                // Muted, but the queue gets one frame's silence per refresh so playback goes on smoothly after.
                ff_samples = samples.len();
            } else {
                if !samples.is_empty() {
                    self.speed.nominal_samples = samples.len();
                }
                if let Some(audio) = &mut self.audio {
                    audio.set_steady_pacing(self.pacer.steady_frame(due, ticks, core_time, call.elapsed()));
                    if self.game_muted {
                        self.silence.clear();
                        self.silence.resize(samples.len(), 0);
                        audio.push(&self.silence);
                    } else {
                        audio.push(&samples);
                    }
                }
            }
            // A frame not shown and the sound once queued: their buffers serve the next frame (`Core::recycle`).
            self.core.recycle(frame, samples);
            self.frames += 1;
            // RetroAchievements reads the game's memory after each emulated frame (well under a millisecond).
            if self.core.may_report() {
                if let Some(ra) = &mut self.ra { ra.frame(); }
            }
            if self.last_flush.elapsed() > Duration::from_secs(10) {
                // The album's camera compares the save the game just wrote (`pocket_ui::album`).
                if self.core.write_sram_in_background() {
                    if let Some(cam) = self.album.as_ref() {
                        cam.saved(self.core.sram_written());
                    }
                }
                self.note_save_trouble(self.core.save_trouble());
                self.last_flush = Instant::now();
                // The pacing of the last ten seconds, and the display's rate again (a phone may switch its mode).
                let cpu = pocket_ui::core_pacing::current_cpu();
                let mhz = pocket_ui::core_pacing::cpu_mhz(std::path::Path::new("/"), cpu);
                let fast = self.placement.label();
                let p50_ms = |v: &mut Vec<u32>| -> f64 {
                    if v.is_empty() {
                        return 0.0;
                    }
                    v.sort_unstable();
                    let m = v[v.len() / 2] as f64 / 1000.0;
                    v.clear();
                    m
                };
                let wait_ms = p50_ms(&mut self.paint_wait_us);
                let cpu_ms = p50_ms(&mut self.paint_cpu_us);
                log::info!(
                    "player pacing: {} adpf={} paint_wait_ms_p50={wait_ms:.2} paint_cpu_ms_p50={cpu_ms:.2}",
                    self.pacing.line(self.pacer.refreshes_per_frame(), self.core.av.timing.fps, self.display_hz, cpu, mhz, &fast),
                    self.hint.label()
                );
                if self.picture.rewind {
                    for line in self.speed.rewind.report() {
                        log::info!("player {line}");
                    }
                }
                let hz = display_refresh_hz();
                if (hz - self.display_hz).abs() > 0.01 {
                    self.display_hz = hz;
                    self.hint.retarget(pocket_ui::perf_hint::target_for_core(self.core.av.timing.fps, hz));
                    self.pacer.set_rates(self.core.av.timing.fps, hz);
                    if let Some(audio) = &mut self.audio {
                        audio.set_paced_timing(self.core.av.timing.sample_rate, self.core.av.timing.fps, hz);
                    }
                }
                if let Some(audio) = &self.audio {
                    let underruns = *audio.underruns.lock().unwrap_or_else(|e| e.into_inner());
                    let queue_ms = audio.buffered_ms();
                    let diagnostics = audio.diagnostics();
                    let dropped = diagnostics["queue"]["active_dropped_frames"].as_u64().unwrap_or(0);
                    if pocket_ui::platform::android::string("diagnosticAudio") == "true" {
                        log::info!("player supply diagnostic: missing_frames={} startup_gap_frames={} startup_last_missing_frame={} steady_gap_frames={}",diagnostics["queue"]["playing_missing_frames"],diagnostics["queue"]["startup_missing_burst_max_frames"],diagnostics["queue"]["startup_last_missing_frame"],diagnostics["queue"]["steady_missing_burst_max_frames"]);
                        log::info!("player startup diagnostic: reserve_frames={} trimmed_frames={} trim_peak={} splice_step={} return_frame={}",diagnostics["startup_reserve_frames"],diagnostics["startup_silent_trimmed_frames"],diagnostics["startup_trim_peak"],diagnostics["startup_splice_step"],diagnostics["startup_return_frame"]);
                    }
                    let input_frames = diagnostics["queue"]["input_frames"].as_u64().unwrap_or(0);
                    let resampled_frames = diagnostics["queue"]["resampled_frames"].as_u64().unwrap_or(0);
                    let hw_cpu_captures = self.core.hw.as_ref().map_or(0, |hw| hw.captures());
                    log::info!("player audio: frames={} underruns={} queue_ms={queue_ms:.2} dropped_frames={dropped} input_rate={:.1} target_ms={:.1} video_frames={} input_frames={input_frames} resampled_frames={resampled_frames}{} hw_cpu_captures={hw_cpu_captures} read_buffer_overrides={}", self.frames, underruns, audio.input_rate(), audio.target_ms(), self.video_frames, pocket_ui::platform::android::audio_line(), pocket_ui::hw_render::read_buffer_overrides());
                }
                if pocket_ui::platform::android::string("diagnosticAudio") == "true" {
                    self.capture_picture();
                    let (reads,bits)=self.core.take_input_probe();
                    log::info!("player input diagnostic: buttons_seen={} core_reads={reads} core_bits={bits}",std::mem::take(&mut self.diagnostic_buttons_seen));
                    if let Some(image) = &self.frame {
                        let nonzero = image.px.iter().filter(|&&p| p & 0xff_ffff != 0).count();
                        log::info!("player picture diagnostic: width={} height={} nonzero_rgb_pixels={nonzero}",image.w,image.h);
                    }
                }
            }
            self.timeline_play();
            if ff.is_some() && last {
                break;
            }
        }
        if ticks > 0 {
            self.boot_turn();
        }
        if ff.is_some() && ticks > 0 {
            if let Some(audio) = &mut self.audio {
                audio.set_steady_pacing(false);
                let len = if ff_samples == 0 { self.speed.nominal_samples } else { ff_samples };
                self.silence.clear();
                self.silence.resize(len, 0);
                audio.push(&self.silence);
            }
        }
        if due > 0 {
            let badge = pocket_ui::play_speed::badge(back, ff);
            if badge != self.speed.badge {
                self.speed.badge = badge;
                self.overlay_size = None;
            }
        }
        // Emulated frames this refresh: a step back is one, as pocket-core counts it.
        let emulated = if back { 1 } else { ticks };
        if !self.paused && self.reminder.is_none() {
            // The pacing line judges the pacer (repeats, doubles): while fast-forward or rewind runs, what it asked for.
            self.pacing.call(call, if back || ff.is_some() { due } else { ticks }, core_time);
            // A fast panel's refresh between two core frames (60 fps on 120 Hz) is a planned rest, no repeat.
            if due == 0 && self.pacer.resting() {
                self.pacing.rest();
            }
            self.pacing.missed(self.pacer.missed());
            if ticks > 0 && self.placement.is_slow(pocket_ui::core_pacing::current_cpu()) {
                self.pacing.on_slow_cpu();
            }
        }
        // Over the game → FPS: the line changes twice a second, and then the overlay is painted again.
        if !self.paused && self.reminder.is_none() && self.picture.over_game && self.fps.frame(Instant::now(), emulated) {
            self.overlay_size = None;
        }
        // Achievements: while paused rc_client's timers go on and the Achievements page keeps its list current; in the
        // game the unlock cards and notes come up (a card is only taken from the line while it can be seen).
        if let Some(ra) = &mut self.ra {
            if self.paused {
                ra.idle();
            } else {
                let (notes, changed) = ra.poll(Instant::now());
                if !notes.is_empty() {
                    self.note.extend(notes);
                    self.note_until = None;
                    self.overlay_size = None;
                }
                if changed { self.overlay_size = None; }
            }
        }
        if self.paused && self.menu == Menu::Achievements { self.refresh_achievements(false); }
        if self.frames > 0 && !self.note.is_empty() && !self.paused {
            let until = *self.note_until.get_or_insert_with(|| Instant::now() + if self.list_menu { LINUX_NOTE_FOR } else { NOTE_FOR });
            if Instant::now() >= until {
                self.note.clear();
                self.overlay_size = None;
            }
        }
        if self.level_bar.as_ref().is_some_and(|(_, until)| Instant::now() >= *until) {
            self.level_bar = None;
            self.overlay_size = None;
        }
        if self.paused {
            let now = self.clock.elapsed().as_millis() as u64;
            if let Some(step) = self.hat_repeat.due(now) {
                self.key(step, true);
            }
        }
        pocket_ui::mark!("android-present", "phase=begin frame={}", self.frames);
        let paint_started = Instant::now();
        let paint_cpu0 = pocket_ui::run_ahead::thread_cpu_ms();
        self.paint(emulated);
        let paint_wall = paint_started.elapsed();
        let paint_cpu = Duration::from_secs_f64((pocket_ui::run_ahead::thread_cpu_ms() - paint_cpu0).max(0.0) / 1000.0);
        // Subtract idle sleep inside `glClear` (Mali deferred `dequeueBuffer` vsync wait) so the pacer, ADPF, and
        // `paint_ms_p50` reflect real work rather than swapchain waiting.
        let clear_idle = self.gfx.last_clear_idle();
        let paint_active = paint_wall.saturating_sub(clear_idle);
        // Rewind's state of this refresh, as pocket-core takes it: after the picture is drawn, before the pacer and the
        // performance hint hear what the turn cost.
        if self.no_states.is_none() && self.picture.rewind && !back && ticks > 0 && !self.paused {
            self.rewind_played(call.elapsed().saturating_sub(clear_idle), ticks, ff.is_some());
        }
        let work_wall = call.elapsed().saturating_sub(clear_idle);
        // Include the picture handoff and painting before GLSurfaceView waits for the next refresh.
        if !back && ff.is_none() && ticks > 0 {
            self.pacer.took(work_wall / ticks);
        }
        // The refresh's work for the performance hint (the GL thread runs the core): every played turn, a light one too.
        if due > 0 {
            self.hint.report(work_wall);
        }
        pocket_ui::mark!("android-present", "phase=end frame={}", self.frames);
        if !self.paused && self.reminder.is_none() {
            self.pacing.phases(Duration::ZERO, paint_active);
            self.paint_wait_us.push(clear_idle.as_micros().min(u32::MAX as u128) as u32);
            self.paint_cpu_us.push(paint_cpu.as_micros().min(u32::MAX as u128) as u32);
        }
        if self.opening.is_none() && self.frames > 0 && !self.first_frame {
            // The tests' end of "A or tap to the game's first frame" (the launcher logs the start).
            self.first_frame = true;
            log::info!("player first game frame");
        }
        // 1: the menu is up and nothing moves (a frame only when something happens); 3: a direction is held in it, or the
        // Picture page's preview waits for its frame to be drawn.
        let filling = self.paused && self.save_fill_tick();
        if self.paused && (self.hat_repeat.held() || self.live_pending || filling) {
            3
        } else if self.paused {
            1
        } else if self.opening.is_some() {
            4 // Keep the calm lower deck until the game has a picture.
        } else {
            0
        }
    }
    /// Where the pad reaches on this screen (`player_touch::pad_extent`): measured by laying the pad out once for each layout.
    fn pad_extent(&mut self, size: (i32, i32), game: Area) -> (i32, i32) {
        let key = ((size.0 as u32, size.1 as u32), (game.x, game.y, game.w, game.h));
        let dp = (self.dp * 100.0) as u32;
        match &self.pad_extent {
            Some((k, system, d, extent)) if *k == key && *d == dp && *system == self.system => *extent,
            _ => {
                let extent = player_touch::pad_extent(&mut self.text, &self.system, size, self.dp, Some(game));
                self.pad_extent = Some((key, self.system.clone(), dp, extent));
                extent
            }
        }
    }
    fn control_label(&self, bit: u16) -> &'static str {
        play_cards::touch_label(&self.system, bit as usize)
    }
    /// Active player state shared by the Controls card graphic and TalkBack text.
    fn controls_help_state(&self) -> play_cards::ControlsState<'_> {
        play_cards::ControlsState {
            split: self.dual_split_active(),
            system: &self.system,
            game: &self.title,
            mapping: &self.pad_page.mapping,
            core_names: &self.control_names,
            touch: self.touch_visible,
            pause_key: self.pause_key,
            ff_speed: self.picture.ff_speed,
            hotkeys: self.picture.hotkeys,
            rewind_on: self.picture.rewind,
            hardcore: self.hardcore(),
            no_states: self.no_states,
        }
    }
    fn semantic_nodes(&self) -> String {
        let areas: Vec<_> = if self.paused {
            let mut nodes: Vec<_> = self.hits.iter().map(|(a, i, label)| (*a, label.clone(), !self.touch_visible && *i == self.row)).collect();
            nodes.extend(self.slot_controls().into_iter().map(|(a, _, label)| (a, pocket_ui::i18n::tr(label), false)));
            if self.menu == Menu::Zoom {nodes.push((Area::new(0,0,self.logical.0 as i32,80),format!("{} · {:.1}x",pocket_ui::i18n::tr("Zoom"),self.zoom.scale),false));}
            if self.menu == Menu::Options {
                nodes.extend(self.option_arrows.iter().map(|(a, _, _, label)| (*a, pocket_ui::i18n::tr(label), false)));
            }
            if self.menu == Menu::Achievements {
                nodes.push((Area::new(36, 150, self.logical.0 as i32 - 72, self.logical.1 as i32 - 300), self.ra_lines.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join(". "), false));
            }
            if matches!(self.menu, Menu::Controls | Menu::Recovery) {
                nodes.push((Area::new(36,150,self.logical.0 as i32-72,self.logical.1 as i32-300),if self.menu == Menu::Recovery {self.note.iter().map(|l|pocket_ui::i18n::tr(l)).collect::<Vec<_>>().join(". ")} else {play_cards::control_lines_for(&self.controls_help_state()).join(". ")},false));
            }
            if !self.message.is_empty() {nodes.push((Area::new(40,100,self.logical.0 as i32-80,60),self.message.clone(),false));}
            nodes
        } else {
            let mut nodes: Vec<_> = self.controls.iter().map(|(a, bit)| (*a, self.control_label(*bit).to_string(), false)).collect();
            if self.touch_visible && self.reminder.is_none() {
                nodes.push((self.menu_button, "Pause".into(), false));
            }
            if !self.note.is_empty() {
                nodes.push((self.note_area, play_cards::note_sentences(&self.note.iter().map(|l| note_text(l)).collect::<Vec<_>>()), false));
            }
            if !self.card_label.is_empty() {
                nodes.push((self.card_area, self.card_label.clone(), false));
            }
            if let Some(bit)=self.held.held() {
                let label=pocket_ui::i18n::tr("{s} held").replace("{s}",self.control_label(bit as u16));
                nodes.push((Area::new(28,20,self.logical.0 as i32-56,type_scale::row(64,28)),label,false));
            }
            if let Some(card)=&self.reminder {
                nodes.push((Area::new(40,self.logical.1 as i32-360,self.logical.0 as i32-80,320),std::iter::once(pocket_ui::i18n::tr(&card.ago)).chain(card.played.as_deref().map(pocket_ui::i18n::tr)).chain(card.note.clone()).collect::<Vec<_>>().join(". "),false));
            }
            nodes
        };
        let nodes:Vec<_>=areas.into_iter().enumerate().map(|(id,(a,label,selected))|serde_json::json!({"id":id,"label":label,"selected":selected,"x":self.view.0+a.x*self.view.2/self.logical.0 as i32,"y":self.top+a.y*self.view.3/self.logical.1 as i32,"w":a.w*self.view.2/self.logical.0 as i32,"h":a.h*self.view.3/self.logical.1 as i32})).collect();
        serde_json::to_string(&nodes).unwrap_or_default()
    }
    /// A DS game split over two displays (`player_dual::chosen`): the layout options set as the split wants them (stacked
    /// with no gap, or the player's own back once the display went; `ds_dual::Override`), and what each display shows.
    /// False: one screen.
    fn dual_step(&mut self) -> bool {
        if !pocket_ui::ds_dual::supports(&self.system, &self.dual.core) {
            return false;
        }
        let chosen = player_dual::chosen();
        let set = {
            let (core, picture, options, id) = (&self.core, &self.picture, &self.options, &self.dual.core);
            // The player's own value: the saved `opt.<key>`, else the option's recommended default, else curation.
            let own = |k: &str| {
                picture.core_option(k)
                    .or_else(|| options.iter().find(|o| o.key == k).map(|o| o.default.clone()))
                    .or_else(|| pocket_ui::core_options::curation(id).defaults.iter().find(|(c, _)| *c == k).map(|(_, v)| v.to_string()))
            };
            self.dual.options.step(id, chosen.is_some(), |k| core.option_value(k), own)
        };
        for (key, value) in set {
            if self.core.set_option(&key, &value) {
                log::info!("player ds split: {key} = {value}");
            }
            // Options shows the value the core has now.
            if let Some(o) = self.options.iter_mut().find(|o| o.key == key) { o.current = value; }
        }
        self.dual.split = chosen.map(|c| pocket_ui::ds_dual::Split::new(c.below, self.dual.swapped));
        chosen.is_some()
    }
    /// A finger on the second display (its surface's pixels; `PlayerSecond.java`), phase 0 down, 1 move, 2 up, 3 cancel,
    /// on its surface `generation`: the stylus where that display shows the DS's lower screen (`ds_dual::lower_touch`).
    /// A finger on a surface that isn't the one this frame's split is for (it went, EGL refused it) is no stylus, and a
    /// stylus the second display held lets go.
    fn touch_lower(&mut self, generation: u64, id: i32, x: f32, y: f32, phase: i32) -> bool {
        if !pocket_ui::ds_dual::is_dual_system(&self.system) {
            return false;
        }
        let (profile, shown) = match (self.dual.output, self.dual.lower, self.dual_frame_size().and_then(|f| pocket_ui::ds_dual::profile(f).map(|p| (p, f)))) {
            (Some((g, size)), Some(half), Some((profile, frame))) if g == generation => (
                profile,
                Some((half, pocket_ui::ds_dual::fit(size, pocket_ui::ds_dual::screen_size(frame, half)))),
            ),
            _ => (if self.system == "3ds" { pocket_ui::ds_dual::DualProfile::N3ds } else { pocket_ui::ds_dual::DualProfile::Nds }, None),
        };
        self.lower_stylus(profile, id, (x, y), phase, shown)
    }
    /// `ds_dual::lower_touch_for` on the player's stylus: true when the stylus changed.
    fn lower_stylus(&mut self, profile: pocket_ui::ds_dual::DualProfile, id: i32, at: (f32, f32), phase: i32, shown: Option<(pocket_ui::ds_dual::Half, pocket_ui::ds_dual::Rect)>) -> bool {
        let (holder, event) = pocket_ui::ds_dual::lower_touch_for(profile, self.stylus_finger, id, at, phase, self.paused, shown);
        self.stylus_finger = holder;
        let Some(point) = event else { return false };
        self.stylus.event(point);
        true
    }
    /// Where a finger on this display is the DS stylus (the overlay's pixels): the whole picture, or, split over two
    /// displays, the picture only when it is the DS's lower screen (the upper one has no touch on a DS).
    fn stylus_area(&self) -> Option<Area> {
        match self.gfx.crop {
            Some(pocket_ui::ds_dual::Half::Top) => None,
            _ => self.game_area,
        }
    }
    /// The game's raw frame dimensions before split filtering.
    fn raw_frame_size(&self) -> Option<(u32, u32)> {
        self.hw_picture
            .map(|p| p.size)
            .or_else(|| self.cpu_frame.as_ref().map(|f| (f.width, f.height)))
            .or_else(|| self.frame.as_ref().map(|p| (p.w, p.h)))
    }
    /// The game's picture size when it is two screens stacked (`ds_dual::stacked_for`).
    fn dual_frame_size(&self) -> Option<(u32, u32)> {
        self.raw_frame_size().filter(|&f| pocket_ui::ds_dual::stacked_for(&self.dual.core, f))
    }
    fn paint(&mut self, emulated_ticks: u32) {
        palette::set_blend(if self.light { 255 } else { 0 });
        if let Some(opening) = &mut self.opening {
            let bypass = self.paused || self.hw_picture.is_some() || self.reminder.is_some()
                || self.touch_visible || !self.note.is_empty() || self.level_bar.is_some();
            if opening.waiting(Instant::now(), self.cpu_frame.as_ref(), bypass) {
                let size = (self.view.2.max(1) as u32, self.view.3.max(1) as u32);
                let changed = opening.paint(&mut self.pixels, &mut self.text, size, &self.title);
                let upload = if changed { player_graphics::Upload::All } else { player_graphics::Upload::None };
                let panel = (size.0 as i32, size.1 as i32);
                self.core.frontend_current();
                self.gfx.present_frame(&self.pixels, panel, self.view, None, upload, &[], None, (panel, self.view));
                return;
            }
            log::info!("player first picture: {} core ticks, {} video deliveries", self.frames, self.video_frames);
            self.opening = None;
            self.overlay_size = None;
        }
        // Keep split state current before building the pause menu rows so Swap screens reflects the live second display.
        let dual_supported = pocket_ui::ds_dual::supports(&self.system, &self.dual.core);
        if dual_supported && self.dual.split.is_some() != player_dual::chosen().is_some() {
            self.dual_step();
        }
        // The list menu's page, gathered before anything borrows the picture (`list_paint` reads the slots' pictures).
        let list = if self.paused && (self.menu == Menu::SlotConfirm || (self.list_menu && (matches!(self.menu, Menu::Pause | Menu::Options | Menu::Achievements) || (self.menu == Menu::Zoom && self.from_options)))) { Some(self.list_paint()) } else { None };
        let (w, h) = (self.logical.0 as i32, self.logical.1 as i32);
        // A wide screen's pages of rows are larger (`type_scale::wide_page`), as Linux's pause menu's.
        let _wide = list.as_ref().map(|_| pocket_ui::type_scale::panel(pocket_ui::type_scale::wide_page(w, h)));
        // The Picture page: where its preview goes, and the preview itself for the choices as they are now.
        let picture_page = match &list {
            Some(ListPaint::Options { picture: true, .. }) => {
                let page = self.picture_layout(w, h);
                self.refresh_live(page.1);
                Some(page)
            }
            _ => None,
        };
        // Where the picture goes, and in which pixels (`picture::Settings::place`).
        let shared = self.hw_picture;
        let picture_size = shared
            .map(|p| p.size)
            .or_else(|| self.cpu_frame.as_ref().map(|f| (f.width, f.height)))
            .or_else(|| self.frame.as_ref().map(|p| (p.w, p.h)));
        // A dual-screen game (DS, 3DS or GBA DS) split over two displays: this display places one screen, the half it shows
        // (`ds_dual`); the other display gets the other half. A frame not stacked yet shows whole, the other display black.
        let dual_supported = pocket_ui::ds_dual::supports(&self.system, &self.dual.core);
        if dual_supported && self.dual.split.is_some() != player_dual::chosen().is_some() {
            self.dual_step();
        }
        // Only while the second display's surface can be drawn into (`player_dual::ready`): lost or refused by EGL, the
        // main display shows both screens and the second display's stylus lets go (`ds_dual::shown_split_for`).
        let output = if dual_supported { player_dual::ready() } else { None };
        let crop = pocket_ui::ds_dual::shown_split_for(&self.dual.core, self.dual.split, picture_size, output.is_some());
        self.gfx.crop = crop.map(|s| s.main);
        self.dual.lower = crop.map(|s| s.second());
        self.dual.output = output.filter(|_| crop.is_some());
        if crop.is_none() {
            let profile = if self.system == "3ds" { pocket_ui::ds_dual::DualProfile::N3ds } else { pocket_ui::ds_dual::DualProfile::Nds };
            self.lower_stylus(profile, -1, (0.0, 0.0), pocket_ui::ds_dual::phase::CANCEL, None);
        }
        let display_aspect = self.display_aspect() as f64;
        let (picture_size, aspect) = match picture_size {
            Some(size) => {
                let (native, aspect, _) = pocket_ui::ds_dual::main_screen_geometry(
                    &self.dual.core,
                    size,
                    display_aspect,
                    self.gfx.crop,
                );
                (Some(native), aspect)
            }
            None => (None, display_aspect),
        };
        let split = self.gfx.crop.is_some();
        let space = picture_size.map(|size| self.picture.place_for(
            (self.window.0 as i32, self.window.1 as i32), self.view, (w, h), size,
            aspect, self.touch_visible, split,
        ));
        let game_rect = space.map(|s| s.game);
        let (pic_size, pic_view) = space.map_or(((w, h), self.view), |s| (s.size, s.view));
        self.gfx.variant = self.picture.variant(&self.system);
        self.gfx.pt_strength = self.picture.video.pt_strength;
        // Linux's frame around the picture, in the room the touch pad leaves (`picture::Settings::frame_plan_for`).
        // When split across two displays, draws the console's Top-Lid frame without a stacked hinge.
        let frame_plan = match game_rect {
            Some(rect) if self.picture.frame != 0 && !self.paused => {
                let pad = if self.touch_visible { self.pad_extent((w, h), rect) } else { (0, pic_size.1) };
                let room = picture::Settings::frame_room(pic_size, self.touch_visible, rect, pad);
                picture_size.and_then(|(width, _)| self.picture.frame_plan_for(&self.system, pic_size, pic_view, room, rect, width, split))
            }
            _ => None,
        };
        // A game that had no TV switches its display on instead of the tube (`crt_on::Screen`, as on Linux).
        let screen = match pocket_ui::eject::Screen::of(pocket_ui::cabinet::FormFactor::of(&self.system)) {
            pocket_ui::eject::Screen::Lcd => pocket_ui::crt_on::Screen::Lcd,
            pocket_ui::eject::Screen::Tv => pocket_ui::crt_on::Screen::Tv,
        };
        let mut squeezed = None;
        let crt = if let Some(rect) = game_rect.filter(|_| !self.paused && !self.crt_done) {
            let started = if let Some(started) = self.crt_started {
                started
            } else {
                let now = Instant::now();
                self.crt_started = Some(now);
                pocket_ui::crt_on::start();
                if screen == pocket_ui::crt_on::Screen::Tv {
                    self.sound(pocket_ui::ui_sound::Sound::CrtOn);
                }
                now
            };
            let area = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
            // A handheld's display as the real one switched on (Handheld switch-on, `lcd_on`), else the tube or the plain rise.
            let panel = if screen == pocket_ui::crt_on::Screen::Lcd && pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::HandheldOn) {
                pocket_ui::lcd_on::Panel::of(&self.system)
            } else {
                pocket_ui::lcd_on::Panel::Plain
            };
            let quads = if panel != pocket_ui::lcd_on::Panel::Plain { pocket_ui::lcd_on::quads(panel, started.elapsed(), area) } else { pocket_ui::crt_on::plan_for(screen, started.elapsed(), area) };
            if quads.is_empty() {
                self.crt_done = true;
            }
            // The tube's picture opens out of its line, squeezed into what is lit.
            let (_, y, _, h) = pocket_ui::crt_on::picture(screen, started.elapsed(), area);
            squeezed = Some((y.round() as i32, (h.round() as i32).max(1)));
            quads
        } else {
            Vec::new()
        };
        // Touches on the picture and the way back's picture read it in the overlay's pixels.
        let game_area = space.map(|s| s.in_overlay(self.window.1 as i32, self.view, (w, h)));
        if let Some(rect) = game_rect {
            let changed = self.game_area != game_area;
            if changed { log::info!("player picture: system={} logical={}x{} rect={},{},{}x{} physical={}x{} on_window={:?} scaling={} frame={} video={:?} touch={} plan={}", self.system,w,h,rect.x,rect.y,rect.w,rect.h,self.view.2,self.view.3,space.map(|s| s.on_window(self.window.1 as i32)),self.picture.scaling,self.picture.frame,self.picture.video,self.touch_visible,frame_plan.is_some()); }
        }
        self.game_area = game_area;
        // Only pressed controls changed: painted again below, only their rows uploaded.
        // The overlay holds nothing but the pad: only the band's rows are painted again, not the whole canvas (2046x1102 on
        // the RG556, 800x1872 on a 720x1600 phone). On a weak phone's cores (the RG556 on its A55s, 02.12.2026) each press
        // of the touch pad repainted all of it and missed refreshes: ~5 missed in 40 s without touching, 70-330 with the pad.
        let mut band_only = if self.overlay_size == Some(self.logical) { self.pad_band.take() } else { self.pad_band = None; None };
        let band_ready = match band_only.filter(|_| !self.paused && self.overlay_only_pad()) {
            Some((y0, y1)) => {
                let ok = self.paint_pad_band((w, h), game_rect, y0, y1);
                // The pad moved meanwhile: everything is painted and uploaded again below.
                if !ok { band_only = None; }
                ok
            }
            None => false,
        };
        let game = if self.paused { None } else {
            let picture = self.core.hw.as_ref().zip(shared).map(|(hw, p)| {
                use pocket_ui::video_program::Effect;
                let p = match self.gfx.variant.1 {
                    Effect::Crt | Effect::SoftGlow => hw.picture_for_mipmaps(p).unwrap_or_else(|| {
                        self.gfx.variant = (self.gfx.variant.0, Effect::None, false);
                        p
                    }),
                    _ => p,
                };
                GamePicture::Shared { texture: p.texture, size: p.size, texture_size: p.texture_size, bottom_left: p.bottom_left }
            }).or_else(|| self.cpu_frame.as_ref().map(|frame| GamePicture::Raw { frame, seq: self.cpu_frame_seq }))
                .or_else(|| self.frame.as_deref().map(GamePicture::Software));
            picture.zip(game_rect.map(|r| match squeezed { Some((y, h)) => Area { y, h, ..r }, None => r }))
        };
        let sample = shared.is_some() && game.is_some();
        // True when active gameplay has zero visible overlay elements (no touch pad, OSD, toasts, FPS, badges, or unlock cards).
        let empty_overlay = !self.paused
            && !self.touch_visible
            && self.reminder.is_none()
            && self.note.is_empty()
            && self.save_trouble.is_none()
            && !self.moment_failed
            && !(self.picture.over_game && !self.fps.line().is_empty())
            && self.speed.badge.is_empty()
            && self.held.held().is_none()
            && self.level_bar.is_none()
            && self.ra.as_mut().is_none_or(|ra| ra.card(Instant::now()).is_none());
        if empty_overlay && game.is_some() {
            self.controls.clear();
            self.dpad = None;
            self.menu_button = Area::new(0, 0, 0, 0);
            self.card_label.clear();
            self.overlay_empty = true;
            self.overlay_size = Some(self.logical);
            self.core.frontend_current();
            self.gfx.backdrop = 0;
            let hw = self.core.hw.as_ref().filter(|_| sample);
            self.gfx.present_frame(&self.pixels, (w, h), self.view, game, player_graphics::Upload::Empty, &crt, frame_plan.as_ref(), (pic_size, pic_view));
            present_lower(&mut self.gfx, &self.system, &mut self.dual, emulated_ticks, self.picture_gen);
            if let Some(hw) = hw { hw.after_sampling(); }
            return;
        }
        // Painted before the picture's borrow above (`paint_pad_band`); presented with it.
        let band_painted = band_only.filter(|_| band_ready);
        if let Some((y0, y1)) = band_painted {
            self.core.frontend_current();
            let hw = self.core.hw.as_ref().filter(|_| sample);
            self.gfx.present_frame(&self.pixels, (w, h), self.view, game, player_graphics::Upload::Rows(y0, y1), &crt, frame_plan.as_ref(), (pic_size, pic_view));
            present_lower(&mut self.gfx, &self.system, &mut self.dual, emulated_ticks, self.picture_gen);
            if let Some(hw) = hw { hw.after_sampling(); }
            return;
        }
        if !self.paused && !self.overlay_empty && self.overlay_size == Some(self.logical) && band_only.is_none() {
            self.core.frontend_current();
            let hw = self.core.hw.as_ref().filter(|_| sample);
            self.gfx.present_frame(&self.pixels, (w, h), self.view, game, player_graphics::Upload::None, &crt, frame_plan.as_ref(), (pic_size, pic_view));
            present_lower(&mut self.gfx, &self.system, &mut self.dual, emulated_ticks, self.picture_gen);
            if let Some(hw) = hw { hw.after_sampling(); }
            return;
        }
        self.overlay_empty = false;
        let held_label = self.held.held().map(|b| self.control_label(b as u16).to_string());
        // Exact 2:1 small panels (720x720 RG Rotate, 640x480, 720x480): paint the handheld pause menu natively into
        // the physical panel buffer (`Canvas::screen(..., 2)`), just like Linux's and `android/handheld`'s
        // `ScaledFrame` (`Paint::Native`). That produces exact 1:1 physical pixels for Departure Mono and crisp 2:1
        // box-filtered Barlow with 4x less upload, while respecting `scaled_layout::native_divisor` (`POCKETUI_PAINT`).
        let native_2x = list.is_some()
            && self.view.2 > 0
            && self.view.3 > 0
            && pocket_ui::scaled_layout::native_divisor((self.view.2 as u32, self.view.3 as u32)) == Some(2)
            && (w, h) == (self.view.2 * 2, self.view.3 * 2);
        let tex_size = if native_2x { (self.view.2, self.view.3) } else { (w, h) };
        self.pixels.resize((tex_size.0 * tex_size.1) as usize, 0);
        let rows = self.rows();
        let display_options = self.display_options();
        // Hardcore greys Load and Earlier in the sheet (read before the canvas holds the pixels).
        let hardcore = self.hardcore();
        let controls_card = (self.menu == Menu::Controls).then(|| play_cards::card_for(&self.controls_help_state()));
        let selected_place_name = self.place_name(self.cur.save);
        // Load on From the start rings no slot (Linux's `on_slot`); Save keeps its ring meanwhile. On Load the ring is
        // Load's own place, on every other row Save's.
        let on_load = self.list_rows().get(self.list_sel).map(|r| r.item) == Some(pause_list::Item::Load);
        let at_start = self.at_start() && on_load;
        let load_place = self.load_place();
        let ring_place = if on_load { load_place } else { self.cur.save };
        let display_aspect = self.display_aspect();
        let mut c = if native_2x {
            Canvas::screen(&mut self.pixels, (tex_size.0 as u32, tex_size.1 as u32), 2)
        } else {
            Canvas::new(&mut self.pixels, w as u32, h as u32)
        };
        c.clear(0);
        // Paused backgrounds are painted only when the menu changes; active frames are scaled by GLES.
        if self.paused && list.is_none() {
            // In the overlay's pixels (`game_area`), where the picture stands behind the sheet.
            if let Some((image, rect)) = self.frame.as_deref().zip(self.game_area) {
                match self.gfx.crop.and_then(|half| pocket_ui::ds_dual::half_image_for(&self.dual.core, image, half)) {
                    Some(half) => c.blit_scaled(&half, rect.x, rect.y, rect.w, rect.h),
                    None => c.blit_scaled(image, rect.x, rect.y, rect.w, rect.h),
                }
            }
        }
        // The pad as uploaded: a band upload holds only while the repaint puts every control where it was (a core that
        // changed its picture's size moves the pad).
        let layout_before = (std::mem::take(&mut self.controls), self.dpad, self.menu_button);
        self.menu_button = if self.touch_visible {
            Area::new(w / 2 - 70, h - 78, 140, 64)
        } else {
            Area::new(0, 0, 0, 0)
        };
        if !self.paused && self.touch_visible && self.reminder.is_none() {
            let pressed = self.fingers.values().fold(0u16, |v, b| v | b);
            let out = touch_controls(&mut c, &mut self.text, &self.system, (w, h), self.dp, game_rect, pressed);
            self.controls = out.0;
            self.dpad = out.1;
            self.menu_button = out.2;
        }
        if !self.paused && !self.note.is_empty() {
            // A game from the Handheld view says it as Linux does (pocket-core's pill at the bottom centre); the Mobile
            // view keeps its band at the top, clear of the touch pad.
            self.note_area = if self.list_menu { paint_note_pill(&mut c, &mut self.text, &self.note) } else { paint_note(&mut c, &mut self.text, w, &self.note) };
        }
        if !self.paused {
            let warning = self.save_trouble.map(|trouble| trouble.line())
                .or(self.moment_failed.then_some(pocket_ui::save_trouble::MOMENT_FAILED));
            if let Some(line) = warning {
                // A game from the Handheld view: pocket-core's place for it, the pill at the bottom, while no note has its
                // time there (Linux's `overlay`: the toast first, else the save warning).
                if !self.list_menu {
                    paint_note(&mut c, &mut self.text, w, &[line.to_string()]);
                } else if self.note.is_empty() {
                    paint_note_pill(&mut c, &mut self.text, &[line.to_string()]);
                }
            }
        }
        // An achievement unlock: its card at the top, under the note when there is one.
        self.card_label.clear();
        if !self.paused {
            if let Some(ra) = &mut self.ra {
                if let Some(card) = ra.card(Instant::now()) {
                    let top = if self.note.is_empty() || self.list_menu { 14 } else { self.note_area.h + 12 };
                    self.card_area = player_achievements::Achievements::paint_card(&mut c, &mut self.text, card, w, top);
                    self.card_label = format!("{}. {}", pocket_ui::i18n::tr(&pocket_ui::unlock_card::head(card.points)), card.title);
                }
            }
        }
        let list_dark = list.is_some() && !pal().is_light();
        if let Some(list) = list {
            // The handhelds' menu over the paused game, darkened as Linux's (`paint_game_behind`, 225). The game where the
            // screen showed it, in the menu's own pixels (`game_area`): the menu is laid out larger than the window on
            // a small panel (the RG Rotate's 720x720 on 1440x1440), and the window's pixels left the game a quarter of
            // the screen in the top left corner behind Options (01.12.2026).
            // Not behind the Picture page's preview, which is the game's picture there (Linux's `picture_preview_shown`):
            // beside it the paused game read as a second picture (RG Rotate 05.12.2026, 720x720).
            let behind = if list_dark { palette::VOID } else { pal().void };
            c.clear(behind);
            if let Some((image, rect)) = self.frame.as_deref().zip(game_area).filter(|_| picture_page.is_none()) {
                match self.gfx.crop.and_then(|half| pocket_ui::ds_dual::half_image_for(&self.dual.core, image, half)) {
                    Some(half) => c.blit_scaled(&half, rect.x, rect.y, rect.w, rect.h),
                    None => c.blit_scaled(image, rect.x, rect.y, rect.w, rect.h),
                }
                // Dark palettes fade toward pure black (`VOID`), matching Linux's `paint_game_behind(c, VOID, 225)`.
                c.shade_rect(0, 0, w, h, behind, pocket_ui::eject::PAUSE_FADE);
            }
            self.hits.clear();
            self.pad_places.clear();
            self.option_arrows.clear();
            let mut hits = pocket_ui::touch::HitMap::default();
            match list {
                ListPaint::Main { title, rows, sel, window, note, hints } => {
                    let filled: Vec<bool> = self.filled_slots.to_vec();
                    let ring = (ring_place < filled.len() && !at_start).then_some(ring_place);
                    let strip_h = |_: i32| 28;
                    let page = pocket_ui::pause_page::MainPage {
                        title: title.as_deref().unwrap_or(&self.title),
                        battery: None,
                        // Saves that don't reach the card: Linux's line under the title (`save_trouble`).
                        trouble: self.save_trouble.map(|t| t.line()),
                        rows: &rows,
                        sel,
                        window: window.as_ref().map(|w| pocket_ui::pause_page::Window { picture: w.picture.as_deref(), empty: w.empty, note: w.note.clone(), slots: w.slots && filled.len() > 1, strip_h: &strip_h, crop: None }),
                        quitting: None,
                        note,
                        hints: &hints,
                        // The game's shape from the core's geometry (its pictures are the game's alone, `shaped`), on every row.
                        shape: pocket_ui::pause_page::aspect_shape(display_aspect),
                    };
                    let out = pocket_ui::pause_page::paint_main(&mut c, &mut self.text, &page);
                    // The slim row of slots under the picture (`save_media::paint_row`), the console's picture in each.
                    if let Some(at) = out.slots {
                        let icon = self.slot_icon.as_ref().map_or(pocket_ui::save_media::Icon::None, pocket_ui::save_media::Icon::Console);
                        pocket_ui::save_media::paint_row(&mut c, pocket_ui::save_media::Kind::of(&self.system), at.row.0, at.row.1, pause_list::ROW_BLOCK, pause_list::ROW_GAP, &filled, ring, icon);
                        // Save's picture on its way into the slot (`save_fill::paint`, Linux's `paint_save_fill_over`).
                        if let Some(m) = self.saving.and_then(|s| s.moment(Instant::now()).map(|m| (s.slot, m))) {
                            let (slot, m) = m;
                            let block = pocket_ui::save_fill::row_block(at.row.0, at.row.1, pause_list::ROW_BLOCK, pause_list::ROW_GAP, filled.len(), slot);
                            let fallback = Image { w: 2, h: 2, px: vec![pocket_ui::bezel::system_colour(&self.system); 4] };
                            let picture = window.as_ref().and_then(|w| w.picture.as_deref());
                            let (picture, from) = match (picture, out.picture) {
                                (Some(p), Some(from)) => (p, from),
                                (p, _) => (p.unwrap_or(&fallback), (block.0, block.1, block.2, block.2)),
                            };
                            pocket_ui::save_fill::paint(&mut c, picture, from, block, m);
                        }
                    }
                    pocket_ui::pause_page::finish_main(&mut c, &mut self.text, &mut hits, &page, &out);
                    self.list_hits = out.rows.into_iter().enumerate().map(|(i, a)| (a, i)).collect();
                }
                ListPaint::Options { rows, sel, footer, heading, explanation, picture, counts } => {
                    let corner = player_corner();
                    let preview = picture_page.filter(|_| picture).map(|(rows, layout)| pocket_ui::pause_page::PicturePreview { rows, layout, live: &self.live });
                    let page = pocket_ui::pause_page::OptionsPage {
                        heading: Some(&heading),
                        counts: counts.as_deref(),
                        rows: &rows,
                        sel,
                        footer: footer.as_deref(),
                        description_above_hints: false,
                        explanation,
                        accent: pocket_ui::bezel::system_colour(&self.system),
                        corner: &corner,
                        picture: preview,
                    };
                    let out = pocket_ui::pause_page::paint_options(&mut c, &mut self.text, &mut hits, &page);
                    self.list_hits = out.rows.into_iter().enumerate().filter_map(|(i, a)| a.map(|a| (a, i))).collect();
                }
                ListPaint::Zoom => {
                    self.list_hits.clear();
                    match (&self.list_zoom, &self.zoom_shot) {
                        (Some(zoom), Some((shot, rect))) => pocket_ui::pause_page::paint_zoom(&mut c, &mut self.text, &mut hits, shot, zoom, Some(*rect)),
                        _ => c.clear(0),
                    }
                }
            }
            // The hint keys as painted: a finger on "B Back" goes back, on "A OK" does the row.
            self.list_hint_hits = hits.targets().iter().filter_map(|(a, t)| match t { pocket_ui::touch::Target::Button(b) => Some((*a, *b)), _ => None }).collect();
        } else if self.paused {
            // A flat sheet for touch and controller alike (a controller gets a focus ring and a hint line): the
            // paused picture is only a thumbnail (portrait), never behind the buttons.
            c.clear(pal().void);
            let icon = self
                .slot_icon
                .as_ref()
                .map_or(pocket_ui::save_media::Icon::None, pocket_ui::save_media::Icon::Console);
            let view = TouchView {
                size: (w, h),
                title: &self.title,
                message: &self.message,
                rows: &rows,
                menu: self.menu,
                slot: self.cur.save,
                place_name: &selected_place_name,
                filled: &self.filled_slots,
                kind: pocket_ui::save_media::Kind::of(&self.system),
                system: &self.system,
                icon,
                options: &display_options,
                scroll: self.scroll,
                frame: self.frame.as_deref().zip(game_rect).map(|(image, rect)| (image, rect.w as f64 / rect.h.max(1) as f64)),
                focus: (!self.touch_visible).then_some(self.row),
                grey: [pocket_ui::slots::load_refusal(&self.filled_slots, load_place).is_some() || hardcore, !self.earlier_row.entries.iter().any(|e| !e.damaged()) || hardcore],
                advanced_open: self.advanced_open,
                card: false,
            };
            let out = if matches!(self.menu, Menu::Controls | Menu::Recovery | Menu::Achievements) {
                let (back,max) = if self.menu == Menu::Achievements {
                    play_cards::paint_lines(&mut c, &mut self.text, &pocket_ui::i18n::tr("Achievements"), &self.ra_lines, self.scroll.max(0) as usize)
                } else if self.menu == Menu::Recovery {
                    let lines:Vec<_> = self.note.iter().map(|l|pocket_ui::i18n::tr(l)).collect();
                    play_cards::paint_lines(&mut c,&mut self.text,"Recovery",&lines,self.scroll.max(0) as usize)
                } else if let Some(card) = controls_card.as_ref() {
                    play_cards::paint_card(&mut c, &mut self.text, card, self.scroll.max(0) as usize)
                } else {
                    (Area::new(0, 0, 0, 0), 0)
                };
                TouchOut {hits:vec![(back,0,pocket_ui::i18n::tr("Back"))],scroll:self.scroll.min(max as i32),scroll_max:max as i32,..Default::default()}
            } else if self.menu == Menu::Zoom {
                let back=Area::new(40,h-120,w-80,TARGET_MIN);
                if let Some(image)=&self.frame {self.zoom.paint(&mut c,image,Area::new(0,0,w,h-150));}
                pill(&mut c,&mut self.text,back,"Back",false);
                let label=format!("{} · {:.1}x",pocket_ui::i18n::tr("Zoom"),self.zoom.scale);
                play_cards::paint_badge(&mut c,&mut self.text,&label);
                TouchOut {hits:vec![(back,0,pocket_ui::i18n::tr("Back"))],..Default::default()}
            } else {touch_pause(&mut c, &mut self.text, &view)};
            self.hits = out.hits;
            self.pad_places = out.places;
            self.option_arrows = out.option_arrows;
            self.scroll = out.scroll;
            self.scroll_max = out.scroll_max;
            if let [Some(a), Some(b)] = out.slot_arrows {
                self.slot_arrows = [a, b];
            }
        }
        if !self.paused && self.reminder.is_none() && self.picture.over_game && !self.fps.line().is_empty() {
            // Over the game → FPS, in the top left corner as on Linux.
            let line = self.fps.line().to_string();
            play_cards::paint_badge(&mut c, &mut self.text, &line);
        }
        if !self.paused && self.reminder.is_none() && !self.speed.badge.is_empty() {
            // Fast-forward or rewind: pocket-core's badge, in its pill, in the top right corner.
            paint_pill_at(&mut c, &mut self.text, &self.speed.badge, |w, _, pw, _| (w - pocket_ui::play_speed::BADGE_MARGIN - pw, pocket_ui::play_speed::BADGE_MARGIN));
        }
        if let Some(card)=&self.reminder {pocket_ui::where_was_i::paint(&mut c,&mut self.text,card,h-40,255);}
        if let Some(held)=held_label {
            let label = self.text.translated("{s} held").replace("{s}", &held);
            play_cards::paint_badge(&mut c,&mut self.text,&label);
        }
        if let Some((bar, _)) = &self.level_bar {
            // The volume key's level bar, at the top centre over game and menu (Linux's `overlay` piece 3).
            paint_level_bar(&mut c, &mut self.text, bar);
        }
        self.core.frontend_current();
        self.gfx.backdrop = if self.paused { if list_dark { palette::VOID } else { pal().void } } else { 0 };
        let hw = self.core.hw.as_ref().filter(|_| sample);
        let same_layout = layout_before == (self.controls.clone(), self.dpad, self.menu_button);
        let upload = match band_only {
            Some((y0, y1)) if !self.paused && same_layout => player_graphics::Upload::Rows(y0, y1),
            _ => player_graphics::Upload::All,
        };
        self.gfx.present_frame(&self.pixels, tex_size, self.view, game, upload, &crt, frame_plan.as_ref(), (pic_size, pic_view));
        present_lower(&mut self.gfx, &self.system, &mut self.dual, emulated_ticks, self.picture_gen);
        if let Some(hw) = hw { hw.after_sampling(); }
        self.overlay_size = if self.paused { None } else { Some(self.logical) };
    }
}
/// How far a pressed touch control's glow and shadow reach beyond its area, in overlay pixels (`Player::pad_changed`).
const PAD_GLOW: i32 = 24;
/// The list menu's page as gathered for one paint (`Player::list_paint`), painted by Linux's painter (`pause_page`).
enum ListPaint {
    Main { title: Option<String>, rows: Vec<pocket_ui::pause_page::MainRow>, sel: usize, window: Option<ListWindow>, note: Option<String>, hints: Vec<(&'static str, &'static str)> },
    Options { rows: Vec<pocket_ui::pause_page::OptRow>, sel: usize, footer: Option<String>, heading: String, explanation: bool, picture: bool, counts: Option<String> },
    /// Options → Zoom (`open_list_zoom`).
    Zoom,
}
/// The window at the right of the main page while Save, Load or Earlier is selected.
struct ListWindow {
    picture: Option<std::sync::Arc<Image>>,
    empty: &'static str,
    note: String,
    /// The slots stand under the picture (Save and Load).
    slots: bool,
}
/// How long the lines about a start stay over the game.
const NOTE_FOR: Duration = Duration::from_secs(8);
/// How long Linux's messages over the game stay (pocket-core's `overlay` notes): a game from the Handheld view's.
const LINUX_NOTE_FOR: Duration = Duration::from_secs(6);
const KEPT_ONLY_LOADS: &str = "A kept moment can only be loaded: pick a slot to save";
/// What the slot picker calls a place: a slot, or one of the kept moments after them.
/// The status corner of the pause menu's pages (Linux's pill at the top right): the time as the system shows it, and the
/// battery as Android says it (the low-battery guard's last reading, `player_battery`: sysfs is closed to an app).
fn player_corner() -> pocket_ui::status_corner::Corner {
    let clock = pocket_ui::status_corner::clock_from_libc();
    let battery = player_battery::last().map(|level| level.corner().label());
    pocket_ui::status_corner::Corner { clock, wifi: false, battery }
}
fn place_name(place: usize, slots: usize) -> String {
    match place.checked_sub(slots) {
        Some(kept) => format!("Kept moment {}", kept + 1),
        None => format!("Slot {}", place + 1),
    }
}
fn note_text(line: &str) -> String {
    pocket_ui::i18n::tr(line)
}
/// The lines about the game's start (and what a save or a load did) in pocket-core's dark pill at the bottom centre of
/// the screen, as Linux shows its messages over the game (`pause_page::note_pill`, `NOTE_ALPHA` see-through through the
/// overlay's alpha). Returns what it covers.
/// The level bar of a volume key (`osd::paint`, Linux's picture), at the top centre where Linux's overlay puts it.
fn paint_level_bar(c: &mut Canvas, text: &mut Text, bar: &pocket_ui::osd::Data) {
    use pocket_ui::osd::{H, TOP, W};
    use pocket_ui::pause_page::{NOTE_ALPHA, NOTE_KEY, NOTE_PILL};
    let (w, h) = (c.w, c.h);
    let mut px = vec![NOTE_KEY; (W * H) as usize];
    pocket_ui::osd::paint(&mut Canvas::new(&mut px, W as u32, H as u32), text, 0, 0, bar, NOTE_PILL);
    let (x, y) = (((w - W) / 2).max(0), TOP);
    let alpha = ((NOTE_ALPHA * 255.0) as u32) << 24;
    if c.n() == 1 {
        let pixels = c.pixels_mut();
        for row in 0..H {
            for col in 0..W {
                let p = px[(row * W + col) as usize];
                let (sx, sy) = (x + col, y + row);
                if p != NOTE_KEY && (0..w).contains(&sx) && (0..h).contains(&sy) {
                    pixels[(sy * w + sx) as usize] = alpha | (p & 0xff_ffff);
                }
            }
        }
    } else {
        let a = (NOTE_ALPHA * 255.0) as u8;
        for row in 0..H {
            for col in 0..W {
                let p = px[(row * W + col) as usize];
                if p != NOTE_KEY {
                    c.blend(x + col, y + row, p, a);
                }
            }
        }
    }
}
fn paint_note_pill(c: &mut Canvas, text: &mut Text, lines: &[String]) -> Area {
    let msg = play_cards::note_sentences(&lines.iter().map(|l| note_text(l)).collect::<Vec<_>>());
    paint_pill_at(c, text, &msg, |w, h, pw, ph| ((w - pw) / 2, h - pocket_ui::pause_page::NOTE_MARGIN - ph))
}
/// `msg` in pocket-core's pill (`pause_page::note_pill`), placed by `at` (canvas width and height, pill width and height →
/// its top left). Returns what it covers.
fn paint_pill_at(c: &mut Canvas, text: &mut Text, msg: &str, at: impl Fn(i32, i32, i32, i32) -> (i32, i32)) -> Area {
    use pocket_ui::pause_page::{note_pill, NOTE_ALPHA, NOTE_KEY};
    let (w, h) = (c.w, c.h);
    let (pw, ph, px) = note_pill(text, msg, w as u32);
    let (x, y) = at(w, h, pw, ph);
    let alpha = ((NOTE_ALPHA * 255.0) as u32) << 24;
    let pixels = c.pixels_mut();
    for row in 0..ph {
        for col in 0..pw {
            let p = px[(row * pw + col) as usize];
            let (sx, sy) = (x + col, y + row);
            if p != NOTE_KEY && (0..w).contains(&sx) && (0..h).contains(&sy) {
                pixels[(sy * w + sx) as usize] = alpha | (p & 0xff_ffff);
            }
        }
    }
    Area::new(x, y, pw, ph)
}
/// A band at the top of the game with the lines about its start; the band is what it covers. Colours are the band's own
/// over any game: the overlay's black is see-through.
fn paint_note(c: &mut Canvas, text: &mut Text, w: i32, lines: &[String]) -> Area {
    let wrapped: Vec<String> = lines.iter().flat_map(|l| text.wrap_at_most(Face::Body, 34, &note_text(l), w - 2 * EDGE, 3)).collect();
    let step = type_scale::row(44, 34);
    let area = Area::new(0, 0, w, wrapped.len() as i32 * step + 2 * GAP);
    c.rect(area.x, area.y, area.w, area.h, 0x241f1a);
    for (i, line) in wrapped.iter().enumerate() {
        text.draw(c, Face::Body, 34, EDGE, GAP + (i as i32 + 1) * step - 12, 0xf4efe6, line);
    }
    area
}
// Touch pause menu. Sizes are logical pixels (about 2.2 per dp): every target is at least 106 (48 dp) high with
// gaps of 20 (9 dp); the primary button is 128 (58 dp). The sizes and the head are in `pause_head`.
struct TouchView<'a> {
    size: (i32, i32),
    title: &'a str,
    message: &'a str,
    rows: &'a [String],
    menu: Menu,
    slot: usize,
    place_name: &'a str,
    filled: &'a [bool; 8],
    kind: pocket_ui::save_media::Kind,
    system: &'a str,
    icon: pocket_ui::save_media::Icon<'a>,
    options: &'a [FileOption],
    scroll: i32,
    // The paused picture and its display aspect: a thumbnail in the room a portrait phone leaves above the buttons.
    frame: Option<(&'a Image, f64)>,
    // The controller's row (a ring round it and a hint line at the bottom); None under a finger.
    focus: Option<usize>,
    // The rows that can't be chosen now (Load on an empty slot, Earlier before the first): grey, as on Linux.
    grey: [bool; 2],
    advanced_open: bool,
    // Cozy extra "Memory card in the pause menu": the whole card or cartridge under the slot name.
    card: bool,
}
#[derive(Default)]
struct TouchOut {
    hits: Vec<(Area, usize, String)>,
    slot_arrows: [Option<Area>; 2],
    /// The pause sheet's buttons and slot (`pause_head::places`); empty on every other page.
    places: Vec<(usize, Area)>,
    option_arrows: Vec<(Area, usize, i32, String)>,
    scroll: i32,
    scroll_max: i32,
}
fn centered(c: &mut Canvas, text: &mut Text, face: Face, px: u32, area: Area, color: u32, label: &str) {
    let (px, label) = pause_head::button_words(text, face, px, label, area.w - 24);
    let width = text.width(face, px, &label);
    text.draw(c, face, px, area.x + (area.w - width) / 2, area.y + area.h / 2 + type_scale::mid(px), color, &label);
}
fn chevron(c: &mut Canvas, cx: i32, cy: i32, right: bool, color: u32) {
    let (reach, thick) = (18, 7);
    for i in 0..=reach {
        let x = if right { cx - reach / 2 + i } else { cx + reach / 2 - i - thick + 1 };
        c.rect(x, cy - reach + i, thick, 1, color);
        c.rect(x, cy + reach - i, thick, 1, color);
    }
}
fn pill(c: &mut Canvas, text: &mut Text, area: Area, label: &str, primary: bool) {
    pill_in(c, text, area, label, primary, false)
}
/// A pill whose `grey` label says it can't be chosen now.
fn pill_in(c: &mut Canvas, text: &mut Text, area: Area, label: &str, primary: bool, grey: bool) {
    // The primary button is the paper selection of the design language; on a light page paper would vanish, so ink.
    let (fill, on_fill) = if pal().is_light() { (pal().ink, pal().select) } else { (pal().select, pal().ink) };
    let bg = if primary { fill } else { pal().pill };
    if pocket_ui::retro::on() { pocket_ui::retro::frame(c, area.x, area.y, area.w, area.h, bg); }
    else { c.round_rect(area.x, area.y, area.w, area.h, area.h / 2, bg); }
    if primary {
        centered(c, text, Face::Title, 52, area, on_fill, label);
    } else {
        centered(c, text, Face::Body, 38, area, if grey { pal().dust } else { pal().text }, label);
    }
}
/// The key of the Options page's Disc row (`Player::display_options`).
const DISC_ROW: &str = "disc";
/// The options page's sections, in page order: the player's own picture settings first, then the core's.
const SECTIONS: [&str; 6] = ["Picture", "Sound", "Controls", "Speed", "Cheats", "Advanced (this emulator)"];
/// The section that starts closed: what is particular to one emulator (its model, BIOS, presets, restarts).
const ADVANCED: usize = 5;
/// The Controls and Cheats sections: the list menu's Options has a page for each (`pause_options`).
const CONTROLS: usize = 2;
const CHEATS: usize = 4;
/// Which section of `SECTIONS` option `row` of `display_options` goes in, by its key and name.
fn option_section(option: &FileOption, row: usize) -> usize {
    if row < picture::ROWS {
        return 0;
    }
    if option.key == "hold_toggle" || option.key == DISC_ROW {return 2;}
    if option.key.starts_with("cheat.") {return 4;}
    pocket_ui::core_options::player_section(&option.key, &option.label, option_name(&option.label).1)
}
/// The options' rows in page order: by section, each section in the core's own order.
fn option_order(options: &[FileOption]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..options.len()).collect();
    order.sort_by_key(|&i| option_section(&options[i], i));
    order
}
/// What a controller steps through on the options page: the clear sections, then the "Advanced (this emulator)"
/// row (`options.len() + 1`), then its options when it is open. Back (`options.len()`) comes after.
fn option_page(options: &[FileOption], open: bool) -> Vec<usize> {
    let order = option_order(options);
    let (clear, advanced): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|&i| option_section(&options[i], i) != ADVANCED);
    let mut page = clear;
    if !advanced.is_empty() {
        page.push(options.len() + 1);
        if open {
            page.extend(advanced);
        }
    }
    page
}
/// A core option's name without the handheld's "(Restart)" note, and whether it only works after a restart.
fn option_name(label: &str) -> (String, bool) {
    for mark in [" (Restart)", "(Restart)", " (restart)", " (Requires Restart)", " (requires restart)"] {
        if let Some(name) = label.strip_suffix(mark).or_else(|| label.find(mark).map(|at| &label[..at])) {
            return (name.trim().to_string(), true);
        }
    }
    (label.to_string(), false)
}
/// A value as a player reads it: On/Off instead of enabled/disabled, a capital first letter.
fn option_value(value: &str) -> String {
    match value.to_lowercase().as_str() {
        "enabled" | "on" | "true" => "On".into(),
        "disabled" | "off" | "false" => "Off".into(),
        _ => {
            let mut chars = value.chars();
            chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        }
    }
}
/// The controller's focus: a ring round `area` in the text colour.
fn ring(c: &mut Canvas, area: Area) {
    let grow = 7;
    c.round_rect(area.x - grow, area.y - grow, area.w + 2 * grow, area.h + 2 * grow, (area.h + 2 * grow) / 2, pal().text);
    c.round_rect(area.x - 2, area.y - 2, area.w + 4, area.h + 4, (area.h + 4) / 2, pal().void);
}
fn touch_pause(c: &mut Canvas, text: &mut Text, v: &TouchView) -> TouchOut {
    let (w, h) = v.size;
    let portrait = pause_head::portrait(w, h, v.card);
    let mut out = TouchOut::default();
    let inner = w - 2 * EDGE;
    // A controller's keys go in a line at the bottom; a finger needs none.
    let hint_h = if v.focus.is_some() { 56 } else { 0 };
    let bottom = h - 36 - hint_h;
    // Options repaints this same heading after clipping its scrolling rows below.
    let title = if v.menu == Menu::Options { text.fit(Face::Title, 46, "Options", if portrait { inner } else { inner - 420 }) } else { String::new() };
    let mut top = 170;
    if v.menu == Menu::Options {
        text.draw(c, Face::Title, 46, EDGE, 92, pal().chalk, &title);
    } else {
        // The game's whole name (two lines when it needs them, never translated) and the status line under it; the
        // rows start under both and keep their height.
        let head = pause_head::layout(text, v.title, v.message, inner, bottom, pause_head::rows_need(portrait, v.card));
        pause_head::paint(c, text, &head, EDGE, pal().chalk, pal().dust);
        top = head.bottom;
    }
    if v.focus.is_some() {
        let hint = if v.menu == Menu::Options { "A Choose · ‹ › Change · B Back" } else { "A Choose · B Continue · L / R Slot" };
        let hint = text.fit(Face::Body, 28, hint, inner);
        text.draw(c, Face::Body, 28, EDGE, h - 40, pal().dust, &hint);
    }
    if v.menu == Menu::Options {
        let tall = ((bottom - top - GAP - 100) / 6).clamp(TARGET_MIN, 124);
        // Back: the bottom of a portrait page, the top right of a landscape one (rows keep the full height).
        let back = if portrait {
            Area::new(EDGE, bottom - tall, inner, tall)
        } else {
            Area::new(w - EDGE - 400, 28, 400, tall.min(112))
        };
        let cols = if portrait { 1 } else { 2 };
        let (win_top, win_bottom) = (if portrait { top } else { back.y + back.h + GAP }, if portrait { back.y - GAP } else { bottom });
        let col_w = (inner - (cols - 1) * GAP) / cols;
        let (zone, row_h, head_h) = (116, 128.max(type_scale::px(26) as i32+type_scale::px(36) as i32+44), type_scale::row(76,40));
        // The page: a heading per section ("Picture", "Sound", "Controls", "Speed", "Game"), its rows under it.
        let order = option_order(v.options);
        let mut places: Vec<(usize, i32, i32)> = Vec::new();
        let mut heads: Vec<(&str, i32)> = Vec::new();
        let mut toggle: Option<(i32, usize)> = None;
        let mut y = 0;
        for (s, name) in SECTIONS.iter().enumerate() {
            let rows: Vec<usize> = order.iter().copied().filter(|&i| option_section(&v.options[i], i) == s).collect();
            if rows.is_empty() {
                continue;
            }
            if s == ADVANCED {
                // A row of its own that opens the group: "Advanced (this emulator) · 6".
                toggle = Some((y + 8, rows.len()));
                places.push((v.options.len() + 1, 0, y + 8));
                y += 8 + 104 + GAP;
                if !v.advanced_open {
                    continue;
                }
            } else {
                heads.push((name, y));
                y += head_h;
            }
            for (n, i) in rows.iter().enumerate() {
                places.push((*i, n as i32 % cols, y + n as i32 / cols * (row_h + GAP)));
            }
            y += (rows.len() as i32 + cols - 1) / cols * (row_h + GAP) + 8;
        }
        let content = y;
        out.scroll_max = (content - (win_bottom - win_top)).max(0);
        let mut scroll = v.scroll;
        if let Some((_, _, fy)) = v.focus.and_then(|f| places.iter().find(|(i, _, _)| *i == f)) {
            // The controller's row stays in view (its heading too when it is the first of a section).
            if fy - head_h < scroll {
                scroll = fy - head_h;
            } else if fy + row_h > scroll + (win_bottom - win_top) {
                scroll = fy + row_h - (win_bottom - win_top);
            }
        }
        out.scroll = scroll.clamp(0, out.scroll_max);
        let visible = |a: Area| {
            let (y0, y1) = (a.y.max(win_top), (a.y + a.h).min(win_bottom));
            (y1 > y0).then(|| Area::new(a.x, y0, a.w, y1 - y0))
        };
        for (name, hy) in &heads {
            let base = win_top + hy - out.scroll + 52;
            if base > win_top + 30 && base < win_bottom {
                text.draw(c, Face::Title, 40, EDGE + 8, base, pal().chalk, name);
            }
        }
        if let Some((ty, count)) = toggle {
            let area = Area::new(EDGE, win_top + ty - out.scroll, inner, 104);
            if area.y + area.h >= win_top && area.y <= win_bottom {
                if v.focus == Some(v.options.len() + 1) {
                    ring(c, area);
                }
                if pocket_ui::retro::on() { pocket_ui::retro::frame(c, area.x, area.y, area.w, area.h, pal().spine); }
                else { c.round_rect(area.x, area.y, area.w, area.h, area.h / 2, pal().spine); }
                let name = text.translated("Advanced (this emulator)").to_string();
                let label = format!("{name} · {count}");
                text.draw(c, Face::Title, 38, area.x + 48, area.y + area.h / 2 + type_scale::mid(38), pal().chalk, &label);
                // A drawn chevron: down while closed, up while open.
                let (cx, cy) = (area.x + area.w - 70, area.y + area.h / 2);
                for i in 0..=16 {
                    let dy = if v.advanced_open { 8 - i / 2 } else { -8 + i / 2 };
                    c.rect(cx - 16 + i, cy + dy - 3, 3, 6, pal().text);
                    c.rect(cx + 16 - i - 2, cy + dy - 3, 3, 6, pal().text);
                }
                if let Some(a) = visible(area) {
                    out.hits.push((a, v.options.len() + 1, text.translated("Advanced (this emulator)").to_string()));
                }
            }
        }
        for &(i, col, py) in &places {
            if i >= v.options.len() {
                continue;
            }
            let option = &v.options[i];
            let area = Area::new(EDGE + col * (col_w + GAP), win_top + py - out.scroll, col_w, row_h);
            if area.y + area.h < win_top || area.y > win_bottom {
                continue;
            }
            if v.focus == Some(i) {
                ring(c, area);
            }
            if pocket_ui::retro::on() { pocket_ui::retro::frame(c, area.x, area.y, area.w, area.h, pal().pill); }
            else { c.round_rect(area.x, area.y, area.w, area.h, row_h / 2, pal().pill); }
            let many = option.values.len() > 1;
            let arrow = if many { pal().text } else { pal().off };
            chevron(c, area.x + zone / 2 + 6, area.y + row_h / 2, false, arrow);
            chevron(c, area.x + area.w - zone / 2 - 6, area.y + row_h / 2, true, arrow);
            let middle = Area::new(area.x + zone, area.y, area.w - 2 * zone, row_h);
            let (name, restart) = option_name(&option.label);
            let name = if restart {
                let after = text.translated("after a restart").to_string();
                format!("{name} · {after}")
            } else {
                name
            };
            let label = text.fit(Face::Body, 26, &name, middle.w);
            let width = text.width(Face::Body, 26, &label);
            text.draw(c, Face::Body, 26, middle.x + (middle.w - width) / 2, area.y + type_scale::px(26) as i32 + 16, pal().soft, &label);
            let value = text.fit(Face::Body, 36, &option_value(option.label_of(&option.current)), middle.w);
            let width = text.width(Face::Body, 36, &value);
            text.draw(c, Face::Body, 36, middle.x + (middle.w - width) / 2, area.y + type_scale::px(26) as i32 + type_scale::px(36) as i32 + 28, pal().text, &value);
            // Taps only count inside the visible window, not under the header or the Back button.
            if many {
                if let Some(a) = visible(Area::new(area.x, area.y, zone, row_h)) {
                    out.option_arrows.push((a, i, -1, format!("{} · previous value", option.label)));
                }
                if let Some(a) = visible(Area::new(area.x + area.w - zone, area.y, zone, row_h)) {
                    out.option_arrows.push((a, i, 1, format!("{} · next value", option.label)));
                }
            }
            if let Some(a) = visible(middle) {
                out.hits.push((a, i, v.rows[i].clone()));
            }
        }
        // Rows slide under the header and the Back button: cover them with the page.
        c.rect(0, 0, w, win_top, pal().void);
        c.rect(0, win_bottom, w, (if portrait { back.y } else { bottom }) - win_bottom, pal().void);
        if portrait {
            c.rect(0, back.y - GAP, w, back.h + GAP, pal().void);
        }
        text.draw(c, Face::Title, 46, EDGE, 92, pal().chalk, &title);
        if v.focus == Some(v.options.len()) {
            ring(c, back);
        }
        pill(c, text, back, "Back", false);
        out.hits.push((back, v.options.len(), text.translated("Back").to_string()));
        let window = win_bottom - win_top;
        if content > window {
            let bar = (window * window / content).max(40);
            let at = win_top + (window - bar) * out.scroll / out.scroll_max.max(1);
            c.round_rect(w - 14, at, 6, bar, 3, pal().chip);
        }
        return out;
    }
    // With the whole memory card the slot picker is taller, to show the medium.
    let labels = ["Continue", "Save", "Load", "Earlier", "Options", "Screenshot", "Controls", "Zoom", "Save & quit", "Achievements"];
    // A game with an account signed in has one more row (Achievements, last); everyone else sees the layout as before.
    let picker = |c: &mut Canvas, text: &mut Text, out: &mut TouchOut, area: Area| {
        if v.focus == Some(pause_head::PICKER) {
            ring(c, area);
        }
        if pocket_ui::retro::on() { pocket_ui::retro::frame(c, area.x, area.y, area.w, area.h, pal().pill); }
        else { c.round_rect(area.x, area.y, area.w, area.h, 28, pal().pill); }
        let zone = 120.min(area.w / 4);
        let (left, right) = (Area::new(area.x, area.y, zone, area.h), Area::new(area.x + area.w - zone, area.y, zone, area.h));
        chevron(c, left.x + zone / 2 + 6, area.y + area.h / 2, false, pal().text);
        chevron(c, right.x + zone / 2 - 6, area.y + area.h / 2, true, pal().text);
        out.slot_arrows = [Some(left), Some(right)];
        let middle = Area::new(area.x + zone, area.y, area.w - 2 * zone, area.h);
        let name = v.place_name;
        centered(c, text, Face::Body, 36, Area::new(middle.x, area.y + 6, middle.w, 62), pal().text, &name);
        if v.card {
            // The medium with its eight slots (as the info page shows it), in the room under the name.
            let room = Area::new(middle.x, area.y + 70, middle.w, area.h - 70 - 14);
            let l = pocket_ui::save_media::Layout::fitted(v.kind, v.filled.len(), room.w, room.h);
            let slots = pocket_ui::save_media::Slots {
                filled: v.filled,
                ring: Some(v.slot),
                icon: v.icon,
                label: None,
                stripe: pocket_ui::document_library::system(v.system).map_or(pal().chip, |s| s.3),
                numbers: true,
            };
            pocket_ui::save_media::paint(c, text, v.kind, room.x + (room.w - l.w) / 2, room.y + (room.h - l.h) / 2, &l, &slots);
        } else {
            let b = ((middle.w - 7 * 14) / 8).clamp(20, 44);
            pocket_ui::save_media::paint_row(c, v.kind, middle.x + middle.w / 2, area.y + area.h - 46, b, 14, v.filled, Some(v.slot), v.icon);
        }
    };
    let button = |c: &mut Canvas, text: &mut Text, out: &mut TouchOut, area: Area, row: usize| {
        if v.focus == Some(row) {
            ring(c, area);
        }
        let grey = matches!(row, 2 | 3) && v.grey[row - 2];
        pill_in(c, text, area, if row == 8 { &v.rows[row] } else { labels[row] }, row == 0, grey);
        // The accessibility label follows the interface language, like the painted one.
        out.hits.push((area, row, text.translated(&v.rows[row]).to_string()));
    };
    // The places come from `pause_head::places`, which the D-pad walks too (its tests check every Android screen).
    let places = pause_head::places(w, h, top, bottom, v.card, v.rows.len() > 9);
    let at = |row: usize| places.iter().find(|(r, _)| *r == row).map(|(_, a)| *a);
    if let (true, Some((image, aspect)), Some(first)) = (portrait, v.frame, at(0)) {
        // The paused picture in the room a portrait phone leaves above the buttons.
        let (room_top, room_bottom) = (top + 20, first.y - 2 * GAP);
        let ih = ((room_bottom - room_top) as f64).min(inner as f64 / aspect);
        if ih >= 200.0 {
            let iw = (ih * aspect) as i32;
            let ih = ih as i32;
            c.blit_scaled(image, (w - iw) / 2, room_top + (room_bottom - room_top - ih) / 2, iw, ih);
        }
    }
    for &(row, area) in &places {
        if row == pause_head::PICKER {
            picker(c, text, &mut out, area);
        } else {
            button(c, text, &mut out, area, row);
        }
    }
    out.places = places;
    out
}
/// The core's frame rate as a vote to Android's compositor (`FrameRate.java`): on a panel of 80 Hz or more Android may
/// switch to the game's rate; on a 60 Hz panel there is no vote. The line says which.
fn vote_frame_rate(core_fps: f64) -> bool {
    match pocket_ui::platform::android::strings("requestFrameRate", &[&format!("{core_fps:.4}")]) {
        Ok(why) if why.is_empty() => {
            log::info!("player frame rate vote: {core_fps:.4} fps (fixed source)");
            true
        }
        Ok(why) | Err(why) => {
            log::info!("player frame rate vote: none ({why})");
            false
        }
    }
}
fn display_refresh_hz() -> f64 {
    pocket_ui::platform::android::string("displayRefreshRate").parse::<f64>().ok()
        .filter(|hz| hz.is_finite() && (10.0..=480.0).contains(hz)).unwrap_or(60.0)
}
/// An error as the player's screen shows it: our sentence as it is, anything else (an OS error, a core's or a library's
/// words) as `instead`, the raw text in the log (`save_trouble::shown`). Every error that reaches `message` or the
/// start dialog goes through here (`save_trouble::tests`).
fn said(error: String, instead: &'static str) -> String {
    // A question for the shelf, not a sentence (`frozen::ask`).
    if pocket_ui::frozen::asked(&error).is_some() { return error; }
    let shown = pocket_ui::save_trouble::shown(&error, instead);
    if shown != error { log::warn!("player: {instead} ({error})"); }
    shown
}

/// The second display of a split DS game, drawn with the picture the main display just showed, before the core may
/// write its next one (`hw_render::after_sampling`). Skips redundant EGL surface switches and GPU draws on idle
/// refreshes (`emulated_ticks == 0`) or duplicate frames when no picture, layout, shader, or surface state changed.
fn present_lower(gfx: &mut Graphics, system: &str, dual: &mut player_dual::Dual, emulated_ticks: u32, picture_gen: u64) {
    if !pocket_ui::ds_dual::supports(system, &dual.core) {
        return;
    }
    let shown = dual.output.map(|(g, _)| g);
    let (surface, surface_needs_draw) = player_dual::surface_state(shown);
    let key = player_lower_core::LowerPresentKey {
        picture_gen,
        half: dual.lower,
        variant: gfx.variant,
        pt_strength: gfx.pt_strength,
        upscaled_3d: gfx.upscaled_3d,
        has_last: gfx.has_last(),
        surface,
    };
    if !dual.lower_present.should_draw(emulated_ticks, key, surface_needs_draw) {
        dual.lower_present.record_skipped();
        return;
    }
    let half = dual.lower;
    let drawn = player_dual::on_lower(shown, |size| gfx.draw_lower(size, half));
    dual.lower_present.record_result(key, drawn);
}
fn string(env: &Env, value: &JString) -> String {
    value.try_to_string(env).unwrap_or_default()
}
/// Native Android dialogs use the same tables and language as the player, initialized by nativeCreate before its
/// error callback. The Java UI thread follows the process language, as the renderer's GL thread does.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeTranslate<'local>(
    mut env: EnvUnowned<'local>, _: JObject<'local>, value: JString<'local>,
) -> JString<'local> {
    env.with_env(|env| {
        let text = pocket_ui::i18n::tr(&string(env, &value));
        env.new_string(text)
    })
    .resolve::<LogErrorAndDefault>()
}
/// Routes the player process's stderr/stdout (`eprintln!` in cores, libretro and Vulkan/GLES bridge) to logcat
/// using the shared fault-tolerant, bounded-chunk pipe reader (`pocket_ui::stdio_log`).
fn stdio_to_log() {
    let _ = pocket_ui::stdio_log::install(|line| log::info!("{line}"));
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeCreate<'local>(
    mut env: EnvUnowned<'local>,
    activity: JObject<'local>,
    core: JString<'local>,
    rom: JString<'local>,
    system: JString<'local>,
    key: JString<'local>,
    title: JString<'local>,
) -> JString<'local> {
    env.with_env(|env| -> jni::errors::Result<JString<'local>> {
        android_logger::init_once(android_logger::Config::default().with_tag("PocketMvp").with_max_level(log::LevelFilter::Info));
        stdio_to_log();
        let initialized = env
            .get_java_vm()
            .map_err(|e| e.to_string())
            .and_then(|vm| unsafe { pocket_ui::platform::android::initialize(vm.get_raw(), activity.as_raw()) });
        if let Err(error) = initialized {
            return env.new_string(error);
        }
        // The launch carries the current preferences, so a fast launch cannot race the async disk writer.
        let prefs: serde_json::Value = serde_json::from_str(&pocket_ui::platform::android::string("playerSettings"))
            .unwrap_or_else(|_| pocket_ui::android_games::load_preferences(&pocket_ui::platform::data_dir()));
        // As `Preferences::chosen_language`: the choice, or what an older version wrote, or the phone's.
        let language = prefs["language"].as_str().map(pocket_ui::i18n::Lang::from_locale).or(prefs["german"].as_bool().map(|g| if g { pocket_ui::i18n::Lang::De } else { pocket_ui::i18n::Lang::En })).unwrap_or_else(|| pocket_ui::i18n::Lang::from_system_locale(&pocket_ui::platform::android::string("language")));
        pocket_ui::i18n::set(language);
        let font_scale = pocket_ui::platform::android::string("fontScale").parse::<f32>().unwrap_or(1.0);
        pocket_ui::type_scale::set_system_scale(font_scale);
        pocket_ui::type_scale::refresh_android_display(|| pocket_ui::platform::android::string("displayDensity"));
        let text_size = prefs["text_size"].as_str().unwrap_or("normal");
        // Two sizes since 05.12.2026: a saved "medium" is Large, as in the launcher's settings; a system font between is the
        // system scale's own (`set_system_scale`).
        pocket_ui::type_scale::set(if font_scale >= 1.25 || text_size == "large" || text_size == "medium" {
            pocket_ui::text_size::TextSize::Large
        } else {
            pocket_ui::text_size::TextSize::Normal
        });
        // The launcher's look settings (colours, font, hint symbols, motion, Cozy extras) apply here too.
        macro_rules! pref {
            ($ty:ty, $key:expr) => {
                serde_json::from_value::<$ty>(prefs[$key].clone()).unwrap_or_default()
            };
        }
        let extras = pref!(pocket_ui::cozy_extras::Extras, "extras");
        let font = pref!(pocket_ui::font_style::FontStyle, "font");
        let colours = serde_json::from_value::<pocket_ui::palette::Colours>(prefs["colours"].clone()).ok();
        let retro_colours = serde_json::from_value::<pocket_ui::palette::Colours>(prefs["retro_colours"].clone()).ok();
        pocket_ui::font_style::set(font);
        pocket_ui::palette::set_colours(pocket_ui::palette::Colours::resolve_saved(font, colours, retro_colours));
        pocket_ui::font_style::set_retro_letters(pref!(pocket_ui::font_style::RetroLetters, "retro_letters"));
        pocket_ui::button_prompts::set(pref!(pocket_ui::button_prompts::PromptStyle, "prompts"));
        pocket_ui::motion::set_level(pref!(pocket_ui::motion::Motion, "motion"));
        pocket_ui::motion::set_cozy(prefs["cozy"].as_bool().unwrap_or(true));
        pocket_ui::cozy_extras::set(extras);
        pocket_ui::audio::set_mono(prefs["mono_audio"].as_bool().unwrap_or(false));
        pocket_ui::second_display::set_play_on_available(prefs["play_on_available"].as_bool().unwrap_or(false));
        let headphone_pause = !prefs["headphone_pause_off"].as_bool().unwrap_or(false);
        pocket_ui::audio::set_headphone_pause(headphone_pause);
        pocket_ui::audio::set_disconnect_mute(false);
        let night_dir = pocket_ui::volume_steps::night_volume_dir(&pocket_ui::platform::data_dir());
        let saved_night = pocket_ui::volume_steps::load_night_step(&night_dir);
        let night_volume = pocket_ui::platform::android::strings("volumeLevels", &[]).ok()
            .as_deref()
            .and_then(pocket_ui::volume_steps::Levels::parse)
            .map_or(saved_night, |lv| pocket_ui::volume_steps::reconcile_android_night(lv, saved_night));
        pocket_ui::audio::set_night_step(night_volume);
        if night_volume != saved_night {
            pocket_ui::volume_steps::save_night_step(&night_dir, night_volume);
        }
        let core = string(env, &core);
        let rom = string(env, &rom);
        let system = string(env, &system);
        let key = string(env, &key);
        let title = string(env, &title);
        // Game rumble for every game (haptics.json, as on Linux; a game from the handheld view brings that view's switch,
        // `rumble::player_games_rumble`) and this game's strength, before the core's first frame can ask for a rumble.
        pocket_ui::rumble::set_games_rumble_live(pocket_ui::rumble::player_games_rumble(&prefs, &pocket_ui::platform::data_dir()));
        pocket_ui::rumble::set_strength(pocket_ui::rumble::Strength::parse(prefs["picture"][pause_options::RUMBLE_KEY].as_str().unwrap_or("medium")));
        let error = PLAYER.with(|slot| {
            slot.borrow_mut().take();
            let frozen = prefs["frozen_shown"].as_bool().unwrap_or(false);
            let game_key = key.clone();
            match Player::new(&core, &rom, system, key, title, prefs["light"].as_bool().unwrap_or(false), frozen) {
                Ok(mut player) => {
                    // The sidecar came from this game's SAF document. No database is downloaded or shared by name.
                    // Hardcore: no cheats, and no Cheats rows in Options (`achievements::hardcore`).
                    if pocket_ui::cheats::android_player_core(&player.core.name) && !player.hardcore() {
                        player.cheats = pocket_ui::cheats::CheatMenu::from_text(&player.system, player.data.join("android-cheats").join(format!("{}.json",player.key)), prefs["cheat_text"].as_str().unwrap_or(""));
                        if let Some(cheats) = &player.cheats { player.core.set_cheats(&cheats.codes()); }
                    }
                    // A game from the Handheld view: its pause menu is the handhelds' (`pause_list`).
                    player.list_menu = prefs["pause_menu"].as_str() == Some("handheld");
                    player.kids_mode = prefs["kids_mode"].as_bool().unwrap_or(false);
                    // Settings › Controls › Buttons › Game buttons (the Handheld view's settings.json): where the pads' A sits.
                    player.pads.set_game_buttons(pref!(pocket_ui::pad::android::GameButtons, "game_buttons"));
                    // Auto-Dock mode: promote connected external BT/USB controller to Player 1 (Zero-Lockout fallback).
                    player.pads.set_dock_external_p1(prefs["dock_external_p1"].as_bool().unwrap_or(false));
                    // Rumble as Speed, rumble, fan › Rumble says for this game (Linux's `Extras::apply_settings`), now with its
                    // defaults; Game rumble (off wins over it) was set before the core started, above.
                    pocket_ui::rumble::set_strength(pocket_ui::rumble::Strength::parse(player.picture.value(pause_options::RUMBLE_KEY).unwrap_or("medium")));
                    player.sounds_muted = prefs["muted"].as_bool().unwrap_or(false);
                    player.haptics = prefs["haptics"].as_bool().unwrap_or(false);
                    player.text_size = serde_json::from_value(prefs["text_size"].clone()).unwrap_or_default();
                    // Options › Controls (Linux's page): the button choices from the game's settings (`ctl.*`).
                    player.load_controls();
                    if player.start_open() || player.resumed && (player.hw_picture.is_some() || player.frame.is_some()) {
                        let r=&prefs["reminder"];
                        if let Some(ago)=r["ago"].as_str() {
                            log::info!("Android reminder: {ago}");
                            let card=Some(pocket_ui::where_was_i::Card{ago:ago.into(),played:r["played"].as_str().map(str::to_string),progress:r["progress"].as_str().map(str::to_string),art:None,note:r["note"].as_str().map(str::to_string)});
                            if player.start_open() { player.reminder_due=card; } else { player.reminder=card; }
                        }
                    }
                    if !player.note.is_empty() && player.system == "psp" && !player.resumed && !player.start_open() {
                        player.pause(true);
                        player.menu=Menu::Recovery;
                    }
                    // Cozy's switch-on also over a continued moment (`cabinet::starts_cozy`), with the Motion the player chose (set
                    // from the view's settings above): Reduced motion played the old-TV switch-on regardless.
                    let cozy = pocket_ui::cabinet::starts_cozy(prefs["cozy"].as_bool().unwrap_or(true), pocket_ui::motion::level());
                    player.crt_done = player.paused || !cozy || !extras.tv_switch_on || pocket_ui::platform::android::string("batterySaver") == "true";
                    player.core.frontend_current();
                    player.night_volume = night_volume;
                    player.headphone_pause = headphone_pause;
                    PLAYER_UNPAUSED.store(!player.paused, std::sync::atomic::Ordering::Release);
                    if player.list_menu {
                        if let Some(rom) = prefs["settings_rom"].as_str() {
                            pocket_ui::launch_start::record_playing(&player.data.join("handheld"), &player.system, Path::new(rom), None);
                        }
                    }
                    hw_render::before_any_end(player.left());
                    *slot.borrow_mut() = Some(player);
                    player_battery::start();
                    String::new()
                }
                // The dialog "Game couldn't start" shows our sentence, never a library's words (`said`). A game from the
                // Handheld view goes back at once instead and its shelf says it (`save_trouble::report_start_failed`); the
                // Java side sees `pause_menu` too and shows no dialog then.
                Err(e @ StartError::Abandoned { .. }) => end_failed_start(&pocket_ui::platform::data_dir(), &game_key, e),
                // A start that failed later, for another reason, with a core that couldn't be taken down.
                Err(e) if CORE_LEFT.load(std::sync::atomic::Ordering::Acquire) => end_failed_start(&pocket_ui::platform::data_dir(), &game_key, e),
                Err(e) => { let sentence = said(e.line(), pocket_ui::save_trouble::START_FAILED);
                    if prefs["pause_menu"].as_str() == Some("handheld") {
                        pocket_ui::save_trouble::report_start_failed(&pocket_ui::platform::data_dir().join("player-start-error"), &sentence);
                    }
                    pocket_ui::i18n::tr(&sentence)
                }
            }
        });
        env.new_string(error)
    })
    .resolve::<LogErrorAndDefault>()
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeFrame(
    mut env: EnvUnowned,
    activity: JObject,
    w: jint,
    h: jint,
    density: jfloat,
    font_scale: jfloat,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    hole_left: jint,
    hole_top: jint,
    hole_right: jint,
    hole_bottom: jint,
) -> jint {
    PLAYER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let result = slot.as_mut().map_or(2, |p| p.frame(w, h, density, [left, top, right, bottom], [hole_left, hole_top, hole_right, hole_bottom], font_scale));
        // The accessibility tree (TalkBack, Switch Access, UI tests) only while Android has a service listening: it was
        // gathered and turned into JSON at every frame of every game, 60 times a second, for nobody.
        let listening = ACCESSIBILITY.load(std::sync::atomic::Ordering::Relaxed);
        if let Some(p) = slot.as_mut().filter(|_| !listening) {
            // The tree as published last is forgotten: a service that comes back gets the screen as it is then.
            p.semantics.clear();
        }
        if let Some(p) = slot.as_mut().filter(|_| listening) {
            let nodes = p.semantic_nodes();
            if nodes != p.semantics {
                p.semantics = nodes;
                env.with_env(|env| -> jni::errors::Result<()> {
                    let text = env.new_string(&p.semantics)?;
                    let object = JObject::from(text);
                    env.call_method(
                        &activity,
                        jni::jni_str!("publishSemantics"),
                        jni::jni_sig!((text: java.lang.String) -> void),
                        &[jni::JValue::Object(&object)],
                    )?;
                    Ok(())
                })
                .resolve::<LogErrorAndDefault>();
            }
        }

        if result == 2 {
            // The game is over and its files are whole: the launcher copies them into the player's folder (never while playing).
            teardown_player(&mut slot);
        }
        result
    })
}

/// Drops the running core and save lock cleanly, settles pending disk writes, and marks saves pending for copy-back.
/// Idempotent: a second call after the core is already dropped is a safe no-op.
fn teardown_player(slot: &mut Option<Player>) {
    // No game left to resume: neither the disconnect watch nor its mute may outlive it.
    PLAYER_UNPAUSED.store(false, std::sync::atomic::Ordering::Release);
    pocket_ui::audio::set_disconnect_mute(false);
    player_lower::clear();
    if let Some(player) = slot.take() {
        retire_player(player);
    }
}

/// Drops `player` and finishes its session: the card writer's last writes on the disk, then the launcher's note to
/// copy the saves back. `nativeIsAlive` stays true until the note is written (`player_live::retire`), so neither a
/// replacement start nor the shelf's end message overtakes it.
fn retire_player(mut player: Player) {
    player.audio.take();
    let left = player.left();
    let put = |player: &mut Player| {
        // The core may not come down: without its context, or when it doesn't come back from the few frames that the question
        // takes, the process ends there. Everything is on the card before that.
        if let Err(trouble) = player.core.keep_battery(!player.start_open()) {
            player.note_save_trouble(Some(trouble));
        }
        player.left()();
        if player.core.watched() && player.core.calm() != Calm::Proven {
            player.leave_core();
        }
        hw_render::it_shows();
    };
    player_live::retire(player, put, || {
        left();
        hw_render::nothing_left();
    });
}

/// Where a start that ended its process says what the next one does about Vulkan (`hw_render::vulkan::starting`).
const VULKAN_NOTES: &str = "vulkan-notes.json";
/// How long the row that has just become Quit without saving takes no press.
const QUIT_AGAIN_AFTER: Duration = Duration::from_millis(700);

/// Why a game goes on in a new instance of its core, and so what happens to the moment it could go on from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Again {
    /// The player wants the game from its start.
    Over,
    /// The core refused the moment, or was left with part of it.
    Refused,
}

/// What the end of a game leaves on the card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    Saved,
    /// Nothing was played: the moment this start had is still the next one's.
    Unplayed,
}

/// The game didn't start and its core stays loaded: everything the next start and the shelf need, on the card.
fn note_failed_start(data: &Path, key: &str, line: &str, note: VulkanNote) {
    let line = if pocket_ui::hw_render::note_start(note) { pocket_ui::save_trouble::START_NEXT_GLES } else { line };
    pocket_ui::save_trouble::report_start_failed(&data.join("player-start-error"), line);
    note_saves(key);
}

/// Ends a start that can't be tried again in this process. Nothing of the core or its graphics is touched.
fn end_failed_start(data: &Path, key: &str, error: StartError) -> ! {
    let note = if let StartError::Abandoned { note, .. } = &error { *note } else { VulkanNote::None };
    let line = said(error.line(), pocket_ui::save_trouble::START_FAILED);
    log::error!("player: the game didn't start and the process ends ({note:?})");
    note_failed_start(data, key, &line, note);
    end_stuck_core()
}

/// The window closes and this process ends, without another call into the core and without anybody's exit handlers: its thread
/// may be anywhere.
fn end_stuck_core() -> ! {
    // Java may end the process itself.
    hw_render::put_on_card();
    if let Err(e) = pocket_ui::platform::android::strings("endStuckCore", &[]) {
        log::warn!("player: {e}");
    }
    pocket_ui::hw_render::end_process()
}

/// The game's last writes handed to the card writer are on the disk, and the launcher is told to copy them back.
fn note_saves(key: &str) {
    pocket_ui::fsutil::settle();
    if let Err(e) = pocket_ui::save_copy::mark_pending(&pocket_ui::platform::data_dir(), key) {
        log::warn!("save copy: no note for the launcher: {e}");
    }
}

/// Explicitly tears down the core on the GL thread (e.g. when the secondary display disappears or the Activity is
/// finishing) so the shelf is only notified after confirmed core teardown and save-lock release.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeTeardown(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(p) = slot.as_mut() {
            if !p.suspended && !p.quit {
                p.suspended = true;
                p.audio.take();
                if let Err(e) = p.automatic() {
                    log::error!("teardown save: {e}");
                }
            }
        }
        teardown_player(&mut slot);
    });
}
/// Android has an accessibility service listening (`PlayerActivity`'s `AccessibilityManager` state): the player then
/// publishes what is on screen (`semantic_nodes`) whenever it changes.
static ACCESSIBILITY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True while the player is actively running a game (neither paused nor torn down), readable from the UI thread.
static PLAYER_UNPAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeAccessibility(_: EnvUnowned, _: JObject, on: jboolean) {
    // Any thread (Android's UI thread calls it): only the flag, the player lives on the GL thread.
    ACCESSIBILITY.store(on, std::sync::atomic::Ordering::Relaxed);
}
/// UI-thread immediate audio mute on headphone/wireless disconnect, before the GL thread finishes pausing.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeHeadphonesDisconnectedNow(_: EnvUnowned, _: JObject) {
    if pocket_ui::audio::headphone_pause() && PLAYER_UNPAUSED.load(std::sync::atomic::Ordering::Acquire) {
        pocket_ui::audio::set_disconnect_mute(true);
    }
}
/// GL-thread pause and calm status notice after headphones or wireless audio disconnect.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeHeadphonesDisconnected(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.headphones_disconnected();
            p.core.frontend_current();
        }
    });
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeKey(
    _: EnvUnowned,
    _: JObject,
    key: jint,
    down: jboolean,
    controller: jboolean,
    device: jint,
    uptime_ms: jlong,
) -> jboolean {
    PLAYER.with(|slot| {
        slot.borrow_mut().as_mut().is_some_and(|p| {
            if controller && down {
                p.input_mode(false);
            }
            let result = p.key_of(device, key, down, uptime_ms.max(0) as u64);
            p.core.frontend_current();
            result
        })
    })
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeSystemBack(
    _: EnvUnowned,
    _: JObject,
    uptime_ms: jlong,
) -> jboolean {
    PLAYER.with(|slot| {
        slot.borrow_mut().as_mut().is_some_and(|p| {
            let result = p.system_back(uptime_ms.max(0) as u64);
            p.core.frontend_current();
            result
        })
    })
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeBackCanceled(
    _: EnvUnowned,
    _: JObject,
    uptime_ms: jlong,
) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.speed.back_canceled(uptime_ms.max(0) as u64);
        }
    });
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeBackGestureProgress(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.speed.back_gesture_progress();
        }
    });
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeAnalog(
    _: EnvUnowned,
    _: JObject,
    x: jfloat,
    y: jfloat,
    rx: jfloat,
    ry: jfloat,
    hx: jfloat,
    hy: jfloat,
    lt: jfloat,
    rt: jfloat,
    device: jint,
) -> jboolean {
    PLAYER.with(|slot| {
        slot.borrow_mut().as_mut().is_some_and(|p| {
            if [x, y, rx, ry, hx, hy, lt, rt].iter().any(|v| v.abs() > 0.01) {
                p.input_mode(false);
            }
            let result = p.analog_of(device, [x, y, rx, ry], [hx, hy], [lt, rt]);
            p.core.frontend_current();
            result
        })
    })
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeTouch(_: EnvUnowned, _: JObject, id: jint, x: jfloat, y: jfloat, phase: jint) -> jboolean {
    PLAYER.with(|slot| {
        slot.borrow_mut().as_mut().is_some_and(|p| {
            let result = p.touch(id, x, y, phase);
            p.core.frontend_current();
            result
        })
    })
}
/// A finger on the second display of a split DS game (`PlayerSecond.java`, queued onto the GL thread).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeDsTouch(_: EnvUnowned, _: jni::objects::JClass, generation: jni::sys::jlong, id: jint, x: jfloat, y: jfloat, phase: jint) -> jboolean {
    PLAYER.with(|slot| slot.borrow_mut().as_mut().is_some_and(|p| p.touch_lower(generation as u64, id, x, y, phase)))
}
/// A parked GL thread has no current context yet. Silence it now and let the
/// next drawable frame perform the normal suspend/save work.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeQuietAudio(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.audio.take();
        }
    });
}

/// Window focus lost (system dialog, notification shade, split screen): release held chord/speed keys so a missed
/// ACTION_UP never leaves BACK or HOME latched.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeFocusLost(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.speed.release_all();
            p.stick_buttons &= !p.speed.suppressed_trigger_bits();
            // A D-pad or hat let go behind the other window: the menu neither repeats on nor misses the next press.
            p.menu_pad.clear();
            p.hat_repeat = Default::default();
        }
    });
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeSuspend(_: EnvUnowned, _: JObject) {
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            // Once the end is decided nothing is saved over it.
            if p.suspended || p.quit {return;}
            p.suspended=true;
            // A finger whose lift Android never sends after the background no longer counts as down (`TouchReveal`).
            p.touch_reveal.cancel();
            p.menu_at_suspend = p.paused;
            if p.paused {
                // A page of the menu is open (Options, Zoom …): it stays as it is for the wake, only what is held lets go
                // (`pause` would put the menu back on its first row).
                p.buttons = 0;
                p.pulses = 0;
                p.touch_pulses = 0;
                p.stick_buttons = 0;
                p.pads.release_all();
                p.speed.release_all();
                p.menu_pad.clear();
                p.hat_repeat = Default::default();
                p.held = Default::default();
                p.fingers.clear();
                p.core.set_analog([0; 4]);
            } else {
                p.pause(true);
            }
            p.audio.take();
            if let Err(e) = p.automatic() {
                log::error!("suspend save: {e}");
                p.message = said(e, pocket_ui::save_trouble::MOMENT_FAILED);
            }
            p.core.frontend_current();
        }
    });
    // Android may end the process in the background without another word: the core options handed to the card writer
    // (`fsutil::write_json_soon`) are on the disk first.
    pocket_ui::fsutil::settle();
}

/// Whether a GL thread in this `:player` process currently owns a live `Player` instance (callable from any thread).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeIsAlive(_: EnvUnowned, _: JObject) -> jboolean {
    player_live::is_alive()
}

/// Tears down the GL thread's `Player` cleanly when a background `PlayerActivity` is replaced by a new launch
/// or destroyed, freeing core memory and releasing its `GameLock` (`flock`) before the replacement starts.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeStop(_: EnvUnowned, _: JObject, has_context: jboolean) {
    PLAYER_UNPAUSED.store(false, std::sync::atomic::Ordering::Release);
    pocket_ui::audio::set_disconnect_mute(false);
    player_lower::clear();
    let taken = PLAYER.with(|slot| slot.borrow_mut().take());
    let Some(mut player) = taken else { return };
    player.audio.take();
    if player.quit {
        if !has_context { player.gfx.detach_without_context(); }
    } else if has_context && !player.suspended {
        if let Err(e) = player.automatic() {
            log::error!("stop save: {e}");
        }
    } else if !has_context {
        player.gfx.detach_without_context();
        if !player.suspended {
            // No context to save in: the shelf says the moment wasn't kept instead of showing an older one as the last.
            no_moment_kept();
        }
    }
    retire_player(player);
}

/// The game ends without its moment saved now (no usable GL context for it): the shelf's notice says so on return
/// (`save_trouble::take_moment`), as after a save that failed.
fn no_moment_kept() {
    pocket_ui::save_trouble::report_moment(&pocket_ui::platform::data_dir().join("player-save-error"), false, None);
}

/// Android replaced the player's EGL context under a running game (`PlayerActivity`'s `onSurfaceCreated` came again):
/// called on the GL thread, now current with the replacement context. Nothing of the old context is touched again:
/// the player's and the bridge's GL names stay with the context that is gone (`hw_render::egl_context_replaced`), the
/// session's saves are settled and noted, and only then may `PlayerActivity` report the game ended. The moment saved
/// when the game was suspended is the last one; without one the shelf says the moment wasn't kept.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeContextLost(_: EnvUnowned, _: JObject) {
    pocket_ui::hw_render::egl_context_replaced();
    player_lower::clear();
    let taken = PLAYER.with(|slot| slot.borrow_mut().take());
    let Some(mut player) = taken else { return };
    player.audio.take();
    player.gfx.detach_without_context();
    if !player.suspended && !player.quit {
        no_moment_kept();
    }
    // The context its thread draws with is gone.
    if player.core.watched() { player.core.core.lose_context(); }
    retire_player(player);
}

/// The gamepads now connected (one line each, `android_pads::Device::parse`): who plays which player.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeRoster(mut env: EnvUnowned, _: JObject, roster: JString) {
    let text = env
        .with_env(|env| Ok::<_, jni::errors::Error>(string(env, &roster)))
        .resolve::<LogErrorAndDefault>();
    let devices: Vec<_> = text.lines().filter_map(pocket_ui::android_pads::Device::parse).collect();
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            let notes = p.pads.roster(devices);
            // Each player's rumble on their own controller, as Linux's `players` seats it.
            pocket_ui::rumble::set_targets(p.pads.rumble_targets());
            for note in &notes { log::info!("player pads: {note}"); }
            if let Some(note) = notes.last() { p.message = note.clone(); }
        }
    });
}
/// Input-device removal must release every source and latch before a replacement controller is used.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeControllers(_: EnvUnowned,_:JObject,connected:jboolean,interrupted:jboolean) {
    PLAYER.with(|slot|{if let Some(p)=slot.borrow_mut().as_mut(){
        if interrupted {
            p.buttons=0;p.pulses=0;p.stick_buttons=0;p.triggers=Default::default();p.pads.release_all();p.speed.release_all();p.speed.reset_trigger_suppression();p.menu_pad.clear();p.hat_repeat=Default::default();p.fingers.clear();p.held=Default::default();
            p.core.set_analog([0;4]);p.stylus.clear();p.stylus_finger=None;p.core.set_pointer(None);
            if !p.paused {p.pause(true);}
        }
        p.input_mode(!connected);
        p.core.frontend_current();
    }});
}
/// The device's Vol+ / Vol- in a game (PlayerActivity takes them from Android): one step of the media volume as the quick
/// settings' row makes it (`volume_steps::step_android_with_night`), including seamless sub-floor software gain steps
/// (50% / 25% / 10%) below hardware step 1 for pocket-ui's own player and UI sounds. External standalone Android emulators
/// manage their own mixers. False when Android says nothing about its volume (the key then did nothing).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeVolumeKey(_: EnvUnowned, _: JObject, up: jboolean) -> jboolean {
    let levels = pocket_ui::platform::android::strings("volumeLevels", &[]).ok();
    let Some(now) = levels.as_deref().and_then(pocket_ui::volume_steps::Levels::parse) else { return false };
    let cur_night = PLAYER.with(|slot| slot.borrow().as_ref().map_or(pocket_ui::audio::night_step(), |p| p.night_volume));
    let (next, next_night) = pocket_ui::volume_steps::step_android_with_night(now, cur_night, up);
    // Apply software attenuation BEFORE raising hardware volume from 0 so waking from mute never pops loudly.
    pocket_ui::audio::set_night_step(next_night);
    if next.index != now.index {
        if let Err(e) = pocket_ui::platform::android::strings("setVolumeIndex", &[&next.index.to_string()]) {
            log::warn!("player volume: {e}");
        }
    }
    // The bar shows where Android really stands (it may refuse or limit a step, e.g. the headphones' safe volume).
    let after = pocket_ui::platform::android::strings("volumeLevels", &[]).ok().as_deref().and_then(pocket_ui::volume_steps::Levels::parse).unwrap_or(next);
    let final_night = pocket_ui::volume_steps::reconcile_android_night(after, next_night);
    pocket_ui::audio::set_night_step(final_night);
    if final_night != cur_night {
        let dir = pocket_ui::volume_steps::night_volume_dir(&pocket_ui::platform::data_dir());
        pocket_ui::volume_steps::save_night_step(&dir, final_night);
    }
    let pct = if after.muted { 0 } else { after.percent() };
    let data = if !after.muted && after.index > 0 && final_night > 0 {
        pocket_ui::osd::Data::volume_night(final_night)
    } else {
        pocket_ui::osd::Data::percent("Volume", pct)
    };
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.night_volume = final_night;
            p.level_bar = Some((data, Instant::now() + pocket_ui::osd::SHOW_FOR));
            p.overlay_size = None;
        }
    });
    true
}
/// START or HOME + Vol (PlayerActivity's `VolumeCombo` decides): the brightness, as Linux's combos (`volume_steps::key_moves`),
/// with pocket-ui's level bar. A HOME used for it is no tap: letting it go opens no pause menu. A game from the handheld view
/// hands the level back to the shelf, as Linux's brightness is the device's.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeBrightnessKey(_: EnvUnowned, _: JObject, up: jboolean) -> jboolean {
    let Some((known, from_shelf)) = PLAYER.with(|slot| slot.borrow_mut().as_mut().map(|p| {
        p.speed.combo_used();
        (p.brightness, p.list_menu)
    })) else { return false };
    let now = known.or_else(|| pocket_ui::platform::android::strings("brightnessState", &[]).ok().and_then(|l| l.trim().parse::<u8>().ok())).unwrap_or(50);
    let pct = pocket_ui::volume_steps::brightness_key_step(now, up);
    PLAYER.with(|slot| {
        if let Some(p) = slot.borrow_mut().as_mut() {
            p.brightness = Some(pct);
            p.level_bar = Some((pocket_ui::osd::Data::percent("Brightness", pct), Instant::now() + pocket_ui::osd::SHOW_FOR));
            p.overlay_size = None;
        }
    });
    match pocket_ui::platform::android::strings("setBrightness", &[&pct.to_string(), if from_shelf { "true" } else { "false" }]) {
        Ok(said) if said.is_empty() => {}
        Ok(said) | Err(said) => log::warn!("player brightness: {said}"),
    }
    true
}
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeZoom(_: EnvUnowned,_:JObject,factor:jfloat) {
    PLAYER.with(|slot|{if let Some(p)=slot.borrow_mut().as_mut(){
        // The handhelds' menu has Linux's Zoom page under Options (`open_list_zoom`); a pinch is the Mobile view's.
        if p.paused && !p.list_menu && p.frame.is_some() && matches!(p.menu,Menu::Pause|Menu::Zoom) {
            p.menu=Menu::Zoom;p.zoom.magnify(factor);p.zoom_fingers.clear();p.zoom_distance=None;
        }
    }});
}

/// In front again. `screen_was_off`: it went to the background because the screen went off (the power key): the game goes
/// on as on Linux, without the menu's sound, unless the menu was open (`android_wake`). Home or another app: paused.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeForeground(_: EnvUnowned,_:JObject,screen_was_off:jboolean) -> jboolean {
    PLAYER.with(|slot| {
        let mut player = slot.borrow_mut();
        let Some(p) = player.as_mut() else { return false };
        let suspended = std::mem::replace(&mut p.suspended, false);
        // Back in front: Java gives the new Surface the vote again (`applyFrameRate`), so the panel may switch now; its rate
        // is read often for the next seconds, as after a vote.
        if suspended {
            p.rate_watch_until = Instant::now() + Duration::from_secs(3);
            if let Some(lv) = pocket_ui::platform::android::strings("volumeLevels", &[]).ok()
                .as_deref()
                .and_then(pocket_ui::volume_steps::Levels::parse)
            {
                let reconciled = pocket_ui::volume_steps::reconcile_android_night(lv, p.night_volume);
                if reconciled != p.night_volume {
                    p.night_volume = reconciled;
                    pocket_ui::audio::set_night_step(reconciled);
                    let dir = pocket_ui::volume_steps::night_volume_dir(&p.data);
                    pocket_ui::volume_steps::save_night_step(&dir, reconciled);
                }
            }
        }
        let back = pocket_ui::android_wake::Back { screen_was_off, menu_was_open: p.menu_at_suspend, recovery: p.recovery_required };
        let goes_on = suspended && p.paused && pocket_ui::android_wake::game_goes_on(back);
        if goes_on {
            log::info!("player wake: the game goes on");
            let quiet = std::mem::replace(&mut p.sounds_muted, true);
            p.pause(false);
            p.sounds_muted = quiet;
        } else if suspended {
            log::info!("player back in front: {back:?}, paused {}", p.paused);
        }
        p.core.frontend_current();
        goes_on
    })
}
