//! pocket-core: a small libretro host for software-rendered systems (Game Boy first) and, through
//! OpenGL, hardware-rendered 3D cores (N64, PSP, Dreamcast; see `hw_render`). An empty <rom> ("")
//! starts a core without a game (a console's BIOS menu).
//! Draws the core's frames with OpenGL ES at the largest whole-number scale, syncs to vsync, plays
//! audio with dynamic rate control, and reports frame-time statistics on exit.
//!
//! Usage: pocket-core <core.so> <rom> [--system NAME] [--bench SECONDS] [--rotate N] [--run-ahead N]
//! Quit: hold SELECT + START for one second, close the window, or SIGTERM.
//!
//! Saves, next to RetroArch's in /storage/roms/savestates/<system>/ (see `slots`):
//!   <game>.pstate(.png), .pstate1 … .pstate7   eight slots, written by the menu and HOME + R1
//!   <game>.pstate.auto(.png)                   written on every exit and loaded on start: instant resume
//!                                              (unless the battery save is newer, see `Core::resume`)
//!   <game>.pstate.earlier1 … 6, .started1 … 3  Earlier: one every 5 min of play, and where sessions began
//!                                              (`pocket_ui::timeline`; written on its own thread)
//! Commands, one per line, on /tmp/pocket-core.cmd: save [slot], load [slot], slot <n> (slots count from 1),
//! load earlier<n>|started<n> <time> (Earlier, see `load_earlier`),
//! reload (settings), set <key> <value>, disc next | disc <n> (multi-disc games: the pause menu's Disc row reads what
//! `pocket_ui::disc::FILE` says, see `publish_discs`), cheats (read the game's switched-on
//! cheats again, see `cheats`), hardcore on|off (RetroAchievements' Hardcore switched during the game, `switch_hardcore`), quit <kind> <number>
//! (`core_command::Quit`: what is saved, and whether the game may stay when that isn't confirmed on the card; the answer
//! carries the number, see `exit_receipt` and `App::end_session`; `quit handoff` also puts a line on pocket-ui's pipe once
//! the save is done, see `fast_switch`). `pocket-core --rumble-test` shakes the motor through the path a core's
//! rumble takes (see `rumble`).
//! When a game cannot start, the reason goes to /tmp/pocket-core.error for pocket-ui to show (`notice`).
//! While the game's saves (`.srm`, and `.rtc` for a cartridge clock) don't reach the card, a line shows over the game and
//! /tmp/pocket-core.save-trouble says why, for pocket-ui's pause menu (`pocket_ui::save_trouble`).
//! Hotkeys, fast-forward, rewind, Over the game (the FPS line, sensors, Pixel Path's line; `over_game`), CPU and fan
//! profiles: see `hotkeys`, `extras`, `power`.
//! Run-ahead (the game answers the buttons 1-2 frames sooner): `run_ahead`; `--run-ahead N` overrides the setting.
//! `note <sentence>` shows a line of pocket-ui's over the game for a few seconds (`overlay::Hud::note`).
//! `shot <seq>` writes the last frame, whole, for the pause menu's background (`pocket_ui::preview::SHOT_FILE`).
//! `pixelpath <seq>` writes the pause menu's Pixel Path report (`pocket_ui::pixel_path`, `App::write_pixel_path`); the
//! same report, built twice a second while Over the game is on Pixel Path, is the strip beside the picture
//! (`pocket_ui::pixel_live`).
//! `pocket-core --restore-system` undoes CPU/fan changes a crashed run left behind (and pocket-ui's fan outside games, and
//! a PortMaster port's performance, `port_perf`).
//! pause / resume (pause menu: the core stops, sound goes quiet, the last frame stays);
//! sleep / wake (pocket-ui's sleep, `src/sleep.rs`: like pause, but kept apart from it, so waking up
//! behind an open pause menu leaves the game paused; `wake` also lowers PipeWire's quantum again,
//! which ROCKNIX's wake hook resets); `autosave` (writes the auto-resume state and the battery save
//! now, before the system suspends or powers off); and
//! `preview <w> <h> [<seq>]` (renders the last frame with the current settings into
//! `pocket_ui::preview::FILE`, see `src/preview.rs`). `opt <core option key> <value>` and
//! `ctl <button|stick_dpad|dpad_stick|hold_toggle> <value>` come from the Emulator and Controls pages, which read
//! /storage/.config/pocket-ui/core-options/<system>.json; this process rewrites it whenever the
//! core's options, their visibility or the button layout change.
//!
//! A handheld's display switching on or off (`lcd_on`): `pocket-core --lcd-demo <panel> <screen.png> <out-dir> [on|off]`.
//! Frame art on the desktop: `pocket-core --frame-demo <system> <game.png> <out.png> [scaling] [frame]
//! [colour|cabinet]` draws a built-in frame around a game picture (no effects; Ambient is GPU only), `--export-frame <system> <w> <h> <dir>`
//! writes it as a frame pack (a template for frame designers, see docs/FRAMES.md).

use pocket_ui::save_trouble::STILL_STARTING;
use pocket_ui::core_command::{Command as CoreCommand, Load as CoreLoad, Order, Quit};
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glutin::config::ConfigTemplateBuilder;
use glutin::context::{NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use pocket_ui::audio::Audio;
use pocket_ui::controls::{self, Mapping, StickPad};
use pocket_ui::core_options::{self, CoreOptionsFile};
use pocket_ui::exit_receipt::{self, Again};
use pocket_ui::extras::Extras;
use pocket_ui::hostsys;
use pocket_ui::hotkeys::Action;
use pocket_ui::hw_render::{self, HwContext};
use pocket_ui::rewind_pace::{frame_ms, Load};
use pocket_ui::rewind_recorder::{frame_hash, Back, Played};
use pocket_ui::resume_gate::MomentSaved;
use pocket_ui::libretro::{joypad, Core, Frame, Resume, AV_ALL, AV_VIDEO};
use pocket_ui::options::GameSettings;
use pocket_ui::overlay::{Hud, Overlay};
use pocket_ui::players::{self, Inputs};
use pocket_ui::power::Power;
use pocket_ui::slots;
use pocket_ui::video::{Renderer, VideoSettings};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Fullscreen, Window, WindowId};

/// The Brick: the cores' `eglGetProcAddress`. The vendor's EGL 1.4 returns NULL for core GLES 3 functions, and PPSSPP's GLES 3
/// loader (`gl3stubInit`) asks it by name for all of them: its first `glGetStringi` jumped to address 0 (SIGSEGV, every PSP
/// game, 20.11.2026). Exported from this program (build.rs), it comes before libEGL's for every core pocket-core loads.
#[cfg(feature = "brick")]
#[no_mangle]
pub unsafe extern "C" fn eglGetProcAddress(name: *const std::ffi::c_char) -> *const std::ffi::c_void {
    pocket_ui::brick_gles::get_proc_address(name)
}

/// The Brick: the cores' `glTexStorage2D` (`brick_gles::tex_storage_2d`: GLideN64's new pictures start black).
#[cfg(feature = "brick")]
#[no_mangle]
pub unsafe extern "C" fn glTexStorage2D(target: u32, levels: i32, internal: u32, width: i32, height: i32) {
    pocket_ui::brick_gles::tex_storage_2d(target, levels, internal, width, height)
}

/// pocket-ui's data directory: the pause menu writes the per-console/per-game settings here.
const DATA_DIR: &str = "/storage/.config/pocket-ui";

/// `POCKETUI_DATA` moves it (tests on the device use a scratch directory).
fn data_dir() -> PathBuf {
    PathBuf::from(std::env::var("POCKETUI_DATA").unwrap_or_else(|_| DATA_DIR.into()))
}

/// Loads the persisted night volume step, clearing it on H700 built-in speaker playback where sub-floor steps are
/// disallowed (`volume_steps::allow_subfloor_night_steps`).
fn load_reconciled_night_step(data: &Path) -> u8 {
    let dir = pocket_ui::volume_steps::night_volume_dir(data);
    let saved = pocket_ui::volume_steps::load_night_step(&dir);
    if saved > 0 && pocket_ui::device::current().model.is_some_and(pocket_ui::device::Model::is_h700) {
        pocket_ui::volume_steps::reconcile_night_volume(
            &dir,
            pocket_ui::device::current().model,
            pocket_ui::audio_route::current_route_kind(),
        )
    } else {
        saved
    }
}

/// Where frame packs and bezel sets are read from: the data folder's `frames`, then `frames` beside the games' `bios`.
fn frame_dirs() -> Vec<PathBuf> {
    pocket_ui::bezel::frame_dirs(&data_dir(), &hostsys::bios_dir())
}

static TERMINATE: AtomicBool = AtomicBool::new(false);
static PROGRESS: std::sync::LazyLock<Arc<pocket_ui::exit_guard::Progress>> = std::sync::LazyLock::new(pocket_ui::exit_guard::Progress::new);

/// The stall guard's way to this session's Continue, from the start of the game on.
static RESCUE: std::sync::Mutex<Option<pocket_ui::moments::Rescue>> = std::sync::Mutex::new(None);

fn spawn_progress_watchdog(limits: pocket_ui::exit_guard::Limits) {
    PROGRESS.watch(limits, Duration::from_millis(100), &TERMINATE, || {
        // Recovery itself must be bounded, even if the log pipe or the card is blocked. The existing Auto/taken
        // files stay untouched: a stalled frame, load or teardown cannot manufacture a new quit moment.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(1));
            unsafe { libc::_exit(0) };
        });
        // A successfully loaded crash retry normally retires from Continue. If this process itself stalls,
        // make that known-good source available again. Never replace an Auto, a slot or a newer taken state.
        if let Some(rescue) = RESCUE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            rescue.offer_again();
        }
        pocket_ui::fast_switch::saving(false);
        let _ = std::fs::write(error_file(), pocket_ui::i18n::tr("The game stopped responding. Your previous saved moment is kept."));
        eprintln!("stall guard: game stopped responding; previous saved moment kept");
        unsafe { libc::_exit(0) };
    });
}

/// How long the exit save may wait for the core to hand over its state (`retro_serialize_size`/`retro_serialize`). PPSSPP
/// (its emulation thread) can wait forever for a frame nobody runs any more; a core that is merely slow needs up to ~12 s
/// for 50 MB states (Odin 2 Mini, Dreamcast and PSP). pocket-ui lets an exit save run for 120 s (`quit::SAVE_LIMIT`) before it would kill the game.
const CORE_STATE_LIMIT: Duration = Duration::from_secs(20);
/// The exit save's calls into the core, timed (`pocket_ui::exit_guard`).
static CORE_CALLS: std::sync::LazyLock<Arc<pocket_ui::exit_guard::CoreCalls>> = std::sync::LazyLock::new(pocket_ui::exit_guard::CoreCalls::new);

/// During the exit save: ends the process if the core doesn't answer within `limit`, instead of leaving the game
/// unquittable. The battery save is on the card by then. The newest moment this session itself wrote (a slot, Before load,
/// an Earlier state) becomes the one the next start resumes from (`moments::Rescue::promote`); without one the state the
/// session started from is tried once more.
///
/// `boot`: how far the core itself is. A moment of a core that never said it runs is never made the Continue here.
fn spawn_exit_watchdog(limit: Duration, rescue: pocket_ui::moments::Rescue, boot: pocket_ui::resume_gate::CoreBoot, token: NonZeroU64) {
    CORE_CALLS.watch(limit, Duration::from_millis(500), move |taken| {
        let kept = rescue.promote(&boot);
        println!(
            "exit save: the core did not hand over its state within {} s; no new quit state; fallback: {}",
            taken.as_secs(),
            kept.map_or("no promoted state (existing resume rules apply)".to_string(), |p| p.display().to_string())
        );
        pocket_ui::fast_switch::saving(false);
        // No new moment: pocket-ui's power off must not take this end for a confirmed save (`exit_receipt`).
        exit_receipt::write_exit(&exit_receipt::file(), &exit_receipt::Receipt { pgid: exit_receipt::own_pgid(), verdict: exit_receipt::Verdict::Failed(None), alive: false }, token);
        // Not `exit`: the core's destructors would wait for the same thing.
        unsafe { libc::_exit(0) };
    });
}

extern "C" fn on_sigterm(_: libc::c_int) {
    TERMINATE.store(true, Ordering::SeqCst);
}

/// The screenshot thread and its answers (`App::screenshot`).
struct Shots {
    saver: pocket_ui::screenshot::Saver,
    done: std::sync::mpsc::Receiver<pocket_ui::screenshot::Outcome>,
}

struct Gfx {
    surface: Surface<WindowSurface>,
    /// Last `(width, height)` passed to `surface.resize` so unchanged frames skip redundant EGL resize calls.
    surface_size: (u32, u32),
    context: PossiblyCurrentContext,
    video: Renderer,
    /// None when its shaders don't compile: the game still runs, without messages.
    overlay: Option<Overlay>,
    /// The core's own GL context and framebuffer, for hardware-rendered cores (`hw_render.rs`).
    hw: Option<HwContext>,
}

struct Stats {
    /// Emulated frames, which differ from the screen's while fast-forwarding or rewinding.
    emulated: u64,
    started: Instant,
    last_swap: Option<Instant>,
    intervals: Vec<f32>,
    run_ms: Vec<f32>,
    /// Bench runs only: time to draw a frame (picture, screen frame, HUD) until the GPU is done.
    draw_ms: Vec<f32>,
    /// Bench runs only: Pixel Path's strip, building its report and grading it (twice a second while it shows).
    strip_us: Vec<f32>,
}

impl Stats {
    fn report(&self, audio: Option<&Audio>) {
        let mut v = self.intervals.clone();
        if v.is_empty() {
            return;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        let p99 = v[(v.len() * 99 / 100).min(v.len() - 1)];
        let late = v.iter().filter(|x| **x > 25.0).count();
        let run = self.run_ms.iter().sum::<f32>() / self.run_ms.len().max(1) as f32;
        let run_max = self.run_ms.iter().cloned().fold(0.0, f32::max);
        let underruns = audio.map_or(0, |a| *a.underruns.lock().unwrap());
        if let Some(a) = audio {
            println!("audio latency ({}): server {:.0} ms + queue {:.0} ms", a.backend, a.server_ms(), a.buffered_ms());
        }
        println!("emulated {} frames = {:.1} per second of play", self.emulated, self.emulated as f32 / self.started.elapsed().as_secs_f32());
        println!(
            "frames {}  fps {:.2}  frame {:.2} ms ± {:.2}  p99 {:.2} ms  max {:.2} ms  late(>25ms) {}  core {:.2} ms/frame (max {:.1})  audio underruns {}  over {:.0} s",
            v.len(),
            1000.0 / mean,
            mean,
            sd,
            p99,
            v[v.len() - 1],
            late,
            run,
            run_max,
            underruns,
            self.started.elapsed().as_secs_f32()
        );
        if !self.draw_ms.is_empty() {
            let mut d = self.draw_ms.clone();
            d.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mean = d.iter().sum::<f32>() / d.len() as f32;
            println!("draw {:.2} ms/frame  median {:.2}  p99 {:.2} ms (until the GPU finished)", mean, d[d.len() / 2], d[(d.len() * 99 / 100).min(d.len() - 1)]);
        }
        if !self.strip_us.is_empty() {
            let s = &self.strip_us;
            println!("pixel path strip: {} updates, {:.0} µs each (max {:.0} µs)", s.len(), s.iter().sum::<f32>() / s.len() as f32, s.iter().cloned().fold(0.0, f32::max));
        }
    }
}

/// A successful battery flush and a successfully written moment are separate outcomes, and neither `Kept` nor `Untouched` is
/// a save of now.
#[derive(Clone, Copy, Debug)]
struct AutoSaveOutcome {
    moment: MomentSaved,
    battery: Option<pocket_ui::save_trouble::Trouble>,
}

impl AutoSaveOutcome {
    /// Everything there was to save is on the card, read back. A core without states has only its battery save.
    fn saved(self) -> bool { matches!(self.moment, MomentSaved::Written | MomentSaved::Unavailable) && self.battery.is_none() }

    /// Nothing failed: nothing to tell the player.
    fn quiet(self) -> bool { self.moment != MomentSaved::Failed && self.battery.is_none() }
}

/// The running core's id (`core_options::core_id` of the library pocket-core was started with: "armgba", "gpsp").
fn running_core_id() -> String {
    std::env::args().nth(1).map(|p| core_options::core_id(Path::new(&p))).unwrap_or_default()
}

// Child regressions isolate their notices from any running host test. Normal runtime names stay unchanged.
fn save_runtime_file(path: &str) -> PathBuf {
    #[cfg(test)]
    if let Some(root) = std::env::var_os("POCKET_SAVE_SAFETY_CHILD") {
        return PathBuf::from(root).join(Path::new(path).file_name().unwrap());
    }
    PathBuf::from(path)
}

struct App {
    status: pocket_ui::core_status::Publisher,
    core: Core,
    window: Option<Window>,
    gfx: Option<Gfx>, soft: Option<pocket_ui::soft_screen::SoftScreen>, #[cfg(feature = "brick")] brick_gles: Option<pocket_ui::brick_gles::BrickGles>, #[cfg(feature = "brick")] brick_picture: BrickPicture,
    audio: Option<Audio>,
    /// `Audio::open` running on its thread until `resumed` takes the result (instant start).
    audio_opening: Option<std::thread::JoinHandle<Option<Audio>>>,
    /// When the frame around the picture was first on screen with the game (at the first frame, or a frame or two
    /// later when it was still being prepared, `Renderer::set_frame_async`); it fades in from then (`Overlay::draw_veil`).
    shown_at: Option<Instant>,
    /// Whether the last presented software picture had no overlay.
    quiet_picture: bool,
    /// Every player's buttons and sticks, numbered like the RetroPad (couch co-op: `players::Inputs`; player 1 is
    /// the Pocket unless the pause menu's Players page chose otherwise).
    input: Arc<Inputs>,
    /// The finger on the touch screen, read by its own thread (`touch`); the core gets it as a pointer.
    touch: Arc<pocket_ui::touch::Shared>,
    /// Which console button each Mini V2 button presses, and the left stick as D-pad (pause menu: Controls).
    mapping: Mapping,
    /// Per player.
    stick_pad: [StickPad; players::MAX],
    exit_since: Option<Instant>,
    stats: Stats,
    frames: u64,
    bench: Option<Duration>,
    /// Display refresh period, as the display reports it.
    period: Duration,
    /// The frame pacing, Android's too (`core_pacing`): core frames per refresh, the audio skew, and when the next
    /// refresh is due (vsync alone lets some frames through early on this sway, and with the screen off nothing is
    /// swapped).
    pacer: pocket_ui::core_pacing::Pacer,
    /// Measured real panel refresh rate for `per-refresh` audio sync (never fed back into `pacer`/`limit`).
    refresh_tracker: pocket_ui::core_pacing::RefreshTracker,
    /// The `player pacing:` line every ten seconds: repeated, doubled and missed pictures, the core's time per frame.
    pacing: pocket_ui::core_pacing::Stats,
    pacing_at: Instant,
    /// Last frame the core produced, for save previews.
    last_frame: Option<Frame>,
    /// A hardware-rendered core has presented a frame (`last_frame` stays empty then).
    rendered: bool,
    /// The album's camera (`pocket_ui::album`): compares each battery save the game writes; None with Photos of big
    /// moments off.
    album: Option<pocket_ui::album::Camera>,
    /// While the camera reads this game: a copy of the picture every 2 s, the last few, so a moment's photo shows the game
    /// from before its save menu opened.
    album_ring: std::collections::VecDeque<(Instant, Kept)>,
    /// Settings → Screen & sound → Photos of big moments → Also in play, read at the start (`album::moment_in_play`): Off by default.
    album_moment: bool,
    /// `/storage/roms/savestates/<system>/<game>`, the start of every state file (see `slots`), isolated per patch.
    states: PathBuf,
    /// Active soft-patch files applied to this session (empty for unpatched original).
    active_patches: Vec<PathBuf>,
    commands: std::sync::mpsc::Receiver<String>,
    /// Picture settings (pause menu), and the console/ROM they are read for.
    video: VideoSettings,
    video_src: (String, PathBuf),
    /// Player-friendly summary of the active per-game profile (`game_profiles`), written into `CoreOptionsFile`.
    profile_summary: Option<String>,
    /// The pause menu is open: the core doesn't run and nothing is drawn (pocket-ui covers us).
    paused: bool,
    /// pocket-ui's sleep (screen off, or the system suspended): the core doesn't run either.
    sleeping: bool,
    /// pocket-ui's "screen off" (the power button set to Screen off): the game and its sound go on, nothing is drawn
    /// (the time per frame is `limit`'s), and no button reaches the game until "wake" (then the ones still held only
    /// once they were let go).
    dark: bool,
    /// Cozy's launch animation still plays over pocket-ui's shelf: nothing is drawn, so the window stays unmapped
    /// until it is over (`startup::held`), a button cuts it short. The game itself runs, silently.
    hold: bool,
    /// The hold is "Where was I?"'s (`startup::HOLD_STILL`): the game doesn't run until it is over, once its moment is
    /// loaded (a 3D core's moment waits for its first frames, `resume_in`, which run as in any hold).
    hold_still: bool,
    /// The hold keeps the game still until its deadline, no button awaited (`startup::HOLD_PAUSE`): A on the Cabinet's
    /// playing TV, the game goes on from the frame the TV stopped at once its picture has grown (`showcase`).
    hold_pause: bool,
    /// The sound coming up softly after that hand-over (`showcase::FadeIn`; nothing for any other start).
    fade_in: pocket_ui::showcase::FadeIn,
    /// The buttons down when the hold was last looked at (`startup::new_press`).
    hold_down: Option<[u16; players::MAX]>,
    /// The old-TV power-on over the game's first 300 ms (`crt_on`): wanted by pocket-ui (Cozy, Motion Full) and not yet
    /// cut short by a button; `crt_started` once its hook was written.
    crt_on: bool,
    crt_started: bool,
    /// An old TV or a handheld's display (`crt_on::screen`).
    crt_screen: pocket_ui::crt_on::Screen,
    /// A start that runs the console's boot screen with a switch-on: the switch-on waits for the boot screen's first light
    /// (`boot_screen::Wait`); None once it has it, and for every other start.
    boot_wait: Option<pocket_ui::boot_screen::Wait>,
    boot_wait_buf: Vec<u8>,
    /// Woken from sleep and running: the next frame swapped is the first after the wake (`core-frame wake` in the
    /// trace, for `latency.py measure --wake`).
    woke_frame: bool,
    /// The start had a word about a second card's save (`card_save`): the first game's line about HOME waits for the next one.
    card_said: bool,
    /// Buttons held when the game resumed (the one that closed the menu); hidden from the core until
    /// released. Per player.
    held_mask: [u16; players::MAX],
    ds_pad: [pocket_ui::ds_pad::Pad; players::MAX],
    /// Controls → Hold to toggle: the chosen button stays down between two presses, per player.
    toggled: [controls::HoldToggle; players::MAX],
    /// Size of the last frame drawn in play, the size previews are rendered at.
    view: (u32, u32),
    /// A command that arrived while waiting during the pause.
    early: Option<String>,
    /// Fast-forward, rewind, hotkeys, CPU and fan profile.
    ex: Extras,
    hud: Hud,
    /// The save slot (0-based) for the menu's Save/Load and the hotkeys.
    slot: usize,
    /// Samples of one frame, to keep the audio queue fed while sound is muted.
    nominal_samples: usize,
    /// Loudest sample the core produced, to tell silence from sound in test runs.
    audio_peak: u16,
    /// `--rotate N`: turn the picture N quarter turns as if the core had asked for them (SET_ROTATION), whatever it
    /// says. The core's aspect is then taken as the turned picture's; Options → Picture → Screen orientation turns any
    /// game in its own shape.
    rotate_override: Option<u32>,
    /// Test input (POCKET_CORE_TEST=1): buttons pressed by "press" commands and when they are let go.
    inject_release: Vec<(u16, Instant)>,
    /// Frames to run before loading the auto-resume state (3D cores need their GL context first).
    resume_in: Option<u32>,
    /// The start's moment hasn't been decided yet, for a core that says itself when it can have it (`Core::boot_turn`).
    moment_due: bool,
    /// The game ends for a new start of it, without a save: this instance of the core can't go on and can't be reset.
    fresh: Option<Again>,
    /// The last order answered with "the game stays": asked again with the same number, it gets the same answer.
    stayed: Option<(NonZeroU64, exit_receipt::Verdict)>,
    /// RetroAchievements for this game, when an account is signed in (`pocket_ui::achievements`).
    cheevos: Option<pocket_ui::achievements::session::Session>,
    /// RetroAchievements' Hardcore for this game (`pocket_ui::achievements::hardcore`): chosen, and the session runs. Its
    /// rules hold while [`App::hardcore`] says so: no state loads or saves, rewind or cheats (fast-forward stays, as in
    /// RetroArch: RetroAchievements forbids slowing the game down, not speeding it up).
    hardcore: bool,
    /// A pause asked for in Hardcore before the game had run long enough since the last one (`Session::can_pause`): it
    /// comes once the game has.
    pause_wait: bool,
    /// The unlock sound over the game's sound, and how loud (0: UI sounds are off).
    chime: pocket_ui::achievements::chime::Player,
    chime_gain: f32,
    /// Screenshots (HOME + A, `pocket_ui::screenshot`): the thread that encodes and writes them, started at the first
    /// one, and what it reported back. The emulation thread only copies the frame and hands it over.
    shots: Option<Shots>,
    /// Slot saves on their way to the card (`save_slot`, `pocket_ui::state_writer`).
    state_writer: pocket_ui::state_writer::StateWriter,
    /// Slot files whose newest save failed, with their slot, until a later save of that slot gets through or a Load was
    /// refused once for it (`load_state_file`): the failure outlives the frame that showed its toast.
    slot_failed: Vec<(PathBuf, usize)>,
    /// "Before load" of the last Load, kept here until the writer thread has it on the card (`keep_before_load`), and
    /// still when that write failed: Load → Before load reads it from here. It lives only for the session, as its file
    /// does (cleared at the start and at Quit).
    undo_mem: Option<Vec<u8>>,
    /// The last `load_state_file` loaded, with what ran before kept as "Before load": HOME + L1 then says the way back.
    loaded_with_undo: bool,
    /// Pixel Path: the FPS counter's last half-seconds of play (one push every 0.5 s, `pixel_path::Window`).
    pixel_window: pocket_ui::pixel_path::Window,
    /// Over the game on Pixel Path (`pixel_live`): what the strip remembers between updates (its alerts).
    pixel_live: pocket_ui::pixel_live::Live,
    /// The discs last written for the pause menu's Disc row (`publish_discs`).
    discs: Option<pocket_ui::disc::Discs>,
    /// Earlier (`pocket_ui::timeline`): play time, the cost guard, and the thread that writes its states.
    timeline: pocket_ui::timeline::Timeline,
    /// When the pause menu opened: a state Earlier left for a pause is taken a second into it (`timeline_quiet`).
    paused_at: Option<Instant>,
    /// Continue's freeze guard (`pocket_ui::freeze_guard`): a picture that stands still while buttons get no answer.
    freeze: pocket_ui::freeze_guard::Watch,
    /// The only way to this game's Continue (`pocket_ui::moments`), opened before the core loaded.
    session: pocket_ui::moments::Session,
    /// Set by the background audio route watcher when headphones/Bluetooth disconnect during play.
    headphones_disconnected: Arc<AtomicBool>,
    /// Live watcher for wired jack and Bluetooth/USB headphone disconnects while this game runs.
    _disconnect_watch: Option<pocket_ui::audio_route::DisconnectWatch>,
    /// Safe LCD panel refresh-rate matching session on BaseOS H700 (restores stock rate on exit/drop).
    #[cfg(feature = "brick")]
    panel_refresh: Option<pocket_ui::baseos::PanelRefresh>,
}

impl App {
    /// Sets up the window and the GL context. When that fails the reason goes to ERROR_FILE for pocket-ui
    /// to show (`fail`), instead of an abort that leaves nothing behind (K5).
    fn create_gfx(&mut self, el: &ActiveEventLoop) {
        if let Err(e) = self.try_create_gfx(el) {
            let msg = format!("The graphics couldn't start: {e}");
            if self.core.watched() { fail_at_once(&msg) } else { fail(&msg) }
        }
    }

    fn try_create_gfx(&mut self, el: &ActiveEventLoop) -> Result<(), String> { #[cfg(feature = "brick")] if std::env::var_os("POCKET_CORE_SOFTWARE").is_some() { self.soft = Some(pocket_ui::soft_screen::SoftScreen::new(el)?); if hw_render::requested().is_some() { let g = self.core.av.geometry; self.brick_gles = Some(pocket_ui::brick_gles::BrickGles::new((g.max_width, g.max_height), self.core.first_context().ok_or("the graphics have started already")?)?); } return Ok(()); }
        // No GPU driver (the RG556 today) or forced software rendering: CPU copy into a wl_shm window, without EGL.
        // Confirmed missing render node takes precedence over POCKET_CORE_SOFTWARE so retry suppression still holds.
        #[cfg(not(feature = "brick"))]
        {
            let no_gpu = pocket_ui::soft_screen::no_gpu_driver();
            let forced = pocket_ui::soft_screen::forced_by_env();
            if no_gpu || forced {
                if hw_render::requested().is_some() {
                    if no_gpu {
                        return Err(pocket_ui::fallback::NO_GPU.into());
                    }
                    return Err("software rendering (POCKET_CORE_SOFTWARE) cannot run a 3D core".into());
                }
                println!("gfx: CPU copy ({})", if no_gpu { "no GPU render node" } else { "POCKET_CORE_SOFTWARE" });
                self.soft = Some(pocket_ui::soft_screen::SoftScreen::new(el)?);
                return Ok(());
            }
        }
        pocket_ui::startup::mark("gfx begin");
        let attrs = Window::default_attributes().with_title("pocket-core").with_fullscreen(Some(Fullscreen::Borderless(None)));
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs.with_name("pocket-core", "pocket-core")
        };
        let template = ConfigTemplateBuilder::new().with_alpha_size(0);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, template, |mut configs| {
                let config = configs.next().unwrap_or_else(|| fail("The graphics couldn't start: no EGL configuration."));
                pocket_ui::startup::mark("gfx display/EGL");
                config
            })
            .map_err(|e| format!("display: {e}"))?;
        pocket_ui::startup::mark("gfx window");
        let window = window.ok_or("no window")?;
        let handle = window.window_handle().ok().map(|h| h.as_raw());
        let display = config.display();
        let ctx_attrs = hw_render::main_context_attributes(handle);
        let not_current = unsafe { display.create_context(&config, &ctx_attrs).map_err(|e| format!("GLES 3 context: {e}"))? };
        pocket_ui::startup::mark("gfx context");
        let surface_attrs = window.build_surface_attributes(Default::default()).map_err(|e| format!("surface attributes: {e}"))?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attrs).map_err(|e| format!("window surface: {e}"))? };
        pocket_ui::startup::mark("gfx surface");
        let context = not_current.make_current(&surface).map_err(|e| format!("make current: {e}"))?;
        surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::new(1).unwrap())).ok();
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let invalidator = pocket_ui::gl_util::FramebufferInvalidator::probe(&gl, |s| {
            let p = display.get_proc_address(s);
            if p.is_null() { pocket_ui::gl_util::resolve_egl_proc(s) } else { p }
        });

        pocket_ui::startup::mark("gfx current/GL");
        let mut video = Renderer::new_with_invalidator(gl, invalidator).map_err(|e| format!("video shaders: {e}"))?;
        pocket_ui::startup::mark("gfx renderer");
        video.set_frame_source(&self.video_src.0, &frame_dirs());
        // The screen frame doesn't hold up the first frame: read from the cache or drawn on a thread, it fades in when
        // it is there (perf/bezel-cache, docs/FRAMES.md "Cache"). Off again once it has faded in (`draw`).
        video.set_frame_async(true);
        let overlay = Overlay::new(video.gl()).map_err(|e| eprintln!("overlay shaders: {e}")).ok();
        pocket_ui::startup::mark("gfx overlay");
        // A 3D core gets its context now that ours exists; from here on the core's is current
        // except while we draw (and render previews).
        let hw = match hw_render::requested() {
            Some(_) => {
                let g = self.core.av.geometry;
                if pocket_ui::startup::n64_start_pending() { pocket_ui::startup::mark("hardware context setup"); }
                Some(HwContext::new(&display, &config, &context, &surface, handle, (g.max_width, g.max_height), self.core.first_context().ok_or("the graphics have started already")?)?)
            }
            None => None,
        };
        let init_size = window.inner_size();
        self.gfx = Some(Gfx { surface, surface_size: (init_size.width.max(1), init_size.height.max(1)), context, video, overlay, hw });
        self.window = Some(window);
        Ok(())
    }

    /// The aspect ratio the picture is drawn at: the core's, or the system's own (`hostsys::display_aspect`),
    /// with the handheld profile's 8:7 fallback when the core exposes no aspect option of its own.
    fn display_aspect(core: &Core, system: &str) -> f32 {
        let g = core.av.geometry;
        let base = hostsys::display_aspect(system, g.base_width, g.base_height, g.aspect_ratio);
        pocket_ui::handheld_profile::current().display_aspect(system, base, core.has_aspect_option(), core.has_saved_aspect_option())
    }

    /// After a picture went out, on either way of drawing (`DrawPath`): the moment the game's picture was first shown (the
    /// old-TV or display switch-on and the frame's fade-in count from it; a boot screen's start waits for its first light,
    /// `boot_screen::Wait`), the first frame's line and the very first game's note, the wake and trace marks. One place for
    /// both: the Brick's software picture returned from `draw` before the GL path's lines, so none of it happened there and
    /// its switch-on never began (test060.1: the console scene, then the game with no TV coming on).
    fn picture_out(&mut self, path: DrawPath) {
        if self.shown_at.is_none() {
            let ready = match path {
                DrawPath::Gl { ready } => ready,
                DrawPath::Soft => match (self.last_frame.as_ref(), self.boot_wait.as_mut()) {
                    (None, _) => self.brick_on_gpu(),
                    (Some(frame), Some(wait)) => {
                        wait.see(frame_lit(frame), Instant::now());
                        true
                    }
                    (Some(_), None) => true,
                },
            };
            if ready && self.boot_wait.as_ref().is_none_or(|w| w.ready()) {
                self.shown_at = Some(Instant::now());
                self.boot_wait = None;
            }
        }
        if let Some(started) = STARTED.get().filter(|_| !FIRST_SWAP.swap(true, Ordering::Relaxed)) {
            pocket_ui::startup::mark("first frame");
            let launch = pocket_ui::startup::since_launch_ms().map_or(String::new(), |ms| format!(", {ms:.0} ms after the game was started in pocket-ui"));
            println!("first frame after {:?}{launch} ({} ms)", started.elapsed(), pocket_ui::startup::report(*started));
            // The very first game on this card: the one thing nothing else says, how to get out.
            if !self.card_said && pocket_ui::first_game::tell_once(&data_dir()) {
                self.hud.note(pocket_ui::first_game::NOTE);
            }
        }
        // Instant on: the first frame after a wake is out (`latency.py measure --wake`).
        if std::mem::take(&mut self.woke_frame) {
            pocket_ui::mark!("core-frame", "wake");
        }
        // Speed guard (scripts/latency.sh): the game's first frame is out. Off unless POCKETUI_TRACE is set.
        if pocket_ui::trace::on() {
            static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
            if FIRST.swap(false, std::sync::atomic::Ordering::Relaxed) {
                pocket_ui::mark!("core-frame", "first");
            }
        }
    }

    /// Where the switch-on stands for the picture being drawn, on either way of drawing: how long since the game's picture
    /// was first shown and on what screen, its hook and its sound at its start. None: not wanted, cut short, or no picture
    /// shown yet (the GL path keeps it dark then).
    fn switch_on_at(&mut self) -> Option<(Duration, pocket_ui::crt_on::Screen)> {
        let t = self.shown_at.filter(|_| self.crt_on && self.bench.is_none())?;
        if !self.crt_started {
            self.crt_started = true;
            pocket_ui::crt_on::start();
            // Its sound, a thunk and a faint whine, into the game's own: the chime, at the UI sounds' volume.
            // A handheld's display switching on has no tube to thunk.
            let rate = self.core.av.timing.sample_rate;
            if self.chime_gain > 0.0 && rate > 0.0 && !pocket_ui::crt_on::silent() && self.crt_screen == pocket_ui::crt_on::Screen::Tv {
                self.chime.start_samples(pocket_ui::crt_on::sound(rate as u32), self.chime_gain);
            }
        }
        Some((t.elapsed(), self.crt_screen))
    }

    /// Aspect ratio, scaling mode, core SET_ROTATION and user orientation for non-Brick software rendering and captures.
    #[cfg(not(feature = "brick"))]
    fn soft_geometry(&self) -> (f32, pocket_ui::video::Placing, u32, u32) {
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let core_rot = self.rotate_override.unwrap_or_else(|| self.core.rotation());
        (aspect, self.video.placing(&self.video_src.0), core_rot, self.video.orientation.turns())
    }

    /// Software placement rectangle and combined quarter turns for `frame` on a `view`-sized screen (non-Brick CPU path).
    #[cfg(not(feature = "brick"))]
    fn soft_placement(&self, frame: &Frame, view: (u32, u32)) -> ((u32, u32, u32, u32), u32) {
        let (aspect, scaling, core_rot, user_rot) = self.soft_geometry();
        let rect = pocket_ui::soft_screen::placement_for((frame.width, frame.height), view, aspect, scaling, core_rot, user_rot);
        (rect, (core_rot + user_rot) & 3)
    }

    /// Software pictures get the old-TV/LCD switch-on too (`SoftScreen::set_crt`, the GL path's quads filled in
    /// software), with its hook and its sound as there.
    fn soft_crt(&mut self) {
        if self.crt_on && self.bench.is_none() && self.shown_at.is_none() {
            if let Some(soft) = self.soft.as_mut() {
                soft.set_crt_dark();
            }
            return;
        }
        let at = self.switch_on_at();
        let Some(soft) = self.soft.as_mut() else { return };
        if !soft.set_crt(at) && at.is_some() {
            self.crt_on = false;
        }
    }

    fn draw(&mut self) {
        self.quiet_picture = self.hud.quiet();
        #[cfg(feature = "brick")] self.sync_brick_direct();
        #[cfg(feature = "brick")] if self.brick_gles.as_ref().is_some_and(|h| h.direct()) { self.brick_direct_show(); return; }
        // The bridge has the picture already (`BrickGles::on_gpu`): its settings and what is over it still go out from here.
        #[cfg(feature = "brick")]
        if self.soft.is_some() && self.brick_on_gpu() {
            self.sync_brick_picture();
            self.picture_out(DrawPath::Soft);
            self.sync_brick_hud();
            return;
        }
        if self.soft.is_some() && self.last_frame.is_some() {
            #[cfg(feature = "brick")]
            {
                // Preserve Brick's original switch-on timing (`picture_out` sets `shown_at` before `soft_crt`).
                self.sync_brick_picture();
                self.picture_out(DrawPath::Soft);
                self.soft_crt();
                let over = (!self.brick_picture.on).then(|| self.hud.texts());
                let shown = {
                    let soft = self.soft.as_mut().unwrap();
                    let frame = self.last_frame.as_ref().unwrap();
                    soft.set_look(&self.hud.look);
                    soft.show(frame, over.as_ref())
                };
                if let Some(view) = shown {
                    self.view = view;
                    pocket_ui::fast_switch::first_frame();
                }
                self.sync_brick_hud();
                return;
            }
            #[cfg(not(feature = "brick"))]
            {
                self.soft_crt();
                let (aspect, scaling, core_rot, user_rot) = self.soft_geometry();
                let over = self.hud.texts();
                let shown = {
                    let soft = self.soft.as_mut().unwrap();
                    let frame = self.last_frame.as_ref().unwrap();
                    soft.set_look(&self.hud.look);
                    soft.set_geometry(aspect, scaling, core_rot, user_rot);
                    soft.show(frame, Some(&over))
                };
                if let Some(view) = shown {
                    self.view = view;
                    self.picture_out(DrawPath::Soft);
                    pocket_ui::fast_switch::first_frame();
                }
                return;
            }
        }
        let switch = self.switch_on_at();
        let (Some(window), Some(gfx)) = (&self.window, &mut self.gfx) else { return };
        let size = window.inner_size();
        let (w, h) = (size.width.max(1), size.height.max(1));
        self.view = (w, h);
        if gfx.surface_size != (w, h) {
            gfx.surface.resize(&gfx.context, NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap());
            gfx.surface_size = (w, h);
        }
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        gfx.video.set_rotation(self.rotate_override.unwrap_or_else(|| self.core.rotation()));
        let t0 = Instant::now();
        // The old-TV power-on opens the picture out of its line, squeezed into what is lit (`crt_on::picture`).
        let squeeze = match (self.crt_on && self.bench.is_none(), self.shown_at) {
            (true, Some(t)) => gfx.video.placement(w, h, aspect, &self.video).map(|(r, _)| {
                let (_, y, _, ph) = pocket_ui::crt_on::picture(self.crt_screen, t.elapsed(), (r.x as f32, r.y as f32, r.w as f32, r.h as f32));
                (y, ph)
            }),
            _ => None,
        };
        gfx.video.set_squeeze(squeeze);
        gfx.video.set_tint(self.hud.tint);
        gfx.video.draw(w, h, aspect, &self.video);
        // A boot screen's start: does the picture have light yet (its middle, read before anything is painted over it)?
        // On 2D software cores inspect `last_frame` directly in RAM (0 GPU pipeline flushes); on 3D hardware cores
        // sample at most every 4th frame into a reused scratch buffer instead of stalling GL at 60 Hz.
        if let (Some(wait), None, true) = (self.boot_wait.as_mut(), self.shown_at, gfx.video.has_frame()) {
            if let Some(frame) = self.last_frame.as_ref().filter(|_| gfx.hw.is_none()) {
                wait.see(pocket_ui::boot_screen::lit_frame(frame), Instant::now());
            } else if should_sample_boot_wait(self.frames) {
                let (x, y, pw, ph) = gfx.video.placement(w, h, aspect, &self.video).map_or((0, 0, w, h), |(r, _)| (r.x as u32, r.y as u32, r.w, r.h));
                let (rw, rh) = ((pw / 2).max(1), (ph / 2).max(1));
                let need = (rw * rh * 4) as usize;
                if self.boot_wait_buf.len() != need {
                    self.boot_wait_buf.resize(need, 0);
                }
                // SAFETY: reads rw x rh RGBA pixels of the back buffer into a buffer of exactly that size, rows packed 4-aligned.
                unsafe {
                    use glow::HasContext;
                    let gl = gfx.video.gl();
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
                    gl.read_pixels((x + pw / 4) as i32, (h.saturating_sub(y + ph) + ph / 4) as i32, rw as i32, rh as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut self.boot_wait_buf));
                }
                wait.see(pocket_ui::boot_screen::lit(&self.boot_wait_buf), Instant::now());
            }
        }
        if let Some(overlay) = gfx.overlay.as_mut() {
            // The first quarter second: the frame around the picture fades in from the black pocket-ui showed around
            // the game's last picture while it started (`launch_picture`). Not in bench runs.
            let since = self.shown_at.map_or(Duration::ZERO, |t| t.elapsed());
            if self.bench.is_none() && since < pocket_ui::overlay::VEIL {
                let hole = gfx.video.placement(w, h, aspect, &self.video).map(|(r, _)| (r.x as f32, r.y as f32, r.w as f32, r.h as f32));
                overlay.draw_veil(gfx.video.gl(), w, h, hole, pocket_ui::overlay::veil_alpha(since));
            }
            // Cozy's power-on: dark, a line, the picture opening out of it (`crt_on`), over the game's first 300 ms.
            if self.crt_on && self.bench.is_none() {
                // Over the game's picture only, the frame around it keeps its own fade-in (the veil).
                let area = gfx.video.placement(w, h, aspect, &self.video).map_or((0.0, 0.0, w as f32, h as f32), |(r, _)| (r.x as f32, r.y as f32, r.w as f32, r.h as f32));
                if let Some((since, screen)) = switch {
                    // A handheld's display as the real one switched on (Handheld switch-on, `lcd_on`), else the tube or the plain rise.
                    let quads = pocket_ui::lcd_on::switch_on(screen, since, area);
                    if quads.is_empty() {
                        self.crt_on = false;
                    } else {
                        overlay.draw_solid_tinted(gfx.video.gl(), w, h, &quads, self.hud.tint);
                    }
                } else {
                    // The game's first picture isn't there yet: it stays dark.
                    overlay.draw_solid(gfx.video.gl(), w, h, &[pocket_ui::crt_on::Quad::new(area, false, 1.0)]);
                }
            }
            overlay.draw_without_tint(gfx.video.gl(), &mut self.hud, w, h);
        }
        // Bench runs measure what drawing costs (frame styles, effects); waiting for the GPU here
        // would only add latency in play.
        if self.bench.is_some() {
            unsafe { glow::HasContext::finish(gfx.video.gl()) };
            self.stats.draw_ms.push(t0.elapsed().as_secs_f32() * 1000.0);
        }
        // Blocks until the next vsync: this paces the whole loop. With the output off it blocks until it is on again,
        // which is no stall of the core (`exit_guard::Progress::display`).
        if gfx.video.has_frame() {
            pocket_ui::fast_switch::presenting_frame();
        }
        // A frame dump (POCKETUI_FRAME_DUMP from pocket-ui): this picture as the screen gets it, one tick.
        if pocket_ui::frame_dump::on() {
            pocket_ui::frame_dump::capture_screen(gfx.video.read_screen(w, h), w, h);
        }
        gfx.video.invalidate_screen_aux();
        pocket_ui::mark!("core-swap-begin", "frame={}", self.stats.emulated);
        let swapped = PROGRESS.display(|| gfx.surface.swap_buffers(&gfx.context).ok());
        // A successful swap of a real game picture is evidence it started. Empty/failed swaps are not.
        if swapped.is_some() && gfx.video.has_frame() {
            pocket_ui::startup::n64_game_presented();
            pocket_ui::fast_switch::first_frame();
            pocket_ui::mark!("core-present", "frame={}", self.stats.emulated);
        }
        // The veil starts with the frame: until it is there the bands are black anyway, so it never pops in.
        // A boot screen's start keeps it dark until the boot screen has light (`boot_screen::Wait`): the display or TV switches on
        // with the logo, not on the black before it.
        let ready = gfx.video.has_frame() && !gfx.video.frame_pending();
        self.picture_out(DrawPath::Gl { ready });
        if self.shown_at.is_some_and(|t| t.elapsed() >= pocket_ui::overlay::VEIL) {
            // The Console frame takes longer to draw than the other frames: a new picture size during play (a game
            // switching its resolution) shows black around the picture for a moment rather than holding up the game.
            let keep_async = matches!(self.video.frame, pocket_ui::video::FrameMode::Console);
            if let Some(gfx) = self.gfx.as_mut() {
                gfx.video.set_frame_async(keep_async);
            }
        }
    }

    /// The finger as the core's pointer: on the picture as drawn (Nintendo DS: on its bottom screen).
    fn touch_pointer(&self) -> Option<(i16, i16)> {
        let at = self.touch.frame_for_game(self.dark)?;
        let gfx = self.gfx.as_ref()?;
        let (w, h) = self.view;
        let picture = gfx.video.picture(w, h, Self::display_aspect(&self.core, &self.video_src.0), &self.video);
        // melonDS DS's layouts (`melonds_screen_layout1..N`) tell where its bottom screen is in the frame.
        let count = self.core.option_value("melonds_number_of_screen_layouts").and_then(|n| n.parse::<usize>().ok()).unwrap_or(1).clamp(1, 8);
        let layouts: Vec<String> = (1..=count).filter_map(|i| self.core.option_value(&format!("melonds_screen_layout{i}"))).collect();
        let layouts: Vec<&str> = layouts.iter().map(String::as_str).collect();
        pocket_ui::touch::pointer_for(&self.video_src.0, at, (w, h), picture, &layouts)
    }

    /// Test aid (`press`): the RetroPad `bits` as buttons of a controller, for the shortcuts.
    fn hotkey_press(&mut self, bits: u16, pressed: bool) {
        let mut keys = self.ex.hotkeys.lock().unwrap();
        for button in pocket_ui::pad::Button::ALL {
            if controls::retropad(button.bit()) & bits != 0 {
                keys.feed(&pocket_ui::pad::PadEvent::Button { source: 0, button, pressed });
            }
        }
    }

    /// Each player's buttons as the console's (the Controls mapping, the left stick as D-pad, buttons still held from
    /// the pause menu hidden until let go) and their sticks, player 1 first (`players::Inputs`). The mapping is the
    /// same for every player.
    fn read_players(&mut self, home: bool) -> ([u16; players::MAX], [[i16; 4]; players::MAX]) {
        let mut buttons = [0; players::MAX];
        let mut sticks = [[0; 4]; players::MAX];
        // Options → Picture → Screen orientation: the Pocket held turned turns its own D-pad and sticks with the
        // picture (a Bluetooth controller isn't turned with it).
        let turn = self.video.orientation.turns();
        let changed = self.input.take_seat_changes();
        // A button chosen for fast-forward or rewind is no button of the game's.
        let reserved = self.ex.hotkeys.lock().unwrap().reserved();
        for p in 0..players::MAX {
            if changed & (1 << p) != 0 {
                self.toggled[p] = Default::default();
                self.ds_pad[p] = Default::default();
            }
            let s = self.input.sticks(p);
            let turn = if self.input.is_pocket(p) { turn } else { 0 };
            let (lx, ly) = if self.mapping.stick_dpad { s.left() } else { (0.0, 0.0) };
            let raw = controls::turn_buttons(self.input.buttons(p) | self.stick_pad[p].update(lx, ly), turn) & !reserved;
            // Buttons still held from the pause menu reach the game only after they were let go. With the screen off
            // nothing reaches it: what is held then stays held back until it is let go.
            self.held_mask[p] = if self.dark { raw } else { self.held_mask[p] & raw };
            let axes = if self.dark { [0; 4] } else { controls::turn_sticks(s.analog(!self.mapping.stick_dpad), turn) };
            let ds = if home || self.dark {
                self.ds_pad[p].suppress(raw);
                pocket_ui::ds_pad::Frame::plain(raw & !self.held_mask[p], axes)
            } else {
                self.ds_pad[p].apply(&self.video_src.0, &self.mapping, raw & !self.held_mask[p], axes)
            };
            if let Some(stylus) = ds.changed {
                self.toggled[p].clear();
                if p == 0 { self.hud.toast(if stylus { "Stylus mode" } else { "D-pad mode" }); }
            }
            // A tap on the layout button: the two DS screens change places (`ds_pad::swap_options`).
            if ds.swap {
                for (key, value) in pocket_ui::ds_pad::swap_options(|k| self.core.option_value(k)) {
                    self.core.set_option(&key, value);
                }
            }
            let pressed = self.mapping.translate(ds.raw);
            // With the screen off nothing is held for the game either.
            if self.dark {
                self.toggled[p].clear();
            }
            buttons[p] = if home {
                self.toggled[p].shortcut(pressed, self.mapping.hold_toggle);
                0
            } else {
                self.toggled[p].apply(pressed, self.mapping.hold_toggle) | ds.buttons
            };
            sticks[p] = ds.axes;
            // D-pad as left stick (N64/PSP/Dreamcast on a handheld without sticks): the console's D-pad, after the
            // Controls mapping, becomes the left stick.
            if self.mapping.dpad_stick {
                (buttons[p], sticks[p]) = controls::dpad_to_stick(buttons[p], sticks[p]);
            }
        }
        (buttons, sticks)
    }

    fn require_recovery(&mut self) {
        self.ex.rewind.clear();
        self.ex.ahead.forget();
        if !self.core.saves_blocked() { self.core.block_saves(true); }
        self.paused = true;
        self.paused_at = Some(Instant::now());
        pocket_ui::fast_switch::announce_paused();
        self.pause_wait = false;
        self.timeline.stop();
        self.ex.hotkeys.lock().unwrap().suppress(true);
        pocket_ui::rumble::stop();
        if let Some(a) = &self.audio { a.pause(true); }
        self.hud.toast(slots::transaction::RECOVERY_MESSAGE);
    }

    fn step(&mut self) {
        let now = Instant::now();
        // The core frames due this refresh (`core_pacing`): one near the display's rate, by time off it (a 50 Hz
        // game repeats every sixth picture), more after a missed refresh when they fit.
        let due = self.pacer.due(now);
        let missed = self.pacer.missed();
        let resting = self.pacer.resting();
        if !self.inject_release.is_empty() {
            let due: Vec<u16> = self.inject_release.iter().filter(|(_, t)| *t <= now).map(|(bit, _)| *bit).collect();
            for bit in due {
                self.input.inject(bit, false);
                self.hotkey_press(bit, false);
            }
            self.inject_release.retain(|(_, t)| *t > now);
        }
        let (home, rewind_held, actions) = {
            let mut hk = self.ex.hotkeys.lock().unwrap();
            (hk.home_held(), hk.rewind_held(), hk.take())
        };
        // With the screen off no shortcut acts (a press in a pocket); the game just goes on.
        let reminder = self.hold && self.hold_still;
        let (rewind_held, actions) = if self.dark || reminder { (false, Vec::new()) } else { (rewind_held, actions) };
        // A screenshot only reads the last frame: run-ahead keeps its state.
        if actions.iter().any(|a| *a != Action::Screenshot) {
            self.ex.ahead.forget();
        }
        for a in actions {
            PROGRESS.work(|| self.hotkey(a));
            if self.paused { return; }
        }
        self.screenshot_results();
        let _ = self.state_write_results();
        // Couch co-op: every player's buttons and sticks; player 1's go with `run`, the others' to their ports below.
        let (mut players, sticks) = self.read_players(home);
        // Over when the deadline passed or any button is pressed (pocket-ui skips its animation on the same press).
        // The finger still on the A that started the game ends nothing; a new press does.
        let pressed = (self.hold || self.crt_on) && pocket_ui::startup::new_press(&players, &mut self.hold_down);
        if self.hold {
            let skipped = pressed || pocket_ui::startup::hold_skipped();
            if skipped || !pocket_ui::startup::held() {
                self.hold = false;
                // A press that ends the hold is someone who wants the game now: no effect.
                if skipped {
                    self.crt_on = false;
                }
            }
        }
        if reminder && !self.hold {
            // The dismissing button only starts play; keep it out of the game until released.
            self.held_mask = std::array::from_fn(|p| self.input.buttons(p));
            self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
            players.fill(0);
        }
        let (mapped, analog) = (players[0], sticks[0]);
        if self.crt_on && pressed {
            self.crt_on = false;
        }
        for note in self.input.take_notes() {
            self.hud.toast(note);
        }
        let pointer = self.touch_pointer();
        self.core.set_analog(analog);
        self.core.set_pointer(pointer);
        let t0 = Instant::now();
        // While HOME is down the buttons belong to the shortcuts, not the game.
        let buttons = if home { 0 } else { mapped };
        for p in 1..players::MAX {
            self.core.set_player(p, if home { 0 } else { players[p] }, sticks[p]);
        }
        // Hardcore: no rewind (one look at the session, only while the shortcut is held). Fast-forward stays, as in
        // RetroArch.
        let hardcore = rewind_held && self.hardcore();
        let no_states = self.core.states_off().then(|| {
            hostsys::find(&self.video_src.0)
                .and_then(|h| h.no_states)
                .or_else(|| pocket_ui::state_policy::core_no_states(&running_core_id()))
                .unwrap_or("This emulator has no save states")
        });
        // Rewind stopped for this game (too slow here, too much memory): the shortcut says so, the game goes on.
        let no_rewind = no_states.or_else(|| self.ex.rewind.off_notice().filter(|_| !hardcore));
        let turn = self.ex.rewind_hold.turn_with(rewind_held, self.ex.cfg.rewind, hardcore, no_rewind);
        if let Some(line) = turn.notice {
            self.hud.toast(line);
        }
        if let Some(rewound) = turn.ended {
            println!("rewound {rewound} states, {} left in the history", self.ex.rewind.len());
            // Achievements: the moment rewound to can't unlock anything by itself.
            if let Some(a) = self.cheevos.as_mut() {
                a.reset();
            }
        }
        // A call before its refresh (none is due): nothing runs, the picture stays.
        let back = turn.back && due > 0;
        let ff = if back || self.dark || due == 0 { None } else { self.ex.fast_forward() };
        self.ex.power.set_fast_forward(ff.is_some());
        self.ex.power.set_heavy_picture(pocket_ui::power::baseos_heavy_picture(self.video.effect, self.view));
        self.ex.catch_up();
        // The pacing line: what ran, the core's time, whether the game stood still (then it isn't judged).
        let (mut ran, mut core_time, mut judged) = (0u32, Duration::ZERO, true);
        // Plain play (no fast-forward, rewind or run-ahead): the frames whose turn tells the pacer what a frame costs.
        let mut plain_frames = 0u32;

        let (mut frame, mut samples, mut av, mut geometry) = (None, Vec::new(), None, None);
        // Set when run-ahead ran this refresh (`run_ahead`): its state of the real game is what rewind keeps.
        let mut ran_ahead = false;
        if back {
            self.ex.ahead.forget();
            // Real-time reverse: a state back stands for the refreshes it was away from the next one. At the oldest state
            // the picture holds.
            if let Back::Step(output) = self.ex.rewind.back(&mut self.core) {
                (frame, samples, av, geometry) = output;
                if let Some(a) = self.cheevos.as_mut() {
                    a.idle();
                }
                self.stats.emulated += 1;
                self.hud.emulated += 1;
                self.ex.rewind_hold.rewound += 1;
                self.ex.rewind.compare(|| frame.as_ref().map(|f| frame_hash(&f.data)));
            }
            if self.core.saves_blocked() {
                self.require_recovery();
                return;
            }
            ran = 1;
        } else if pocket_ui::startup::stands_still(self.hold, self.hold_still || self.hold_pause, self.start_open()) {
            // "Where was I?": the game stands at its moment while its card is read; nothing runs, nothing is missed.
            judged = false;
        } else {
            let runs = if due == 0 { 0 } else { pocket_ui::play_speed::runs(ff, due) };
            // Run-ahead (src/run_ahead.rs): the due frames, then 1-2 frames ahead shown, then back. Not while
            // fast-forwarding. When it runs nothing (off, switched itself off), the loop below runs as always.
            if ff.is_none() && self.run_ahead_ready() {
                // The other players' input counts too: a change of theirs is no mismatch of the frames ahead.
                let input = (1..players::MAX).fold(pocket_ui::run_ahead::input_key(buttons, analog, pointer), |k, p| {
                    k.rotate_left(17) ^ pocket_ui::run_ahead::input_key(players[p], sticks[p], None)
                });
                let period_ms = self.period.as_secs_f32() * 1000.0;
                let (stats, hud, cheevos) = (&mut self.stats, &mut self.hud, &mut self.cheevos);
                ran_ahead = self.ex.ahead.step(&mut self.core, runs, buttons, input, period_ms, |(f, s, a, g), keep| {
                    if keep.video {
                        frame = f.or(frame.take());
                    }
                    if keep.audio {
                        samples.extend_from_slice(&s);
                    }
                    // Size or rate changes of frames ahead too: the picture shown is one of them.
                    (av, geometry) = (a.or(av), g.or(geometry));
                    if keep.real {
                        stats.emulated += 1;
                        hud.emulated += 1;
                        // Achievements look at the game's memory after every real frame, never after one run ahead
                        // (that one is undone by the state load at the end of the refresh).
                        if let Some(cheevos) = cheevos.as_mut() {
                            cheevos.frame();
                        }
                    }
                });
                if self.core.saves_blocked() {
                    self.require_recovery();
                    return;
                }
                if let Some(n) = self.ex.ahead.take_notice() {
                    self.hud.toast(n);
                }
            }
            // Fast-forward shows the last frame of a refresh and mutes the sound: the others are run without
            // picture or sound for cores that can skip them (GET_AUDIO_VIDEO_ENABLE). 3D cores make every frame.
            let gfx_has_hw = self.gfx.as_ref().is_some_and(|g| g.hw.is_some());
            #[cfg(feature = "brick")]
            let has_brick_gles = self.brick_gles.is_some();
            #[cfg(not(feature = "brick"))]
            let has_brick_gles = false;
            let skip = fast_forward_skip(ff, gfx_has_hw, has_brick_gles);
            // The CPU time of an ordinary refresh, for the exit report's baseline (`RunAhead::note_plain`).
            let plain_c0 = (ff.is_none() && !ran_ahead && runs > 0).then(pocket_ui::run_ahead::thread_cpu_ms);
            #[cfg(feature = "brick")]
            if let Some(h) = self.brick_gles.as_mut() {
                h.before_run();
            }
            let run_t0 = Instant::now();
            for i in (0..runs).take_while(|_| !ran_ahead) {
                // "As fast as possible" stops at its time budget: the frame expected to be the last one is shown.
                let spent = t0.elapsed().as_secs_f32() * 1000.0;
                let last = pocket_ui::play_speed::last_run(ff, i, runs, spent);
                let enable = match (skip, last) {
                    (false, _) => AV_ALL,
                    (true, true) => AV_VIDEO,
                    (true, false) => 0,
                };
                let (active, fill, low) = self.audio.as_ref().map_or((false, 0, false), Audio::buffer_status);
                let sounding = enable & pocket_ui::libretro::AV_AUDIO != 0;
                self.core.audio_buffer_status(active && sounding, fill, low && sounding);
                let first = self.stats.emulated == 0 && pocket_ui::startup::n64_start_pending();
                if first { pocket_ui::startup::mark("first retro_run"); }
                let (f, s, a, g) = self.core.run_with(buttons, enable);
                if first { pocket_ui::startup::mark("first retro_run returned"); }
                // Achievements look at the game's memory after every emulated frame.
                if let Some(cheevos) = self.cheevos.as_mut().filter(|_| self.core.may_report()) {
                    cheevos.frame();
                }
                // Several frames in one refresh (75 Hz cores): all their sound is kept. Fast-forward drops it anyway.
                // Buffers not kept go back to the core for its next frame (`Core::recycle`).
                if ff.is_none() && !samples.is_empty() {
                    samples.extend_from_slice(&s);
                    self.core.recycle(None, s);
                } else {
                    self.core.recycle(None, std::mem::replace(&mut samples, s));
                }
                let older = if f.is_some() { std::mem::replace(&mut frame, f) } else { None };
                self.core.recycle(older, Vec::new());
                (av, geometry) = (a.or(av), g.or(geometry));
                self.stats.emulated += 1;
                self.hud.emulated += 1;
                ran += 1;
                if last {
                    break;
                }
            }
            core_time = run_t0.elapsed();
            // A refresh the core held for over a second (a 3D core compiling its shaders on a small GPU, a stall on a slow
            // card): the log says when and how long, so a freeze at a game's start has numbers (R36S hand test 20.11.2026
            // #17, N64 still for about a minute).
            if core_time >= Duration::from_secs(1) {
                println!("slow refresh: the core ran {} ms at emulated frame {}", core_time.as_millis(), self.stats.emulated);
            }
            if ff.is_none() && !ran_ahead {
                plain_frames = ran;
            }
            if ran_ahead {
                (ran, core_time) = (runs, t0.elapsed());
            }
            if let Some(c0) = plain_c0 {
                self.ex.ahead.note_plain((pocket_ui::run_ahead::thread_cpu_ms() - c0) as f32);
            }
        }
        self.stats.run_ms.push(t0.elapsed().as_secs_f32() * 1000.0);
        pocket_ui::mark!("core-run-end", "frame={} new={}", self.stats.emulated, frame.is_some());
        if judged {
            // While fast-forward or rewind runs: what the pacer asked for (as on Android).
            self.pacing.call(now, if back || ff.is_some() { due } else { ran }, core_time);
            if resting {
                self.pacing.rest();
            }
            self.pacing.missed(missed);
        }
        let steady_base = !self.dark && !self.hold && !back && ff.is_none() && judged;
        let clean_refresh = steady_base
            && self.pacer.steady_frame(due, ran, core_time, now.elapsed())
            && self.pacer.refreshes_per_frame() == Some(1);
        if let Some(measured_hz) = self.refresh_tracker.observe(now, clean_refresh) {
            let reported_hz = 1.0 / self.period.as_secs_f64();
            println!("display: measured {measured_hz:.2} Hz (reported {reported_hz:.2} Hz)");
            self.sync_audio_rate();
        }
        if now.saturating_duration_since(self.pacing_at) >= Duration::from_secs(10) {
            self.pacing_at = now;
            let cpu = pocket_ui::core_pacing::current_cpu();
            let mhz = pocket_ui::core_pacing::cpu_mhz(Path::new("/"), cpu);
            // Linux leaves the core's thread to the scheduler: it may run on all CPUs.
            println!("player pacing: {}", self.pacing.line(self.pacer.refreshes_per_frame(), self.core.av.timing.fps, 1.0 / self.period.as_secs_f64(), cpu, mhz, "all"));
        }
        if self.core.take_snapshot_dirty() {
            self.write_snapshot();
        }
        if let Some(av) = av {
            let fps_changed = (av.timing.fps - self.core.av.timing.fps).abs() > 0.005;
            self.core.av = av;
            if fps_changed {
                self.apply_display_refresh(false);
            } else {
                self.sync_audio_rate();
            }
        }
        #[cfg(feature = "brick")]
        if self.panel_refresh.as_ref().is_some_and(|p| p.has_pending()) {
            if let Some(mhz) = self.panel_refresh.as_mut().and_then(|p| p.flush_pending()) {
                self.set_display_mhz(mhz);
            }
        }
        if let Some(g) = geometry {
            self.core.av.geometry = g;
        }
        // With the screen off nothing is uploaded or drawn: `limit` keeps the time per frame, the sound goes on.
        if let (Some(frame), Some(gfx), false) = (frame.as_ref(), self.gfx.as_mut(), self.dark) {
            gfx.video.upload(frame);
        }
        pocket_ui::mark!("core-upload-end", "frame={}", self.stats.emulated);
        let new_picture = frame.is_some();
        // Continue's freeze guard: plain play only (the pause menu returns before this; sleep, rewind, fast-forward and
        // "Where was I?" don't count). Hardware-rendered cores leave no frame here and are never judged.
        let gfx_has_hw = self.gfx.as_ref().is_some_and(|g| g.hw.is_some());
        #[cfg(feature = "brick")]
        let has_brick_gles = self.brick_gles.is_some();
        #[cfg(not(feature = "brick"))]
        let has_brick_gles = false;
        if back || ff.is_some() {
            // Rewound or sped through: what stood still before is no evidence about where the game is now.
            self.freeze.forget();
        } else if freeze_guard_eligible(judged, ran, self.dark, gfx_has_hw, has_brick_gles) {
            // Play time as the pacer counts it (a refresh per frame run): no clock of its own (`core_pacing`'s rule).
            let dt = self.period.saturating_mul(ran);
            let all = if home { 0 } else { u32::from(players.iter().fold(0, |a, b| a | b)) };
            // The picture on the screen: this refresh's frame, else the last one (a core that repeats it says so with none).
            let last = &self.last_frame;
            self.freeze.play(dt, all, frame.as_ref().map(|f| f.data.as_slice()), || frame.as_ref().or(last.as_ref()).is_some_and(frame_lit));
        }
        self.hw_frame(av.is_some());
        #[cfg(feature = "brick")]
        let frame = match self.brick_gles.as_mut() {
            Some(h) => {
                let seen_before = h.frames_seen();
                h.hold_off(self.dark || self.hold || self.crt_on);
                if let Some(soft) = self.soft.as_ref().filter(|_| h.wants_window()) {
                    h.offer(soft.window(), self.brick_picture.drawn(), self.shown_at.is_some());
                }
                let look = &self.hud.look;
                h.set_gain(if pocket_ui::soft_screen::tinted(look) { look.multipliers() } else { pocket_ui::brick_gl::NO_GAIN });
                let out = h.frame((self.core.av.geometry.max_width, self.core.av.geometry.max_height));
                tick_resume_on_hw_frame(&mut self.resume_in, h.frames_seen() > seen_before);
                self.rendered |= h.frames_seen() > 0;
                out.or(frame)
            }
            None => frame,
        };
        if frame.is_some() || self.brick_on_gpu() {
            let shown_before = std::mem::replace(&mut self.last_frame, frame);
            self.core.recycle(shown_before, Vec::new());
        }
        self.album_frame();
        self.audio_peak = samples.iter().map(|s| s.unsigned_abs()).fold(self.audio_peak, u16::max);
        // Achievements: unlocks to the HUD; the unlock sound over the game's own while its card comes up.
        if let Some(a) = self.cheevos.as_ref() {
            pocket_ui::achievements::game::show(a.take_notices(), &mut self.hud);
        }
        if self.hud.take_chime() {
            self.chime.start(self.core.av.timing.sample_rate, self.chime_gain);
        }
        if self.chime.playing() && !back && ff.is_none() {
            self.chime.mix(&mut samples);
        }
        // A frame dump's game sound, as this frame brought it (POCKETUI_FRAME_DUMP).
        pocket_ui::frame_dump::audio(&samples, self.core.av.timing.sample_rate);
        // Sound is muted while fast-forwarding or rewinding, but the queue still gets its silence
        // so playback continues smoothly when the shortcut is released.
        if let Some(audio) = self.audio.as_mut() {
            let steady_play = steady_base && self.pacer.steady_pacing(due, ran, core_time, now.elapsed());
            audio.set_steady_pacing(steady_play);
            if back || ff.is_some() || self.hold || !self.core.may_report() {
                audio.push(&vec![0; if samples.is_empty() { self.nominal_samples } else { samples.len() }]);
            } else {
                if !samples.is_empty() {
                    self.nominal_samples = samples.len();
                }
                self.fade_in.apply(&mut samples);
                if let Some(line) = self.fade_in.report() {
                    println!("showcase: {line}");
                }
                audio.push(&samples);
            }
        }
        self.core.recycle(None, samples);
        pocket_ui::mark!("core-audio-end", "frame={}", self.stats.emulated);
        // Over the game (`over_game`): the FPS line, with the sensors, or Pixel Path's line (`update_strip`), one at a
        // time. FPS + sensors starts or ends the reader thread when the level changes; nothing else per frame.
        self.hud.show_fps = self.ex.over_game.counter();
        self.hud.set_sensors(self.ex.over_game.sensors());
        // A planned rest keeps the badge of the frame before it (no fast-forward or rewind runs on a rest).
        if !resting {
            self.hud.badge = pocket_ui::play_speed::badge(back, ff);
        }
        // Hold to toggle: a button latched down says so in the same quiet corner, until it is let go.
        if let Some(id) = self.toggled[0].held().filter(|_| !self.dark) {
            let held = format!("{} held", controls::physical_label(id));
            self.hud.badge = if self.hud.badge.is_empty() { held } else { format!("{} · {held}", self.hud.badge) };
        }
        // A NULL software callback keeps the picture already on screen. Preserve draws while overlays,
        // the launch fade, async frame preparation or hardware rendering can change it independently.
        let unchanged = self.core.name == "DSperate" && !new_picture && self.quiet_picture
            && self.hud.quiet() && !self.crt_on && !self.woke_frame
            && self.shown_at.is_some_and(|t| t.elapsed() >= pocket_ui::overlay::VEIL)
            && self.gfx.as_ref().is_some_and(|g| g.hw.is_none() && !g.video.frame_pending())
            && !pocket_ui::frame_dump::on();
        // Waiting for the display inside the swap is no work: rewind may still have that time.
        let mut display_wait_ms = 0.0;
        if !self.dark && !self.hold && !unchanged {
            let drawing = self.ex.cfg.rewind.then(|| (Instant::now(), pocket_ui::run_ahead::thread_cpu_ms()));
            self.draw();
            if let Some((t, cpu)) = drawing {
                display_wait_ms = (t.elapsed().as_secs_f64() * 1000.0 - (pocket_ui::run_ahead::thread_cpu_ms() - cpu)).max(0.0) as f32;
            }
        }
        pocket_ui::mark!("core-draw-end", "frame={} skipped={}", self.stats.emulated, unchanged);
        // Twice a second the FPS counter's half-second goes into Pixel Path's window, with the underruns so far.
        if let Some(tick) = self.hud.frame() {
            let underruns = self.audio.as_ref().map_or(0, |a| *a.underruns.lock().unwrap());
            self.pixel_window.push(tick, underruns);
            self.update_strip();
        }
        self.hw_resume();
        // Rewind's state of this refresh: the picture is out and the core's context is current again. Before the pacer
        // hears what the turn cost, so that it counts.
        let serialized = !back && ran > 0 && !self.paused && self.rewind_played(now, ran, ran_ahead, ff.is_some(), display_wait_ms);
        // What a frame costs, for the pacer's catch-up (`Pacer::took`): the whole turn, the core, its picture and the swap.
        // A 3D core's own run is under a millisecond while its picture takes the GL thread 30 ms (Mario Kart 64 on the
        // RG35XX Plus, 18.11.2026): judged by the run alone it caught up, and the extra frame cost a picture.
        if plain_frames > 0 {
            self.pacer.took(now.elapsed() / plain_frames);
        }
        // Earlier: in what is left of this refresh, before the wait for the next one.
        self.timeline_play(serialized);
        pocket_ui::mark!("core-limit-begin", "frame={} next_us={}", self.stats.emulated,
            self.pacer.next_refresh().map_or(0, |n| n.saturating_duration_since(Instant::now()).as_micros()));
        self.limit();
        pocket_ui::mark!("core-limit-end", "frame={}", self.stats.emulated);
        // Battery saves reach the disk every 10 s (RetroArch's autosave interval), not only on exit,
        // so a crash or power loss costs seconds, not the session.
        self.frames += 1;
        if self.frames % 600 == 0 {
            // What became of the last flushes (no waiting): a line over the game while they fail (`save_trouble`).
            self.note_save_trouble(self.core.save_trouble());
            // The album's camera compares the save the game just wrote (`pocket_ui::album`).
            if self.core.write_sram_in_background() {
                if let Some(cam) = self.album.as_ref() {
                    cam.saved(self.core.sram_written());
                }
            }
        }
        let now = Instant::now();
        if let Some(last) = self.stats.last_swap {
            self.stats.intervals.push((now - last).as_secs_f32() * 1000.0);
        }
        self.stats.last_swap = Some(now);
    }

    /// The game ran `ran` frames in the refresh begun at `turn`: rewind takes its state if one is due and fits
    /// (`rewind_recorder`), and says it when it has to stop for this game. True when the core was asked for its state.
    fn rewind_played(&mut self, turn: Instant, ran: u32, ran_ahead: bool, fast_forward: bool, display_wait_ms: f32) -> bool {
        if !self.ex.cfg.rewind || !self.core.state_ready() {
            return false;
        }
        let load = Load {
            work_ms: turn.elapsed().as_secs_f32() * 1000.0 - display_wait_ms,
            period_ms: frame_ms(&self.pacer, self.period.as_secs_f32() * 1000.0),
            fast_forward,
        };
        let rendered = self.rendered || self.last_frame.is_some();
        let (ex, last) = (&mut self.ex, &self.last_frame);
        let ahead = ran_ahead.then(|| ex.ahead.state());
        let serialized = ex.rewind.played(&self.core, Played { ran, load, rendered, ahead }, || last.as_ref().map(|f| frame_hash(&f.data)));
        if let Some(line) = ex.rewind.take_notice() {
            println!("rewind off: {line}");
            self.hud.toast(line);
        }
        serialized
    }

    /// The core draws in GL: through a Gfx context of ours, or through the card's GLES bridge (`brick_gles`: BaseOS and the
    /// Brick, where `gfx.hw` stays empty). Run-ahead, Earlier's in-play captures and Pixel Path treat both alike.
    fn hw_rendered(&self) -> bool {
        core_renders_in_gl(self.gfx.as_ref().is_some_and(|g| g.hw.is_some()), self.uses_brick_gles())
    }

    /// The newest picture went to the bridge in GPU memory: `last_frame` is empty then, `hw_snapshot` reads it.
    fn brick_on_gpu(&self) -> bool {
        #[cfg(feature = "brick")]
        { self.brick_gles.as_ref().is_some_and(|h| h.on_gpu()) }
        #[cfg(not(feature = "brick"))]
        { false }
    }

    fn uses_brick_gles(&self) -> bool {
        #[cfg(feature = "brick")]
        { self.brick_gles.is_some() }
        #[cfg(not(feature = "brick"))]
        { false }
    }

    /// Whether run-ahead runs this refresh. Switched on, the core is looked at once first (`RunAhead::admit`);
    /// a refusal shows as a notice.
    fn run_ahead_ready(&mut self) -> bool {
        if self.ex.ahead.needs_admit() {
            // A core that has to run on from every state before it gives the next one can't be a frame ahead of itself.
            let hw = self.hw_rendered() || self.core.watched();
            self.ex.ahead.admit(self.core.has_states(), hw, self.core.serialization_quirks());
            if let Some(n) = self.ex.ahead.take_notice() {
                self.hud.toast(n);
            }
        }
        self.ex.ahead.frames() > 0
    }

    /// Hardware-rendered core: switches from its context to ours and copies a new frame into the
    /// renderer. `av_changed`: the core changed its maximum size, so its framebuffer follows.
    fn hw_frame(&mut self, av_changed: bool) {
        let Some(Gfx { surface, context, video, hw: Some(hw), .. }) = self.gfx.as_mut() else { return };
        if av_changed {
            let g = self.core.av.geometry;
            if let Err(e) = hw.resize(g.max_width, g.max_height) {
                eprintln!("[hw] {e}");
            }
        }
        let frame = hw_render::take_frame();
        if frame.is_some() {
            // Core context is still current: discard its depth/stencil tile buffers before switching contexts.
            hw.invalidate_attachments();
        }
        context.make_current(surface).ok();
        if let Some((w, h)) = frame {
            self.rendered = true;
            let (fw, fh) = hw.size();
            video.copy_texture(hw.texture(), w.min(fw), h.min(fh), hw.request.bottom_left_origin);
            // Instant resume for 3D cores waits until they present frames with their GL context.
            if let Some(n) = self.resume_in.as_mut() {
                *n = n.saturating_sub(1);
            }
        }
    }

    /// Hands the GL thread back to the core after we drew (hardware-rendered cores only).
    fn hw_resume(&mut self) {
        if let Some(Gfx { surface, hw: Some(hw), .. }) = self.gfx.as_ref() {
            hw.make_current(surface);
        }
        if self.resume_in == Some(0) {
            self.resume_in = None;
            self.resume();
        }
        self.boot_turn();
    }

    /// Whether what this start goes on from is still open: nothing of the game is anyone's progress yet.
    fn start_open(&self) -> bool {
        self.resume_in.is_some() || self.moment_due || self.core.handed()
    }

    /// Nothing was played: no picture since the core was ready, no moment in it, whole or in part, and no other end under way.
    fn nothing_played(&self) -> bool {
        (self.resume_in.is_some() || self.moment_due) && !self.core.handed() && !self.core.needs_fresh() && self.fresh.is_none()
    }

    /// Cheats that waited until the core could take them: one that boots once it runs, YabaSanshiro once its graphics
    /// are there.
    fn give_due_cheats(&mut self) {
        if self.core.cheats_due() && !self.start_open() && !self.hardcore() {
            if let Some(line) = self.apply_cheats().trouble() {
                self.hud.note(line);
            }
        }
    }

    /// After each refresh, with the core's context current: a core that says itself how far it is gets its moment, runs on from
    /// it, or never will.
    fn boot_turn(&mut self) {
        use pocket_ui::resume_gate::Turn;
        if self.fresh.is_some() {
            return;
        }
        if !self.core.watched() {
            self.give_due_cheats();
            return;
        }
        match self.core.boot_turn(Instant::now()) {
            Turn::Going => {}
            Turn::Opened | Turn::TimedOut { handed: false } => {
                if std::mem::take(&mut self.moment_due) {
                    self.resume();
                }
            }
            Turn::Settled => {
                let resumed = self.core.settle(&mut self.session);
                self.resumed(resumed);
            }
            Turn::TimedOut { handed: true } => {
                let resumed = self.core.give_up_moment(&mut self.session);
                self.resumed(resumed);
            }
            // The game or the core ended itself: main's end finds it so (`Core::ended`). Its files are as they were.
            Turn::Died => println!("the core ended the game"),
        }
        if self.core.needs_fresh() {
            self.start_fresh(Again::Refused);
        }
        // The game runs, on from its moment or from its start: now this core can be given codes.
        self.give_due_cheats();
        // It reads its cheat file again while it runs, and may be refused then.
        if self.core.cheats_turned_unclear() {
            println!("cheats: unclear");
            let none_wanted = pocket_ui::cheats::active_codes(&data_dir(), &self.video_src.0, &self.video_src.1).is_empty();
            self.say_unclear(none_wanted);
            self.hud.note(if none_wanted { pocket_ui::cheats::STILL_ON } else { pocket_ui::cheats::NOT_ALL });
        }
    }

    /// Only a new process goes on with this game. Nothing is saved from here on.
    fn start_fresh(&mut self, how: Again) {
        if self.fresh.is_none() {
            println!("this core can't go on: a new start of the game ({how:?})");
            self.fresh = Some(how);
        }
    }

    /// A state can't be asked for or handed over yet: said over the game.
    fn still_starting(&mut self) -> bool {
        let starting = self.core.watched() && !self.core.may_report();
        if starting {
            self.hud.toast(STILL_STARTING);
        }
        starting
    }

    /// Save-state preview of a hardware-rendered core, read back from the renderer's texture.
    fn hw_snapshot(&self) -> Option<Frame> { #[cfg(feature = "brick")] if let Some(f) = self.brick_gles.as_ref().and_then(|h| h.snapshot()) { return Some(f); }
        let Some(Gfx { surface, context, video, hw: Some(hw), .. }) = self.gfx.as_ref() else { return None };
        context.make_current(surface).ok()?;
        let frame = video.read_frame();
        hw.make_current(surface);
        frame
    }

    /// Waits for the next refresh on the pacer's grid (`Pacer::next_refresh`): a swap that returned early, or none
    /// with the screen off, doesn't let the next frame run early.
    fn limit(&mut self) {
        let now = Instant::now();
        let Some(next) = self.pacer.next_refresh() else { return };
        if next > now {
            // Sleep most of the way, spin the last stretch for accuracy.
            let until = next - Duration::from_micros(150);
            if until > now {
                std::thread::sleep(until - now);
            }
            while Instant::now() < next {
                std::hint::spin_loop();
            }
        }
    }

    fn set_display_mhz(&mut self, mhz: u32) {
        let new_period = Duration::from_secs_f64(1000.0 / mhz as f64);
        let changed = (new_period.as_secs_f64() - self.period.as_secs_f64()).abs() > 1e-6;
        self.period = new_period;
        self.refresh_tracker.set_reported(mhz as f64 / 1000.0);
        if changed {
            self.refresh_tracker.break_gap();
            self.pacer.restart();
        }
        println!("display {:.3} Hz (core {:.3} fps)", mhz as f64 / 1000.0, self.core.av.timing.fps);
        self.sync_audio_rate();
    }

    /// Reads the live display refresh rate (matching the BaseOS LCD panel rate to the core's FPS when
    /// available) and updates the pacer, refresh tracker, and audio timing to match.
    fn apply_display_refresh(&mut self, force: bool) {
        #[cfg(feature = "brick")]
        let mhz = if let Some(panel) = self.panel_refresh.as_mut() {
            panel
                .match_fps(self.core.av.timing.fps, force)
                .or_else(|| panel.read_live_mhz())
                .or_else(|| {
                    self.window
                        .as_ref()
                        .and_then(|w| w.current_monitor())
                        .and_then(|m| m.refresh_rate_millihertz())
                })
                .unwrap_or(60_000)
        } else {
            self.window
                .as_ref()
                .and_then(|w| w.current_monitor())
                .and_then(|m| m.refresh_rate_millihertz())
                .unwrap_or(60_000)
        };
        #[cfg(not(feature = "brick"))]
        let mhz = {
            let _ = force;
            self.window
                .as_ref()
                .and_then(|w| w.current_monitor())
                .and_then(|m| m.refresh_rate_millihertz())
                .unwrap_or(60_000)
        };
        self.set_display_mhz(mhz);
    }

    /// The core's and the display's rates to the pacer and the sound (`core_pacing`): near the display's rate the core
    /// runs once per refresh, slightly off its own rate (59.73 Hz for a Game Boy), and its samples are fed at the
    /// display's pace so the pitch stays right; further off, frames go by time and the sound keeps its own rate.
    fn sync_audio_rate(&mut self) {
        let reported_hz = 1.0 / self.period.as_secs_f64();
        self.pacer.set_rates(self.core.av.timing.fps, reported_hz);
        let audio_hz = if self.pacer.refreshes_per_frame() == Some(1) {
            self.refresh_tracker.effective_hz()
        } else {
            reported_hz
        };
        if let Some(audio) = self.audio.as_mut() {
            audio.set_paced_timing(self.core.av.timing.sample_rate, self.core.av.timing.fps, audio_hz);
        }
    }

    /// Takes the core's state on this (the game's) thread, for a save. Err(None): the core handed over no state.
    fn take_state(&self) -> Result<Vec<u8>, Option<std::io::Error>> {
        if self.core.saves_blocked() { return Err(None); }
        let data = CORE_CALLS.during(|| self.core.save_state()).ok_or(None)?;
        // Latency trace only (`trace::step`): where a slow exit save spends its time.
        pocket_ui::trace::step("save: state serialized");
        Ok(data)
    }

    /// The exit's and the sleep's moment: the running state with its picture becomes Continue, read back from the card
    /// (`moments::Session::save`), or the one before it stays. Why not, as far as the card says it.
    fn save_moment(&mut self, battery_unsaved: bool) -> (MomentSaved, Option<pocket_ui::save_trouble::Trouble>) {
        let t0 = Instant::now();
        // Begun before the core is asked: a core that hangs in its answer leaves the attempt to the exit watchdog.
        let attempt = match self.session.attempt(&self.boot()) {
            Ok(a) => a,
            Err((moment, why)) => {
                if let Some(why) = &why {
                    eprintln!("exit save: the older moment couldn't be put away: {why}");
                }
                return (moment, why.map(|w| w.trouble()));
            }
        };
        let Ok(state) = self.take_state() else {
            return (if self.core.has_states() { MomentSaved::Failed } else { MomentSaved::Unavailable }, None);
        };
        // Hardware-rendered cores leave no frame in memory: their preview is read back from the GPU.
        let hw_frame = if self.last_frame.is_none() { self.hw_snapshot() } else { None };
        let picture = self.last_frame.as_ref().or(hw_frame.as_ref()).and_then(pocket_ui::timeline::encode_png);
        let new = match pocket_ui::moments::Packed::new(&state, picture).map(|n| n.battery_unsaved(battery_unsaved)) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("exit save: {e}");
                return (MomentSaved::Failed, Some(pocket_ui::save_trouble::Trouble::of(&e)));
            }
        };
        let done = self.session.save(attempt, &self.boot(), new);
        if done.saved() == MomentSaved::Written {
            println!("saved {} ({} KB, {:.0} ms)", slots::auto_path(&self.states).display(), state.len() / 1024, t0.elapsed().as_secs_f32() * 1000.0);
        }
        (done.saved(), done.trouble())
    }

    /// Whether the core has the moment this start found, or may still get it.
    fn boot(&self) -> pocket_ui::resume_gate::CoreBoot {
        self.core.boot(self.session.epochs())
    }

    /// Tells the pause menu what the core offers: its options with their values, its button names, the layout in use.
    /// Also notes whether the core corrects colours itself (the LCD grid's GBA colours then step back).
    fn write_snapshot(&mut self) -> bool {
        let (categories, options) = self.core.options_snapshot();
        self.video.core_colour = pocket_ui::pixel_path::corrects_colour(&options);
        let targets = controls::targets_for(&self.video_src.0, &self.core.described_inputs());
        let retroarch_underlay = self.core.options_retroarch_underlay(&options);
        let file = CoreOptionsFile {
            core: self.core.name.clone(),
            rom: self.video_src.1.to_string_lossy().into_owned(),
            categories,
            options,
            controls: self.mapping.to_file(targets),
            retroarch_underlay,
            profile_summary: self.profile_summary.clone(),
        };
        file.write(&core_options::file_path(&data_dir(), &self.video_src.0))
    }

    /// Pixel Path (pause menu): what this session's picture and sound go through, measured where it can be, written to
    /// `pixel_path::FILE` for request `seq`. Runs only when asked; it reads what is kept anyway (frame times, the FPS
    /// counter's half-seconds, the audio counters).
    fn write_pixel_path(&self, seq: u32) {
        self.pixel_report(seq, true).write(Path::new(pocket_ui::pixel_path::FILE));
    }

    /// Over the game on Pixel Path (`pixel_live`), twice a second with the FPS counter's half-second: the strip from a
    /// fresh report while the level is Pixel Path, else none (no report is built). Also right after HOME + Y.
    fn update_strip(&mut self) {
        let strip = if self.ex.over_game.strip() {
            let t0 = Instant::now();
            // The core's colour options can't change the overall grade (the sound caps it at Faithful): not read here.
            let r = self.pixel_report(0, false);
            let strip = self.pixel_live.update(&r);
            if self.bench.is_some() {
                self.stats.strip_us.push(t0.elapsed().as_secs_f32() * 1e6);
            }
            Some(strip)
        } else {
            self.pixel_live.hidden(self.ex.ahead.off().is_some());
            None
        };
        self.hud.set_strip(strip);
    }

    /// What `write_pixel_path` writes; `colour`: with the core's colour options (the page's Look stage).
    fn pixel_report(&self, seq: u32, colour: bool) -> pocket_ui::pixel_path::Report {
        use pocket_ui::pixel_path as pp;
        let g = self.core.av.geometry;
        let (view_w, view_h) = if self.view.0 > 0 { self.view } else { pocket_ui::device::current().screen() };
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let gfx = self.gfx.as_ref();
        let (frame_w, frame_h) = gfx.map_or((0, 0), |g| g.video.frame_size());
        let rect = gfx.and_then(|g| g.video.placement(view_w, view_h, aspect, &self.video)).map(|(r, _)| r);
        let period_ms = self.period.as_secs_f32() * 1000.0;
        let (frames, fps, late, core_ms, core_ms_max, secs) = pp::frame_window(&self.stats.intervals, &self.stats.run_ms, period_ms, pp::WINDOW_SECS);
        let (emulated_fps, cpu, underruns) = self.pixel_window.summary();
        let ahead = &self.ex.ahead;
        pp::Report {
            seq,
            rom: self.video_src.1.to_string_lossy().into_owned(),
            system: self.video_src.0.clone(),
            core: self.core.name.clone(),
            core_version: self.core.version.clone(),
            source: pp::Source {
                base_w: g.base_width,
                base_h: g.base_height,
                frame_w,
                frame_h,
                fps: self.core.av.timing.fps,
                aspect,
                hw: core_renders_in_gl(gfx.is_some_and(|g| g.hw.is_some()), self.uses_brick_gles()),
                rotation: self.rotate_override.unwrap_or_else(|| self.core.rotation()),
                turn: self.video.orientation.turns(),
            },
            picture: pp::Picture {
                view_w,
                view_h,
                x: rect.map_or(0, |r| r.x),
                y: rect.map_or(0, |r| r.y),
                w: rect.map_or(0, |r| r.w),
                h: rect.map_or(0, |r| r.h),
                scaling: pp::scaling_value(self.video.scaling).into(),
                sharpness: pp::sharpness_value(self.video.sharpness).into(),
            },
            look: pp::Look {
                effect: pp::effect_value(self.video.effect).into(),
                frame: pp::frame_value(&self.video).into(),
                // Either backend changes the game's colours: the multiply layer here (Soft) or the compositor's gamma
                // ramps, which also take the contrast (`display.rs`).
                warmth: self.hud.look.warmth,
                contrast: if self.hud.look.soft { 0 } else { self.hud.look.contrast },
                colour: if colour { pp::colour_options(&self.core.options_snapshot().1) } else { Vec::new() },
                lcd_colour: self.video.lcd_colours(&self.video_src.0),
            },
            display: pp::Display { refresh_hz: 1.0 / self.period.as_secs_f64(), time_driven: !self.pacer.locked() },
            run_ahead: pp::RunAhead {
                offered: pocket_ui::run_ahead::available_for(&self.video_src.0),
                wanted: ahead.wanted(),
                frames: ahead.frames(),
                pending: ahead.needs_admit(),
                off: ahead.off().map_or(String::new(), |o| o.notice().to_string()),
            },
            audio: self.audio.as_ref().map(|a| pp::Audio {
                backend: a.backend.to_string(),
                core_rate: self.core.av.timing.sample_rate,
                in_rate: a.input_rate(),
                out_rate: pocket_ui::audio::out_rate(),
                target_ms: a.target_ms() as f32,
                queue_ms: a.buffered_ms() as f32,
                server_ms: a.server_ms() as f32,
                underruns: *a.underruns.lock().unwrap(),
                bluetooth: a.bluetooth(),
            }),
            live: pp::Live { secs, frames, fps, late, emulated_fps, core_ms, core_ms_max, cpu, underruns },
            paused: self.paused || self.sleeping,
            patches: self.core.patches.clone(),
        }
    }

    /// Instant resume: continues where the last session ended.
    fn resume(&mut self) {
        // Reading and loading a 50 MB moment takes seconds: a Pause pressed meanwhile waits for it (`exit_guard::Limits`).
        let was = PROGRESS.busy(true);
        self.resume_moment();
        PROGRESS.busy(was);
    }

    /// The state the Cabinet's TV run handed over (`showcase`): loaded instead of a fresh start, for a game that nobody has
    /// played (asked again here, with the game's moments held: a save may have come since). False: the usual start, and no
    /// still hold.
    fn continue_showcase(&mut self, state: &Path) -> bool {
        let (system, rom) = (self.video_src.0.clone(), self.video_src.1.clone());
        let core_so = std::env::args_os().nth(1).map(PathBuf::from).unwrap_or_default();
        let outcome = if self.active_patches.is_empty() {
            pocket_ui::showcase::continue_from(&mut self.core, &data_dir(), &system, &rom, &core_so, state, Duration::from_millis(1500))
        } else {
            Err(pocket_ui::fsutil::log_line("it plays with a patch").into())
        };
        match outcome {
            Ok(()) => {
                println!("showcase: continued from the TV");
                // As after a resume: achievements and rewind start from this moment.
                if let Some(a) = self.cheevos.as_mut() {
                    a.reset();
                }
                self.ex.rewind.clear();
                true
            }
            Err(e) => {
                println!("showcase: not continued: {e}");
                self.without_showcase(state);
                if self.core.needs_fresh() {
                    self.start_fresh(Again::Refused);
                    return true;
                }
                false
            }
        }
    }

    /// This start doesn't go on from the TV: no still hold and no soft sound for it.
    fn without_showcase(&mut self, state: &Path) {
        pocket_ui::showcase::clear(&[state]);
        self.hold_pause = false;
        self.fade_in = Default::default();
    }

    fn resume_moment(&mut self) {
        if self.video_src.0=="nds" {
            if let Some(mark)=std::env::var(pocket_ui::ds::LEGACY_MARK_ENV).ok()
                .and_then(|json|serde_json::from_str::<pocket_ui::frozen::Mark>(&json).ok()) {
                pocket_ui::ds::retain_legacy_mark(&self.states,if self.core.name=="DSperate" {"dsperate"} else {"melondsds"},&mark);
            }
        }
        // armGBA's moments and the other Game Boy cores' are apart: the last session's mark goes with its own (`armgba`).
        if pocket_ui::armgba::is_system(&self.video_src.0) {
            if let Some(mark)=std::env::var(pocket_ui::armgba::LAST_MARK_ENV).ok()
                .and_then(|json|serde_json::from_str::<pocket_ui::frozen::Mark>(&json).ok()) {
                pocket_ui::armgba::retain_mark(&self.video_src.0,&self.states,&running_core_id(),&mark);
            }
        }
        // "Before load" of a session that didn't end with a Quit (a crash) is gone with it. A Load sent before this
        // (deferred) resume may have one on its way: it lands first, then goes.
        self.drain_state_writes();
        slots::clear_undo(&self.states);
        self.undo_mem = None;
        // A on the Cabinet's playing TV: the game goes on from where the TV was (`showcase`), where a start may go on from
        // anything at all.
        let mut from_tv = std::env::var_os(pocket_ui::showcase::STATE_ENV).map(PathBuf::from);
        use pocket_ui::frozen::{SKIP_RESUME_ENV, START_OVER_ENV, WITHOUT_CONTINUE_ENV};
        if self.hardcore() || [SKIP_RESUME_ENV, START_OVER_ENV, WITHOUT_CONTINUE_ENV].iter().any(|k| std::env::var_os(k).is_some()) {
            if let Some(state) = from_tv.take() {
                self.without_showcase(&state);
            }
        }
        if self.hardcore() {
            self.start_hardcore();
            return;
        }
        let path = slots::auto_path(&self.states);
        // A moment set aside while every slot was taken goes into the first free one.
        self.session.arrive();
        // A line from the shelf about this start (`frozen::at_launch`).
        let note = pocket_ui::ds::note_for_current(&self.states, if self.core.name=="DSperate" {"dsperate"} else {""})
            .map(str::to_string)
            // Switched between armGBA and another core: where the other moments are (`armgba::note_for`).
            .or_else(|| pocket_ui::armgba::is_system(&self.video_src.0).then(|| pocket_ui::armgba::note_for(&self.states, &running_core_id())).flatten())
            .or_else(|| std::env::var(pocket_ui::frozen::NOTE_ENV).ok().filter(|n| !n.is_empty()));
        if let Some(note) = &note {
            self.hud.note(note);
        }
        if std::env::var_os(pocket_ui::frozen::SKIP_RESUME_ENV).is_some() {
            if self.hold_still {
                self.hold = false;
            }
            // The moment of another file or emulator: not this start's, and kept where no later Quit removes it.
            let aside = self.session.set_all_aside();
            println!("not resumed: {} is not for this file; set aside: {aside:?}", path.display());
            match (aside, &note) {
                (Some(a), Some(note)) => self.note_aside(note, a),
                (Some(a), None) => self.hud.note(pocket_ui::frozen_phone::aside_line_handheld(a)),
                (None, _) => {}
            }
            return;
        }
        // The pause menu's From the start, with core options that need a new start (`core_reload`): this process is that start.
        // The moment stays on the card until the next Quit replaces it, as when `restart` starts over in the running core.
        if let Some(how) = std::env::var_os(pocket_ui::frozen::START_OVER_ENV) {
            self.hold = false;
            // The start before this one met a moment the core refused: whatever is left of it isn't gone on from either.
            if how == Again::Refused.word() {
                let aside = self.session.set_all_aside();
                println!("a new start after a refused moment; set aside: {aside:?}");
                return;
            }
            self.session.leave();
            println!("started over in a new start: {} stays until the next quit", path.display());
            return;
        }
        // pocket-ui asked and the player chose to play without the Continue that can't be protected now: nobody loads it.
        if std::env::var_os(pocket_ui::frozen::WITHOUT_CONTINUE_ENV).is_some() {
            self.hold = false;
            self.session.without();
            println!("not resumed: {} can't be protected, it stays", path.display());
            return;
        }
        if from_tv.is_some_and(|state| self.continue_showcase(&state)) {
            return;
        }
        let boot = self.boot();
        let resumed = self.core.resume(&mut self.session, &boot);
        if resumed != Resume::Handed {
            self.resumed(resumed);
        }
    }

    /// What became of the start's moment. Nothing about it is told or shown before.
    fn resumed(&mut self, resumed: Resume) {
        let path = slots::auto_path(&self.states);
        // The shelf's look was fine and the card says no now. Whether the game goes on without the moment is the player's to say.
        if let Some(question) = pocket_ui::frozen::ask(resumed, self.session.blocked()) {
            println!("not resumed: {} can't be protected, it stays", path.display());
            fail(&question);
        }
        // A stale preview can outlive its state, or the core can refuse it / keep a newer battery save. A reminder
        // hold is only for a successfully continued moment, never a fresh boot behind an invisible card.
        if self.hold_still && !matches!(resumed, Resume::Resumed | Resume::ResumedAgain) {
            self.hold = false;
        }
        if matches!(resumed, Resume::Resumed | Resume::ResumedAgain) {
            if let Some(a) = self.cheevos.as_mut() {
                a.reset();
            }
        }
        // A hardware core resumes some 30 frames in (`resume_in`), by when rewind has recorded the boot: that history
        // belongs to another timeline, as after a manual load. Also after a state that was undone again.
        if resumed != Resume::NoState {
            self.ex.rewind.clear();
        }
        // Earlier: where this session began is the state it continued from, copied on the writer's thread.
        if matches!(resumed, Resume::Resumed | Resume::ResumedAgain) && self.ex.cfg.timeline {
            // The file it now has: an upgrade's first start takes the older player's raw Auto under its own names.
            if let Some(from) = self.session.origin() {
                self.timeline.submit_copy(&self.states, pocket_ui::timeline::Kind::Started, &from, &slots::preview_path(&slots::auto_root(&from)));
            }
        }
        match resumed {
            Resume::Resumed => println!("loaded {}\nresumed", path.display()),
            Resume::ResumedAgain => {
                println!("loaded {}\nresumed (once more: the last session ended without an exit save)", path.display());
                // An older moment than the player may expect: said, as on a phone.
                self.hud.note(pocket_ui::frozen_phone::AGAIN);
            }
            Resume::Failed => {
                println!("couldn't resume from {}", path.display());
                // The core refused a moment it could read (another core's, an older version's), or nobody can read it: in a
                // free slot or kept beside them, as on a phone, so no Quit removes it.
                self.aside_from_start(pocket_ui::frozen::REFUSED);
            }
            Resume::SaveIsNewer => {
                println!("not resumed: the battery save is newer than the resume state of {}", path.display());
                // Game Boy consoles share the in-game save between armGBA and the other cores, so a switch makes it newer
                // than a core's own moment as a matter of course: that moment goes into a free slot (Load has it).
                self.aside_from_start("In-game save is newer: not resumed");
            }
            Resume::Unprotected => {
                println!("not resumed: {} can't be protected, it stays", path.display());
                self.hud.note(pocket_ui::frozen_phone::UNPROTECTED);
            }
            Resume::NotReady | Resume::Handed => println!("not resumed: the core isn't ready"),
            Resume::NoState => {}
        }
    }

    /// Why the start didn't go on from its moment, and where that is now.
    fn aside_from_start(&mut self, why: &str) {
        let aside = self.session.put_aside();
        println!("set aside: {aside:?}");
        match aside {
            Some(a) => self.note_aside(why, a),
            None => self.hud.note(why.to_string()),
        }
    }

    /// Continue in Hardcore: the game starts from its in-game save, never from a state (not the Cabinet TV's either). The
    /// moment stays where it is (Load has it once Hardcore is off); a line says why the game didn't continue.
    fn start_hardcore(&mut self) {
        if let Some(state) = std::env::var_os(pocket_ui::showcase::STATE_ENV).map(PathBuf::from) {
            pocket_ui::showcase::clear(&[state.as_path()]);
            self.hold_pause = false;
            self.fade_in = Default::default();
        }
        // The "Where was I?" hold is for a continued moment only.
        if self.hold_still {
            self.hold = false;
        }
        self.session.leave();
        let kept = self.session.has_continue();
        println!("not resumed: hardcore{}", if kept { ", the moment stays" } else { "" });
        if kept {
            self.hud.note(pocket_ui::achievements::hardcore::STARTED_FRESH);
        }
    }

    /// Whether Hardcore's rules hold now: chosen for this game, and its achievements are loading or running
    /// (`Session::hardcore`; one uncontended lock).
    fn hardcore(&self) -> bool {
        self.hardcore && self.cheevos.as_ref().is_none_or(|a| a.hardcore())
    }

    /// Hardcore refuses this (a load, a save, cheats): says so over the game. True when refused.
    fn hardcore_refuses(&mut self, why: &str) -> bool {
        if !self.hardcore() {
            return false;
        }
        println!("hardcore: refused ({why})");
        self.hud.toast(why.to_string());
        true
    }

    /// `hardcore on|off` (pause menu → Achievements): on starts the game again, as RetroAchievements asks (pocket-ui asked
    /// first), and takes the cheats out; off gives states, rewind and cheats back at once.
    fn switch_hardcore(&mut self, on: bool) {
        // Codes that can't be taken back: no Hardcore in this process. The new one starts in it (pocket-ui has kept the choice),
        // from the game's start and with an empty cheat folder.
        if on && self.core.cheats_unclear() {
            println!("hardcore on: with a new start, this one may still have cheats");
            self.start_over();
            return;
        }
        match self.cheevos.as_mut() {
            Some(a) => a.set_hardcore(on),
            // The host tests drive the rules without a session (`hardcore_rules`).
            None if cfg!(test) => {}
            None => {
                println!("hardcore {}: no achievements in this game", if on { "on" } else { "off" });
                return;
            }
        }
        self.hardcore = on;
        println!("hardcore {}", if on { "on" } else { "off" });
        if on {
            let _ = self.core.set_cheats(&[]);
            self.pixel_live.cheats = 0;
            self.start_over();
            self.hud.toast(pocket_ui::achievements::hardcore::RESTARTED);
        } else {
            self.apply_cheats();
            self.hud.toast(pocket_ui::achievements::hardcore::OFF_NOW);
        }
    }

    /// Gives the core the cheats the game has switched on now, and notes what came of it.
    fn apply_cheats(&mut self) -> pocket_ui::cheats::Applied {
        let applied = pocket_ui::cheats::apply(&self.core, &data_dir(), &self.video_src.0, &self.video_src.1);
        println!("cheats: {} on ({:?})", applied.on(), applied.outcome);
        self.note_cheats(applied);
        applied
    }

    fn note_cheats(&mut self, applied: pocket_ui::cheats::Applied) {
        self.pixel_live.cheats = applied.on();
        if applied.outcome == pocket_ui::libretro::CheatsSet::Unclear {
            // Said by the line of this change already.
            let _ = self.core.cheats_turned_unclear();
            self.say_unclear(applied.wanted == 0);
        }
        if applied.on() > 0 && pocket_ui::vfs::cheats_redirected() && pocket_ui::vfs::player_keeps_cheats() {
            self.hud.note(pocket_ui::cheats::OWN_FILE_RESTS);
        }
    }

    /// Tells pocket-ui that only a new start is free of the codes: for when it goes back to the game, and at once with none
    /// switched on, as its menu may be closed by now.
    fn say_unclear(&self, none_wanted: bool) {
        pocket_ui::cheats::say_unclear(Some(exit_receipt::own_pgid()));
        if none_wanted {
            pocket_ui::fast_switch::announce_cheats_stay();
        }
    }

    /// Why a moment wasn't loaded and where it is now, one note (each part translated, the pair isn't a line of the table).
    fn note_aside(&mut self, why: &str, aside: pocket_ui::frozen_phone::Aside) {
        use pocket_ui::i18n::tr;
        self.hud.note(format!("{}. {}", tr(why), tr(&pocket_ui::frozen_phone::aside_line_handheld(aside))));
    }

    /// The state written on every exit and before a sleep, for instant resume. The battery save goes
    /// first, so the state is never older than it (see `Core::resume`).
    /// A battery save that fails (a full or failing card) doesn't hold the state back: it is tried once, and the
    /// state, if it gets written, then holds the newer save (`slots::battery_unsaved`, `Core::resume`).
    fn save_auto(&mut self) -> AutoSaveOutcome {
        // Slot saves still on their way reach the card first (exit, sleep, switch).
        self.drain_state_writes();
        if self.core.saves_blocked() {
            let trouble = pocket_ui::save_trouble::Trouble::Unwritable;
            pocket_ui::save_trouble::report_moment(&error_file(), false, Some(trouble));
            return AutoSaveOutcome { moment: MomentSaved::Failed, battery: Some(trouble) };
        }
        // Written, then read back from the card: what the exit save's receipt confirms (`exit_receipt`). One put there
        // meanwhile (`replaced`: the file share) isn't ours to call older: the new moment gets no "battery unsaved" note
        // for it, or the next start would put this session's older memory over it.
        // Looked at also when the write failed (a cartridge clock that couldn't be written): another file there counts either way.
        let written = self.core.write_sram();
        let on_card = self.core.battery_on_card();
        let replaced = on_card.as_ref().is_err_and(|(_, r)| *r);
        let battery = written.and(on_card.map_err(|(e, r)| {
            eprintln!("battery save: not on the card as written{}: {e}", if r { " (another file there)" } else { "" });
            pocket_ui::save_trouble::Trouble::of(&e)
        }));
        self.album_finish();
        self.note_save_trouble(battery.err().or(self.core.save_trouble()));
        pocket_ui::trace::step("save: battery save checked");
        let path = slots::auto_path(&self.states);
        if self.video_src.0=="nds" {
            let core=if self.core.name=="DSperate" {"dsperate"} else {"melondsds"};
            if let Some(mark)=pocket_ui::frozen::Mark::new_for_patches("pocket-core",core,&self.video_src.1,&self.active_patches,None) {
                pocket_ui::frozen_phone::write_mark(&self.states,&mark);
            }
        }
        // Each Game Boy namespace (armGBA's, the others') and every patched ROM edition knows who made its moment
        // (`frozen`'s `current_mark`), so switching between Original and Patch A/B keeps each Continue intact.
        if pocket_ui::armgba::is_system(&self.video_src.0) || !self.active_patches.is_empty() || !pocket_ui::softpatch::find_all(&self.video_src.1).is_empty() {
            if let Some(mark)=pocket_ui::frozen::Mark::new_for_patches("pocket-core",&running_core_id(),&self.video_src.1,&self.active_patches,None) {
                pocket_ui::frozen_phone::write_mark(&self.states,&mark);
            }
        }
        // Continue's freeze guard: a game that looks stuck keeps the Continue it had (a Quit gives the one this session
        // started from back to Continue, `save_exit`), and the shelf says so. Only when there is one to keep.
        if self.freeze.stuck() && self.session.has_continue() {
            println!("freeze guard: stuck ({}), the Continue stays", self.freeze.line());
            pocket_ui::freeze_guard::note_kept(&save_runtime_file(pocket_ui::freeze_guard::KEPT_FILE), true);
            let outcome = AutoSaveOutcome { moment: MomentSaved::Kept, battery: battery.err().or(self.core.save_trouble()) };
            pocket_ui::save_trouble::report_moment(&error_file(), outcome.quiet(), self.hud.save_trouble);
            return outcome;
        }
        // A core that hasn't been handed its moment yet has played nothing: that moment is still the right one, and asking such
        // a core for a state now can hang it. One that has it and hasn't run on from it yet is no save either way.
        let (moment, trouble) = if self.nothing_played() { (MomentSaved::Untouched, None) } else { self.save_moment(!replaced && self.core.newer_than_card(battery)) };
        let moment = if moment == MomentSaved::Untouched && !self.nothing_played() { MomentSaved::Failed } else { moment };
        match moment {
            MomentSaved::Written => {
                pocket_ui::freeze_guard::note_kept(&save_runtime_file(pocket_ui::freeze_guard::KEPT_FILE), false);
                self.flash_frame_light();
            }
            // The moment didn't reach the card (a full one: a 4 MB state that no longer fits beside an 8 KB battery save), or
            // the card didn't confirm it. The one before it is still there; the player hears of it, over the game and on the
            // shelf after a Quit, instead of finding an older moment at the next start.
            MomentSaved::Failed if trouble.is_some() => self.note_save_trouble(trouble),
            _ => {}
        }
        let outcome = AutoSaveOutcome { moment, battery: battery.err().or(self.core.save_trouble()) };
        if !outcome.quiet() {
            self.hud.note(pocket_ui::save_trouble::MOMENT_FAILED);
        }
        pocket_ui::save_trouble::report_moment(&error_file(), outcome.quiet(), self.hud.save_trouble);
        outcome
    }

    /// The sleep save; `token`: pocket-ui's request (`autosave <token>`), answered in the receipt.
    fn autosave(&mut self, token: Option<u64>) {
        let outcome = self.save_auto();
        if outcome.moment == MomentSaved::Written {
            self.timeline_after_autosave();
        }
        // pocket-ui's sleep (`sleep::autosave_confirmed`): this moment on the card, written and read back. Only a new moment
        // counts (a system without states, a frozen game's kept Continue: no spot of now).
        let verdict = match outcome.moment {
            MomentSaved::Written if outcome.saved() => exit_receipt::Verdict::Saved,
            MomentSaved::Kept => exit_receipt::Verdict::Frozen,
            _ => exit_receipt::Verdict::Failed(outcome.battery.or(self.hud.save_trouble)),
        };
        exit_receipt::write_answer(&exit_receipt::autosave_file(), &exit_receipt::Receipt { pgid: exit_receipt::own_pgid(), verdict, alive: true }, token);
    }

    /// Whether the game's saves reach the card (`pocket_ui::save_trouble`): the line over the game and pocket-ui's
    /// note (the pause menu's line and its question before Quit, the shelf's notice after the game) follow, written
    /// only when that changes.
    fn note_save_trouble(&mut self, now: Option<pocket_ui::save_trouble::Trouble>) {
        if self.hud.save_trouble != now {
            self.hud.save_trouble = now;
            pocket_ui::save_trouble::publish_to(&save_runtime_file(&pocket_ui::save_trouble::file().to_string_lossy()), now);
        }
    }

    /// A state was saved: the screen frame's power light flashes (frames that have one).
    fn flash_frame_light(&mut self) {
        if let Some(gfx) = self.gfx.as_mut() {
            gfx.video.flash_frame_light();
        }
    }

    /// "Before load" ends with the session.
    fn end_undo(&mut self) {
        slots::clear_undo(&self.states);
        self.undo_mem = None;
    }

    /// The exit save for the order `token`. The session goes on as it was until the end is decided (`end_session`).
    fn save_exit_moment(&mut self, token: NonZeroU64) -> AutoSaveOutcome {
        pocket_ui::fast_switch::saving(true);
        // A moment on its way into the core: the core runs on from it first, or never will.
        if self.core.handed() {
            let resumed = self.core.settle_now(&mut self.session);
            self.resumed(resumed);
        }
        // Slot saves still on their way, before the watchdog's clock starts (its fallback picks the newest written one).
        self.drain_state_writes();
        // For the device test of a slow card (`quit::still_saving`): the save takes this much longer.
        if let Some(ms) = std::env::var("POCKET_TEST_SAVE_DELAY_MS").ok().and_then(|m| m.parse().ok()) {
            std::thread::sleep(Duration::from_millis(ms));
        }
        let limit = std::env::var("POCKET_TEST_CORE_STATE_LIMIT_S").ok().and_then(|m| m.parse().ok()).map_or(CORE_STATE_LIMIT, Duration::from_secs);
        // Other cores may legitimately serialize for longer; standalone emulators
        // do not use this path at all. Android's native player is separate too.
        if !self.core.saves_blocked() && self.core.watched() {
            spawn_exit_watchdog(limit, self.session.rescue(), self.boot(), token);
        }
        let outcome = self.save_auto();
        CORE_CALLS.stop();
        pocket_ui::fast_switch::saving(false);
        outcome
    }

    /// The battery save alone, confirmed on the card: Continue is off, or the player gives the rest up.
    fn save_battery(&mut self) -> Option<pocket_ui::save_trouble::Trouble> {
        pocket_ui::fast_switch::saving(true);
        self.drain_state_writes();
        let battery = self.core.write_sram().and_then(|()| self.core.battery_on_card().map_err(|(e, _)| pocket_ui::save_trouble::Trouble::of(&e)));
        self.album_finish();
        let trouble = battery.err().or(self.core.save_trouble());
        self.note_save_trouble(trouble);
        pocket_ui::fast_switch::saving(false);
        trouble
    }

    /// The end of a session that someone asked for: what has to be saved for that `order`, once, and the answer
    /// (`exit_receipt`). True when the process goes on to end. False when the save isn't confirmed and the order was a wish: the
    /// game stays, paused, everything as it was, and waits for the player (`stays`).
    fn end_session(&mut self, order: Order) -> bool {
        use exit_receipt::Verdict;
        let token = order.token.unwrap_or_else(exit_receipt::new_token);
        // Asked again because the answer didn't arrive: the same one, without another try.
        if let Some((_, verdict)) = self.stayed.filter(|(t, _)| *t == token) {
            self.stays(order, token, verdict);
            return false;
        }
        let trouble = |app: &App, o: AutoSaveOutcome| Verdict::Failed(o.battery.or(app.hud.save_trouble));
        let verdict = match order.kind {
            // A new start would lose what was played since the last in-game save: nothing is written, the game stays.
            Quit::Relaunch if self.hardcore() || self.core.saves_blocked() || !self.core.has_states() => Verdict::Failed(self.hud.save_trouble),
            Quit::SkipResume => self.save_battery().map_or(Verdict::Saved, |t| Verdict::Failed(Some(t))),
            Quit::Discard => {
                self.save_battery();
                Verdict::Discarded
            }
            _ => {
                let o = self.save_exit_moment(token);
                match o.moment {
                    MomentSaved::Kept => Verdict::Frozen,
                    // A new start of the same game has to come back to a moment: there is none.
                    MomentSaved::Untouched | MomentSaved::Unavailable if order.kind == Quit::Relaunch => trouble(self, o),
                    MomentSaved::Untouched if o.battery.is_none() => Verdict::Unplayed,
                    _ if o.saved() => Verdict::Saved,
                    // Why, as far as the player can act on it (the line over the game says the same).
                    _ => trouble(self, o),
                }
            }
        };
        let done = matches!(verdict, Verdict::Saved | Verdict::Discarded | Verdict::Unplayed);
        if !done && !order.kind.ends_anyway() {
            self.stays(order, token, verdict);
            return false;
        }
        // The end is decided: only now anything of the session is cleared away.
        match (order.kind, verdict) {
            (Quit::SkipResume, _) if !self.core.saves_blocked() => {
                // The stall guard doesn't bring back what this Quit parks.
                *RESCUE.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.session.park_for_load();
            }
            // A stuck game (`freeze_guard`), or a save the player gave up: the Continue this session started from is the next
            // start's again.
            (_, Verdict::Frozen | Verdict::Discarded) => self.session.give_back(),
            _ => {}
        }
        if verdict != Verdict::Unplayed {
            self.end_undo();
        }
        if order.kind == Quit::ForSwitch && verdict == Verdict::Saved && order.token.is_some() {
            pocket_ui::fast_switch::request();
        }
        exit_receipt::write_exit(&exit_receipt::file(), &exit_receipt::Receipt { pgid: exit_receipt::own_pgid(), verdict, alive: false }, token);
        true
    }

    /// The game stays after `order`: paused for pocket-ui's question, or, with nobody to ask it, going on with a line about it.
    fn stays(&mut self, order: Order, token: NonZeroU64, verdict: exit_receipt::Verdict) {
        println!("exit save not confirmed ({verdict:?}): the game stays");
        self.stayed = Some((token, verdict));
        pocket_ui::fast_switch::saving(false);
        // Paused for real now: a Hardcore pause still waiting (`pause_wait`) would take the next `resume` for itself and
        // leave the game paused after Keep playing.
        self.pause_wait = false;
        exit_receipt::write_exit(&exit_receipt::file(), &exit_receipt::Receipt { pgid: exit_receipt::own_pgid(), verdict, alive: true }, token);
        // The pipe's word counts also where the answer couldn't be written.
        if pocket_ui::fast_switch::announce_stays(token) || self.paused || order.token.is_some() {
            self.paused = true;
            self.paused_at.get_or_insert_with(Instant::now);
            self.timeline.stop();
            self.core.boot_rests();
        } else if let Some(a) = &self.audio {
            a.pause(false);
        }
    }

    fn save_slot(&mut self, slot: usize) {
        if self.hardcore_refuses(pocket_ui::achievements::hardcore::NO_SAVE) {
            return;
        }
        if self.core.saves_blocked() {
            self.hud.toast(slots::transaction::RECOVERY_MESSAGE);
            return;
        }
        if self.still_starting() {
            return;
        }
        // The serialize here; the preview, the file and its sync on the writer's thread (`state_writer`): a 40 MB PSP
        // state held the game for 10 s on the Brick. The toast follows when it is on the card (`state_write_results`).
        let t0 = Instant::now();
        let path = slots::state_path(&self.states, slot);
        match self.take_state() {
            Ok(state) => {
                let preview = self.last_frame.clone().or_else(|| self.hw_snapshot());
                println!("save slot {}: state taken ({} KB, {:.0} ms on the game thread)", slot + 1, state.len() / 1024, t0.elapsed().as_secs_f32() * 1000.0);
                self.state_writer.submit(pocket_ui::state_writer::Job { path, state, preview, slot });
            }
            Err(_) => self.slot_saved(slot, false),
        }
    }

    /// "Before load" for a Load: what runs now is taken here, on the game thread (as for a slot save), kept in memory
    /// (`undo_mem`) and written to `undo` by the writer thread, so the Load doesn't wait for the card (Brick 30.11.2026:
    /// a Load right after a Save held a PSP game 14.5 s, the synchronous Before load 5-10 s of it). The Load goes on
    /// only with these bytes in hand (`undo_mem`): it can always be undone. False: the core handed over no state.
    fn keep_before_load(&mut self, undo: &Path) -> bool {
        if !self.core.has_states() {
            return false;
        }
        let t0 = Instant::now();
        let Ok(state) = self.take_state() else { return false };
        let preview = self.last_frame.clone().or_else(|| self.hw_snapshot());
        println!("before load: state taken ({} KB, {:.0} ms on the game thread)", state.len() / 1024, t0.elapsed().as_secs_f32() * 1000.0);
        self.state_writer.submit(pocket_ui::state_writer::Job { path: undo.to_path_buf(), state: state.clone(), preview, slot: pocket_ui::state_writer::BEFORE_LOAD });
        self.undo_mem = Some(state);
        true
    }

    /// Slot saves still on their way reach the card before a Load, the exit, sleep or a switch reads or ends anything.
    /// Each write that lands meanwhile is progress for the stall guard (a Load behind a 10 s PSP save is no hung game).
    /// Their toasts follow at once (also of saves that finished just before); returns the slot files whose newest save
    /// failed.
    fn drain_state_writes(&mut self) -> Vec<PathBuf> {
        self.state_writer.wait_noting(|| PROGRESS.progressed());
        self.state_write_results()
    }

    /// "Saved to slot 3" with the frame's power light, or why not.
    fn slot_saved(&mut self, slot: usize, ok: bool) {
        if ok {
            self.flash_frame_light();
        }
        self.hud.toast(if ok {
            format!("Saved to slot {}", slot + 1)
        } else if !self.core.has_states() {
            // ScummVM / PC-98: the game's own saves (`hostsys::HostSystem::no_states` / `state_policy::core_no_states`).
            hostsys::find(&self.video_src.0)
                .and_then(|h| h.no_states)
                .or_else(|| pocket_ui::state_policy::core_no_states(&running_core_id()))
                .unwrap_or("This emulator has no save states")
                .to_string()
        } else {
            format!("Couldn't save slot {}", slot + 1)
        });
    }

    /// The slot saves the writer thread finished since the last frame (`save_slot`); returns the files whose newest
    /// save among them failed (a later one that got through clears an earlier failure).
    fn state_write_results(&mut self) -> Vec<PathBuf> {
        let mut failed: Vec<PathBuf> = Vec::new();
        for done in self.state_writer.finished() {
            // "Before load" (`keep_before_load`): no slot toast. On the card, its copy here goes unless a newer one
            // follows; not written, the copy here stays Before load (Load reads it from here).
            if done.slot == pocket_ui::state_writer::BEFORE_LOAD {
                match &done.result {
                    Ok(()) => {
                        println!("saved {} ({} KB, {:.0} ms on the writer thread)", done.path.display(), done.bytes / 1024, done.ms);
                        if !self.state_writer.pending(&done.path) {
                            self.undo_mem = None;
                        }
                    }
                    Err(e) => eprintln!("not saved {}: {e} (Before load kept in memory for this session)", done.path.display()),
                }
                continue;
            }
            failed.retain(|p| *p != done.path);
            self.slot_failed.retain(|(p, _)| *p != done.path);
            match &done.result {
                Ok(()) => println!("saved {} ({} KB, {:.0} ms on the writer thread)", done.path.display(), done.bytes / 1024, done.ms),
                Err(e) => {
                    eprintln!("not saved {}: {e}", done.path.display());
                    failed.push(done.path.clone());
                    self.slot_failed.push((done.path.clone(), done.slot));
                }
            }
            self.slot_saved(done.slot, done.result.is_ok());
        }
        failed
    }

    fn load_slot(&mut self, slot: usize) {
        if self.load_state_file(&slots::state_path(&self.states, slot), &format!("slot {}", slot + 1)) {
            if let Ok(n) = u8::try_from(slot + 1) {
                pocket_ui::states::set_last_loaded(&data_dir(), &self.video_src.0, &self.save_stem(), pocket_ui::states::Target::Slot(n));
            }
        }
    }

    /// The auto state (or the one this session was resumed from) or "Before load": `load auto`, `load undo`.
    fn load_named(&mut self, name: &str) {
        let set = pocket_ui::states::StateSet::pocket_core(&self.states);
        let (target, label) = match name {
            "auto" => (pocket_ui::states::Target::Auto, "the auto state"),
            "prev" => (pocket_ui::states::Target::Prev, "the previous quit"),
            _ => (pocket_ui::states::Target::Undo, "the state before the load"),
        };
        // Before load still on its way to the card, or not written: its copy here (`undo_mem`).
        let path = set.path(target).map(Path::to_path_buf)
            .or_else(|| (target == pocket_ui::states::Target::Undo && self.undo_mem.is_some()).then(|| slots::undo_path(&self.states)));
        match path {
            Some(path) => {
                if self.load_state_file(&path, label) {
                    pocket_ui::states::set_last_loaded(&data_dir(), &self.video_src.0, &self.save_stem(), target);
                }
            }
            // "There is no auto state": the label without its article.
            None => self.hud.toast(format!("There is no {}", label.trim_start_matches("the "))),
        }
    }

    /// Loads a state file, after keeping what is running now as "Before load" (a Load can be undone, whatever it
    /// brings back; loading "Before load" itself swaps the two, the file being read first). Returns true on success.
    fn load_state_file(&mut self, path: &Path, label: &str) -> bool {
        // Another moment: what stood still before says nothing about it (`freeze_guard`).
        self.freeze.forget();
        // Every Load comes here: a slot, Where I quit, Before load, Earlier, the shortcut.
        if self.hardcore_refuses(pocket_ui::achievements::hardcore::NO_LOAD) {
            return false;
        }
        if self.still_starting() {
            return false;
        }
        // A slot saved a moment ago may still be on its way to the card: the load reads the new one. When that save
        // failed, the player hears so first ("Couldn't save slot 2") and the older state is not loaded behind it.
        // Also when a frame already showed that toast: the first Load after a failed save says so
        // again and loads nothing; pressing Load once more is the player's choice of the older state.
        // Before load read from its copy here (`undo_mem`) needs no wait for its own write: the
        // new Before load queues behind it, so the files still land in order.
        let undo = slots::undo_path(&self.states);
        let from_memory = path == undo && self.undo_mem.is_some();
        if !from_memory && self.drain_state_writes().iter().any(|p| p == path) {
            self.slot_failed.retain(|(p, _)| p != path);
            return false;
        }
        if let Some(i) = self.slot_failed.iter().position(|(p, _)| p == path) {
            let (_, slot) = self.slot_failed.remove(i);
            self.slot_saved(slot, false);
            return false;
        }
        self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
        // Where I quit gets its mark first, as at a start: another program's Auto could be there by now.
        let handover = match self.session.before_load(path) {
            Ok(h) => h,
            Err(why) => {
                eprintln!("not loaded {}: {why}", path.display());
                self.hud.note(pocket_ui::frozen_phone::UNPROTECTED);
                return false;
            }
        };
        // The state to load: Before load's copy here while it is the newest (`undo_mem`), else the file (also in a
        // recovery, an older Before load file must not stand in for the copy here).
        let data = match self.undo_mem.as_ref() {
            Some(mem) if from_memory => Ok(mem.clone()),
            _ => pocket_ui::state_file::read(path),
        };
        // A recovery's load keeps no "Before load" (the moment before it can't be saved).
        let keeps_undo = !self.core.saves_blocked();
        let loaded = if self.core.saves_blocked() {
            match data {
                Err(_) => slots::Loaded::Unreadable,
                Ok(bytes) if self.core.load_state(&bytes).is_ok() => {
                    self.core.block_saves(false);
                    slots::Loaded::Loaded
                }
                Ok(_) => slots::Loaded::RecoveryRequired,
            }
        } else {
            match data {
                Err(_) => slots::Loaded::Unreadable,
                Ok(data) => {
                    let kept = self.keep_before_load(&undo);
                    slots::load_bytes_keeping_undo(
                        &data,
                        self.undo_mem.as_deref().filter(|_| kept),
                        |data| self.core.load_state_reached(data),
                        |before| self.core.load_state_reached(before),
                    )
                }
            }
        };
        handover.done(matches!(loaded, slots::Loaded::Loaded));
        let mut ok = false;
        let msg = match loaded {
            slots::Loaded::Unreadable => {
                // "Slot 3 is empty", "The auto state is empty": the label starts the sentence.
                let mut what = label.to_string();
                if let Some(first) = what.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                self.hud.toast(format!("{what} is empty"));
                return false;
            }
            slots::Loaded::UndoUnavailable => {
                self.hud.toast(pocket_ui::save_trouble::UNDO_FAILED);
                return false;
            }
            slots::Loaded::Loaded => {
                ok = true;
                println!("loaded {}", path.display());
                self.loaded_with_undo = keeps_undo;
                // Achievements start again from waiting: the loaded moment itself can't unlock anything.
                if let Some(a) = self.cheevos.as_mut() {
                    a.reset();
                }
                // The history before the load belongs to another timeline.
                self.ex.rewind.clear();
                format!("Loaded {label}")
            }
            slots::Loaded::RecoveryRequired => {
                self.require_recovery();
                let why = slots::transaction::RECOVERY_MESSAGE;
                eprintln!("couldn't load {}: {why}", path.display());
                why.into()
            }
            // The core may have put part of the state in place (its battery save among it) before it gave up
            // and `load_keeping_undo` went back to the moment just written as "Before load".
            slots::Loaded::Refused(why) => {
                println!("couldn't load {}: {why}", path.display());
                format!("Couldn't load {label}: {why}")
            }
        };
        self.hud.toast(msg);
        ok
    }

    /// The pause menu's Load → From the start: the game begins again, nothing else. Its own saves stay, and so does the
    /// moment on disk until the next Save & quit replaces it, as when you play on.
    fn start_over(&mut self) {
        self.freeze.forget();
        if self.core.saves_blocked() {
            self.hud.toast(slots::transaction::RECOVERY_MESSAGE);
            return;
        }
        self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
        if self.core.watched() {
            self.start_fresh(Again::Over);
            return;
        }
        self.core.restart();
        println!("started over");
        if let Some(a) = self.cheevos.as_mut() {
            a.reset();
        }
        // The history before belongs to another timeline.
        self.ex.rewind.clear();
        self.hud.toast("From the start. Save & quit replaces the waiting moment");
    }

    /// A state of Earlier (`load earlier3 <time>`). `listed` is the file's time as the pause menu listed it: a state
    /// replaced since (by a pause's own capture, `timeline_quiet`) is not loaded in its place. What runs now becomes
    /// Before load, as for every Load (`load_state_file`).
    fn load_earlier(&mut self, name: &str, listed: Option<u64>) {
        use pocket_ui::timeline;
        // Slot saves on their way reach the card before the listed time is checked, not between the check and the
        // read (a pause capture could replace the file while Load waited for a slot save).
        let _ = self.drain_state_writes();
        match timeline::to_load(&self.states, name, listed) {
            Ok(e) => {
                let label = timeline::load_label(&e, pocket_ui::recents::now_secs());
                self.load_state_file(&e.path, &label);
            }
            Err(why) => self.hud.toast(why),
        }
    }

    /// Earlier (`pocket_ui::timeline`), once a refresh of play: counts the play, and every 5 minutes of it takes a
    /// state here when the serialize fits into the refresh (`Timeline::moment`, the cost guard); otherwise the next
    /// pause takes it (`timeline_quiet`), or a sleep's resume state is copied (`timeline_after_autosave`).
    /// `serialized`: rewind had the core write a state in this refresh.
    fn timeline_play(&mut self, serialized: bool) {
        if !self.ex.cfg.timeline || self.bench.is_some() {
            self.timeline.stop();
            return;
        }
        self.timeline.play(Instant::now());
        if !self.timeline.due() {
            return;
        }
        PROGRESS.work(|| self.timeline_play_due(serialized));
    }

    fn timeline_play_due(&mut self, serialized: bool) {
        // ScummVM and the like: nothing to keep (asked only every 5 minutes).
        if !serialized && !self.core.has_states() {
            self.timeline.skip();
            return;
        }
        let hw = self.hw_rendered();
        // What a serialize of this core costs, if run-ahead or rewind measured it already.
        let measured = self.ex.ahead.serialize_ms().or_else(|| self.ex.rewind.serialize_ms());
        let period_ms = self.period.as_secs_f32() * 1000.0;
        let core = &self.core;
        if self.timeline.moment(hw, measured, || core.state_size(), period_ms) == pocket_ui::timeline::Moment::InPlay {
            if serialized {
                // Two in one refresh would cost a picture: the next one is Earlier's, and rewind leaves it out.
                self.ex.rewind.skip_next();
            } else {
                self.timeline_capture(pocket_ui::timeline::Moment::InPlay);
            }
        }
    }

    /// A state Earlier left for a pause is taken a second into the pause menu, once the menu has listed the states;
    /// not while a command waits (a Quit or a Load goes first).
    fn timeline_quiet(&mut self) {
        let menu_up = self.paused_at.is_some_and(|t| t.elapsed() >= pocket_ui::timeline::QUIET_AFTER);
        if !self.core.saves_blocked() && menu_up && self.early.is_none() && !self.sleeping && self.ex.cfg.timeline && self.bench.is_none() && self.timeline.due() {
            PROGRESS.work(|| self.timeline_capture(pocket_ui::timeline::Moment::Quiet));
        }
    }

    /// A sleep wrote the resume state: when Earlier waits for a state, that one is copied (no second serialize).
    fn timeline_after_autosave(&mut self) {
        let auto = slots::auto_path(&self.states);
        if self.ex.cfg.timeline && self.bench.is_none() && self.timeline.due() && auto.exists() {
            self.timeline.submit_copy(&self.states, pocket_ui::timeline::Kind::Every, &auto, &slots::preview_path(&auto));
        }
    }

    /// Takes a state for Earlier: the serialize here, the rest on the writer's thread.
    fn timeline_capture(&mut self, at: pocket_ui::timeline::Moment) {
        // In play never with frames in between that nobody sees; the next refresh is soon enough.
        if !self.core.may_report() || at == pocket_ui::timeline::Moment::InPlay && !self.core.state_ready() {
            return;
        }
        let t0 = Instant::now();
        let Some(state) = self.core.save_state() else {
            self.timeline.failed();
            return;
        };
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        // A 3D core leaves no frame in memory: read back from the GPU, in a pause only (never in play, see `moment`).
        let picture = match self.last_frame.clone() {
            Some(f) => Some(f),
            None if at == pocket_ui::timeline::Moment::Quiet => self.hw_snapshot(),
            None => None,
        };
        println!("earlier: state taken {} ({} KB, serialize {ms:.2} ms)", if at == pocket_ui::timeline::Moment::InPlay { "in play" } else { "in a pause" }, state.len() / 1024);
        self.timeline.submit_state(&self.states, state, picture, ms, at);
    }

    /// Makes `slot` the one for Save, Load and the hotkeys; remembered for the next session.
    fn set_slot(&mut self, slot: usize) {
        self.slot = slot;
        slots::set_current(&data_dir(), &self.video_src.0, &self.save_stem(), slot);
    }

    fn save_stem(&self) -> String {
        pocket_ui::softpatch::save_stem(&self.video_src.1, &self.active_patches)
    }

    fn stem(&self) -> String {
        self.video_src.1.file_stem().and_then(|s| s.to_str()).unwrap_or("game").to_string()
    }

    fn hotkey(&mut self, action: Action) {
        match action {
            Action::Save => self.save_slot(self.slot),
            Action::Load => {
                // HOME + L1 sits one button from HOME + R1: a load by the shortcut says how to go back (0.9 #7).
                self.loaded_with_undo = false;
                self.load_slot(self.slot);
                if self.loaded_with_undo {
                    self.hud.note(slots::quick_loaded(self.slot));
                }
            }
            Action::SlotPrev | Action::SlotNext => {
                self.set_slot(slots::step(self.slot, if action == Action::SlotNext { 1 } else { -1 }));
                let path = slots::state_path(&self.states, self.slot);
                let state = if path.exists() || self.state_writer.pending(&path) { "" } else { " (empty)" };
                self.hud.toast(format!("Slot {}{state}", self.slot + 1));
            }
            Action::ToggleFastForward => {
                self.ex.ff_on = !self.ex.ff_on;
                let speed = self.ex.cfg.fast_forward.label();
                println!("fast-forward {} ({speed})", if self.ex.ff_on { "on" } else { "off" });
            }
            Action::Screenshot => self.screenshot(),
            // Off → FPS → FPS + sensors (→ Pixel Path with the pause menu's Pixel Path on) → Off, for this game until it
            // quits or the option changes.
            Action::NextOverGame => {
                self.ex.over_game = self.ex.over_game.step(1, pocket_ui::over_game::pixel_path_offered(&data_dir()));
                self.update_strip();
                self.hud.toast(format!("Over the game: {}", self.ex.over_game.label()));
            }
            Action::SwitchLook => {
                if !pocket_ui::kids::Config::load(&data_dir()).on {
                    let cur_sharp = pocket_ui::pixel_path::sharpness_value(self.video.sharpness);
                    let cur_eff = pocket_ui::pixel_path::effect_value(self.video.effect);
                    let (next, sharp, eff) = pocket_ui::look::next_shortcut_for(cur_sharp, cur_eff, Some(&self.video_src.0), pocket_ui::look::small_gpu());
                    self.video.set("sharpness", sharp);
                    self.video.set("effect", eff);
                    #[cfg(feature = "brick")]
                    {
                        self.brick_picture.changed("sharpness", sharp);
                        self.brick_picture.changed("effect", eff);
                    }
                    self.hud.toast(format!("Look: {}", next.label()));
                }
            }
        }
    }

    /// Each frame: the album's camera gets its picture when it found a moment, and a copy every 2 s is kept for it.
    fn album_frame(&mut self) {
        let Some(cam) = self.album.as_ref() else { return };
        if !cam.armed() {
            return;
        }
        let now = Instant::now();
        if cam.wants_picture() {
            if let Some(p) = self.album_picture(now) {
                cam.picture(p);
            }
        }
        // A photo was kept: with Photos of big moments on Also in play (Off by default: the photo slides into the case on the
        // way back instead), the flash, a soft shutter (Settings → Sounds) and the photo out of the screen's edge.
        if self.album_moment {
            cam.set_screen(self.view.1 as i32);
        }
        if let Some(stages) = cam.take_moment().filter(|_| self.album_moment) {
            self.hud.eject(stages);
            let rate = self.core.av.timing.sample_rate;
            if self.chime_gain > 0.0 && rate > 0.0 {
                self.chime.start_samples(pocket_ui::ui_sound::synth_at(pocket_ui::ui_sound::Sound::Shutter, rate as u32), self.chime_gain);
            }
        }
        self.album_keep(now);
    }

    /// A copy of the picture every 2 s, the last few, for the moment's photo (`album_picture`).
    fn album_keep(&mut self, now: Instant) {
        if self.album_ring.back().is_none_or(|(t, _)| now.duration_since(*t) >= Duration::from_secs(2)) {
            #[cfg(feature = "brick")]
            let gpu = self.brick_gles.as_mut().and_then(|h| h.keep()).map(Kept::Gpu);
            #[cfg(not(feature = "brick"))]
            let gpu = None;
            if let Some(k) = gpu.or_else(|| self.last_frame.clone().map(Kept::Frame)) {
                self.album_ring.push_back((now, k));
                while self.album_ring.len() > 5 {
                    self.album_ring.pop_front();
                }
            }
        }
    }

    /// The picture for a moment: the game as it was about 4 s before (before its save menu opened), else the oldest
    /// kept, else the picture now (a 3D core's is read back from the GPU).
    fn album_picture(&self, now: Instant) -> Option<pocket_ui::album::Picture> {
        let kept = self.album_ring.iter().rev().find(|(t, _)| now.duration_since(*t) >= Duration::from_secs(4)).or(self.album_ring.front());
        kept.and_then(|(_, k)| self.kept_frame(k)).or_else(|| self.last_frame.clone()).or_else(|| self.hw_snapshot()).map(pocket_ui::album::Picture::Frame)
    }

    /// A kept picture as a frame (one copied on the GPU, the Brick's direct way, read back now).
    fn kept_frame(&self, k: &Kept) -> Option<Frame> {
        match k {
            Kept::Frame(f) => Some(f.clone()),
            #[cfg(feature = "brick")]
            Kept::Gpu(slot) => self.brick_gles.as_ref()?.kept(*slot),
        }
    }

    /// The game ends (or sleeps): the camera compares the save written now and keeps its photo before the process goes.
    fn album_finish(&self) {
        let Some(cam) = self.album.as_ref() else { return };
        let now = Instant::now();
        cam.finish(self.core.sram_written(), || self.album_picture(now), Duration::from_millis(1500));
    }

    /// HOME + A: the core's last frame, at its own size, to `pocket_ui::screenshot`'s folder. This thread copies the
    /// frame (a 3D core's is read back from the GPU first, as for a state's preview) and goes on; a thread of its own
    /// converts, encodes and writes it. The toast comes when the file is in place (`screenshot_results`).
    fn screenshot(&mut self) {
        use pocket_ui::screenshot::{self as shot, Failure, Source};
        let Some(frame) = self.last_frame.clone().or_else(|| self.hw_snapshot()) else {
            self.hud.toast(Failure::NoPicture.toast());
            return;
        };
        if self.shots.is_none() {
            let (tx, done) = std::sync::mpsc::channel();
            match shot::Saver::start(shot::dir(), move |outcome| {
                let _ = tx.send(outcome);
            }) {
                Ok(saver) => self.shots = Some(Shots { saver, done }),
                Err(e) => {
                    eprintln!("screenshot: no thread: {e}");
                    self.hud.toast(Failure::Other.toast());
                    return;
                }
            }
        }
        let req = shot::Request { system: self.video_src.0.clone(), game: self.stem(), stamp: shot::Stamp::now(), source: Source::Frame(frame) };
        if self.shots.as_ref().is_some_and(|s| !s.saver.submit(req)) {
            // The last one is still being written: this press is dropped, quietly.
            println!("screenshot: busy, press ignored");
        }
    }

    /// What the screenshot thread finished since the last frame: "Screenshot saved" with a quiet shutter (when
    /// Settings > Sounds is on), or why not.
    fn screenshot_results(&mut self) {
        use pocket_ui::screenshot::Outcome;
        let Some(shots) = self.shots.as_ref() else { return };
        for outcome in shots.done.try_iter().collect::<Vec<_>>() {
            match outcome {
                Outcome::Saved(_) => {
                    self.hud.toast("Screenshot saved");
                    let rate = self.core.av.timing.sample_rate;
                    if self.chime_gain > 0.0 && rate > 0.0 {
                        self.chime.start_samples(pocket_ui::ui_sound::synth_at(pocket_ui::ui_sound::Sound::Shutter, rate as u32), self.chime_gain);
                    }
                }
                Outcome::Failed(why) => self.hud.toast(why.toast()),
            }
        }
    }

    /// The settings of this console/game, read again after the menu saved or restored them: picture,
    /// extras, core options and controls.
    fn reload_settings(&mut self) {
        #[cfg(feature = "brick")] self.brick_picture.reload();
        self.video = VideoSettings::load(&data_dir(), &self.video_src.0, &self.video_src.1);
        pocket_ui::audio::set_mono(pocket_ui::settings::mono_audio(&data_dir()));
        pocket_ui::audio::set_night_step(load_reconciled_night_step(&data_dir()));
        pocket_ui::audio::set_headphone_pause(pocket_ui::settings::headphone_pause(&data_dir()));
        let settings = GameSettings::load(&data_dir(), &self.video_src.0, &self.video_src.1);
        self.mapping = Mapping::from_values(&self.video_src.0, &settings.values);
        let mut saved = core_options::saved_from(&settings.values);
        // Options → Picture → Widescreen (`dc_widescreen`) stays over RetroArch's values here too, as at the start: a
        // reload (Restore defaults) never brings back an imported widescreen switch the row turned off.
        let core = std::env::args().nth(1).map(|p| core_options::core_id(Path::new(&p))).unwrap_or_default();
        let (_, ws) = pocket_ui::dc_widescreen::for_start(&self.video_src.0, &core, settings.values.get(pocket_ui::dc_widescreen::KEY).map(String::as_str));
        saved.retain(|(k, _)| !ws.iter().any(|(w, _)| w == k));
        saved.splice(0..0, ws.into_iter().map(|(k, v)| (k.to_string(), v)));
        // OptionSet keeps underlay (Layer 1), curation (Layer 2) and recommended tier/game profiles (Layers 3-4)
        // beneath `saved`, so Restore defaults cleanly returns to recommended values without re-layering RetroArch on top.
        self.core.reload_options(&saved);
        self.ex.apply_settings(pocket_ui::extras::Settings::from_values(&settings.effective()));
        if self.write_snapshot() {
            self.core.take_snapshot_dirty();
        }
    }

    fn status_snapshot(&self, quit: Option<Quit>) -> pocket_ui::core_status::Snapshot {
        pocket_ui::core_status::Snapshot { paused: self.paused, sleeping: self.sleeping, dark: self.dark,
            held: self.hold, quit, slot: self.slot, discs: self.discs, save_trouble: self.hud.save_trouble }
    }

    fn publish_status(&mut self, quit: Option<Quit>) {
        let now = self.status_snapshot(quit);
        let _ = self.status.offer(now);
    }

    /// Runs commands from pocket-ui between frames; returns the order when one asks for the end.
    fn handle_commands(&mut self) -> Option<Order> {
        let cmds: Vec<String> = self.early.take().into_iter().chain(self.commands.try_iter()).collect();
        // Loads, options, cheats, the pause: the game may have changed from outside (`RunAhead::forget`). Pixel Path's
        // requests, night volume steps and audio diagnostics do not disturb run-ahead.
        if cmds.iter().any(|c| !c.starts_with(pocket_ui::pixel_path::COMMAND) && !c.starts_with("night-volume ") && !c.starts_with("ff-switch ") && c.trim() != "audio stats") {
            self.ex.ahead.forget();
        }
        // Only the newest preview request is worth drawing; it runs after the settings before it.
        let mut preview = None;
        // Hardcore: a pause that had to wait comes once the game has run long enough (`Session::can_pause`).
        let cmds: Vec<String> = if self.pause_wait && !self.paused && self.cheevos.as_mut().is_none_or(|a| a.can_pause().is_ok()) {
            self.pause_wait = false;
            std::iter::once("pause".to_string()).chain(cmds).collect()
        } else {
            cmds
        };
        for cmd in cmds {
            match CoreCommand::parse(&cmd, std::env::var_os("POCKET_CORE_TEST").is_some()) {
                CoreCommand::AudioStats => {
                    if let Some(audio) = &mut self.audio {
                        // The first request starts the PipeWire sampler (`Audio::observe_pipewire`); games never do.
                        audio.observe_pipewire();
                        println!("audio sample {}", audio.diagnostics());
                    } else {
                        println!("audio sample {{\"schema\":1,\"available\":false,\"reason\":\"audio stream did not open\"}}");
                    }
                }
                // Hardcore: straight after the last pause the game plays a moment more first (no frame stepping). The
                // menu is up already; the game stops behind it a few frames later.
                CoreCommand::Pause if !self.paused && !self.pause_wait && self.hardcore() && self.cheevos.as_mut().is_some_and(|a| a.can_pause().is_err()) => {
                    self.pause_wait = true;
                    PROGRESS.answered();
                    println!("play pausing soon (hardcore)");
                }
                CoreCommand::Pause if !self.paused && self.pause_wait => PROGRESS.answered(),
                CoreCommand::Pause if !self.paused => {
                    self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
                    self.hold = false;
                    self.crt_on = false;
                    self.paused = true;
                    self.paused_at = Some(Instant::now()); #[cfg(feature = "brick")] self.brick_release();
                    self.timeline.stop();
                    // No more frames from here: pocket-ui may cover us now (`fast_switch::PAUSED`).
                    pocket_ui::fast_switch::announce_paused();
                    // The pause menu lists the achievements: their file is written now.
                    if let Some(a) = self.cheevos.as_ref() {
                        a.menu_opened();
                    }
                    // The Disc row: only when the core's answer changed (after the menu is free to show).
                    self.publish_discs();
                    pocket_ui::rumble::stop();
                    if let Some(a) = &self.audio {
                        a.pause(true);
                        // BaseOS: the pause menu's sounds need the chip, which this stream holds (no dmix): closed for
                        // the menu, opened again on resume (`Audio::release_for_menu`).
                        #[cfg(feature = "brick")]
                        if !a.release_for_menu(true) {
                            eprintln!("audio: the stream didn't close for the pause menu");
                        }
                    }
                    PROGRESS.answered();
                    println!("play paused");
                }
                // Paused already (or asleep): it draws nothing, so it says so again.
                CoreCommand::Pause => { PROGRESS.answered(); pocket_ui::fast_switch::announce_paused(); },
                CoreCommand::Resume if self.core.needs_fresh() => self.start_fresh(Again::Refused),
                CoreCommand::Resume if self.core.saves_blocked() => self.hud.toast(slots::transaction::RECOVERY_MESSAGE),
                CoreCommand::Resume if self.pause_wait => self.pause_wait = false,
                CoreCommand::Resume if self.paused => {
                    self.paused = false;
                    // The stream closed for the pause menu opens again (not while asleep: the wake does that).
                    #[cfg(feature = "brick")]
                    if !self.sleeping {
                        if let Some(a) = &self.audio {
                            a.release_for_menu(false);
                        }
                    }
                    self.paused_at = None; #[cfg(feature = "brick")] if let Some(h) = self.brick_gles.as_mut() { h.resumed(); }
                    self.after_pause();
                    println!("play resumed");
                }
                CoreCommand::Sleep if !self.sleeping => {
                    self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
                    self.hold = false;
                    self.crt_on = false;
                    self.sleeping = true;
                    self.timeline.stop();
                    #[cfg(feature = "brick")]
                    let mut pcm_quiet = true;
                    if let Some(a) = &self.audio {
                        a.pause(true);
                        // The Brick: no stream open while it may suspend (`Audio::hold`); answered before the next command.
                        #[cfg(feature = "brick")]
                        if !a.hold(true) {
                            pcm_quiet = false;
                            eprintln!("audio: the stream didn't close for sleep");
                        }
                    }
                    #[cfg(feature = "brick")]
                    if let Some(h) = self.brick_gles.as_mut() {
                        h.drain_for_sleep();
                    }
                    #[cfg(feature = "brick")]
                    if pcm_quiet { pocket_ui::fast_switch::announce_paused(); }
                    // The Brick: the CPU at its lowest speed while the game waits in the dark.
                    #[cfg(feature = "brick")]
                    self.ex.dark(true);
                    println!("asleep");
                }
                #[cfg(feature = "brick")]
                CoreCommand::Sleep => {
                    // An already sleeping game still answers a fresh bounded
                    // screen-off request; a stale earlier pause is insufficient.
                    if let Some(h) = self.brick_gles.as_mut() {
                        h.drain_for_sleep();
                    }
                    if self.audio.as_ref().is_none_or(|a| a.hold(true)) {
                        pocket_ui::fast_switch::announce_paused();
                    }
                    println!("asleep");
                }
                CoreCommand::ScreenOff if !self.dark => {
                    self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
                    self.hold = false;
                    self.crt_on = false;
                    self.dark = true;
                    #[cfg(feature = "brick")]
                    println!("screen off, playing on (sound underruns so far: {})", self.underruns());
                    #[cfg(not(feature = "brick"))]
                    println!("screen off, playing on");
                }
                // Bluetooth headphones came or went from the pause menu: the output and its quantum are looked at
                // again now, on the route keeper's thread (`audio_route::Keeper`), not at its next check.
                CoreCommand::AudioRoute => {
                    if let Some(a) = &self.audio {
                        a.reassert_quantum();
                    }
                    println!("audio: route asked again");
                }
                // Also sent after a suspend pocket-ui didn't start itself: reset both quantum and frame clock.
                CoreCommand::Wake => {
                    self.hold = false;
                    self.crt_on = false;
                    if let Some(a) = &self.audio {
                        a.reassert_quantum();
                    }
                    let woke = handle_wake_command(
                        &mut self.dark,
                        &mut self.sleeping,
                        &mut self.pacer,
                        &mut self.pacing,
                        &mut self.stats.last_swap,
                    );
                    self.refresh_tracker.break_gap();
                    // The kernel panel refresh module resets timings to stock across suspend/resume:
                    // schedule a re-apply now (applied immediately if playing, or in after_pause on resume).
                    #[cfg(feature = "brick")]
                    if let Some(panel) = self.panel_refresh.as_mut() {
                        panel.mark_needs_reapply();
                    }
                    // The screen is back: the button that woke it reaches the game only once it was let go.
                    if woke.was_dark {
                        self.touch.after_pause();
                        self.held_mask = std::array::from_fn(|p| self.input.buttons(p));
                        #[cfg(feature = "brick")]
                        println!("screen on (sound underruns so far: {})", self.underruns());
                        #[cfg(not(feature = "brick"))]
                        println!("screen on");
                    }
                    if woke.was_sleeping {
                        #[cfg(feature = "brick")]
                        self.ex.dark(false);
                        #[cfg(feature = "brick")]
                        if let Some(h) = self.brick_gles.as_mut() {
                            h.awake();
                        }
                        // Woken into the pause menu on BaseOS: the stream stays closed for the menu's sounds until resume.
                        #[cfg(feature = "brick")]
                        if let Some(a) = &self.audio {
                            if !(self.paused && pocket_ui::audio_route::exclusive_pcm_host()) {
                                a.hold(false);
                            }
                        }
                        self.after_pause();
                        self.woke_frame = !self.paused;
                        pocket_ui::trace::step("core: awake");
                        println!("awake{}", if self.paused { " (still paused)" } else { "" });
                    } else {
                        #[cfg(feature = "brick")]
                        if !self.paused && !self.sleeping && self.panel_refresh.as_ref().is_some_and(|p| p.needs_reapply()) {
                            self.apply_display_refresh(true);
                        }
                        self.timeline.stop();
                        self.hud.restart();
                    }
                }
                CoreCommand::Autosave(token) => {
                    self.autosave(token);
                }
                // The pause menu's Pixel Path page asks a few times a second while it is open.
                CoreCommand::PixelPath(seq) => self.write_pixel_path(seq),
                // The pause menu's background, right after "pause" (`pocket_ui::preview::SHOT_FILE`).
                CoreCommand::Shot(seq) => self.write_shot(seq),
                CoreCommand::Preview(w, h, seq) => preview = Some((w, h, seq)),
                CoreCommand::Save(slot) => self.save_slot(slot.unwrap_or(self.slot)),
                CoreCommand::Load(CoreLoad::Named(name)) => self.load_named(name),
                // Load, last stop: the game from its start.
                CoreCommand::Restart => self.start_over(),
                // "load earlier3 <time>": a state of Earlier as the menu listed it (`pocket_ui::timeline`).
                CoreCommand::Load(CoreLoad::Earlier(name, listed)) => self.load_earlier(name, listed),
                CoreCommand::Load(CoreLoad::Slot(slot)) => self.load_slot(slot.unwrap_or(self.slot)),
                CoreCommand::Slot(n) => self.set_slot(n),
                CoreCommand::Reload => self.reload_settings(),
                // "players": the pause menu's Players page or Auto-Dock wrote a new effective order (`players::COMMAND`).
                CoreCommand::Players => self.input.reorder_effective(players::EffectiveOrder::load(&data_dir())),
                CoreCommand::Cheats if self.hardcore_refuses(pocket_ui::achievements::hardcore::NO_CHEATS) => {}
                CoreCommand::Hardcore(on) => self.switch_hardcore(on),
                CoreCommand::Cheats => {
                    let line = self.apply_cheats().line();
                    self.hud.toast(line);
                }
                // "look <warmth> <contrast> [<night light kelvin> [<extra dim>]]": the colour temperature changed (Select + Vol),
                // a step of the night light's fade (0 or no number: it is off), or the brightness went below the backlight.
                CoreCommand::Look(warmth, contrast, night, dim) => {
                    let look = pocket_ui::display::Look { warmth, contrast, soft: true, night, dim }.clamped();
                    self.hud.set_look(&look);
                }
                CoreCommand::Note(text) => self.hud.note(text),
                CoreCommand::Osd(wire) => self.hud.osd(wire),
                CoreCommand::NightVolume(step) => pocket_ui::audio::set_night_step(step),
                CoreCommand::FastForwardSwitch(on) => {
                    if self.ex.ff_switch != on {
                        self.ex.ff_switch = on;
                        let speed = self.ex.cfg.fast_forward.label();
                        println!("fast-forward switch {} ({speed})", if on { "on" } else { "off" });
                    }
                }
                // "disc next", or "disc <n>" (1-based) from the pause menu's Disc row (`pocket_ui::disc`).
                // Every step of the change counts (`Core::change_disc`), and only the disc the core reads back is named;
                // the pause menu waits for the answer and stays open on a refusal (`pocket_ui::disc::Answer`).
                CoreCommand::Disc(which) => {
                    let wanted = match which {
                        "next" => self.core.disc().map(|(at, n)| (at + 1) % n.max(1)),
                        n => n.parse::<u32>().ok().filter(|n| *n >= 1).map(|n| n - 1),
                    };
                    let result = wanted.map_or(Err(pocket_ui::libretro::DiscChange::NoSuchDisc), |i| self.core.change_disc(i));
                    let now = self.core.disc();
                    let answer = match (result, now) {
                        (Ok(index), Some((at, count))) if at == index => {
                            println!("disc {}", index + 1);
                            self.hud.toast(format!("Disc {} of {count}", index + 1));
                            pocket_ui::disc::Answer::Changed(index)
                        }
                        (result, now) => {
                            eprintln!("disc {which}: not changed ({result:?}, drive {now:?})");
                            self.hud.toast("Couldn't change the disc".to_string());
                            pocket_ui::disc::Answer::Refused(wanted.unwrap_or(0))
                        }
                    };
                    // The disc file first: the menu reads it as soon as the answer is there.
                    self.publish_discs();
                    answer.write(&self.video_src.1);
                }
                // Test input, only with POCKET_CORE_TEST=1: "press A 150" holds a button for 150 ms,
                // "axis lx 0.8" holds a stick position (lx ly rx ry, -1..1; 0 lets go).
                CoreCommand::Press(button, ms) => {
                    self.input.inject(button, true);
                    // As a pad's press for the shortcuts too (the release below lets go of both).
                    self.hotkey_press(button, true);
                    self.inject_release.push((button, Instant::now() + Duration::from_millis(ms)));
                }
                // "achievement-demo": an unlock card and its sound as a real unlock shows them (screenshots, sound checks).
                CoreCommand::AchievementDemo => {
                    self.hud.achievement(1, "Demo: First steps into the dungeon", 10, "");
                }
                // "peek <hex offset>": one byte of the core's work RAM, printed.
                CoreCommand::Peek(at) => println!("peek {at:#x} = {:?}", self.core.peek_ram(at)),
                CoreCommand::Axis(axis, value) => self.input.sticks(0).set(axis, value),
                // "opt <key> <value>": a core option changed in the pause menu's Emulator page.
                CoreCommand::Option(key, value) => {
                    let took = self.core.set_option(key, value);
                    if took && pocket_ui::render_scale::CORE_KEYS.contains(&key) {
                        self.ex.rewind.rearm();
                    }
                    #[cfg(feature = "brick")]
                    println!("core option: {key} = {value} ({})", if took { "the core reads it on its next frame" } else { "not one of the core's values, or already so" });
                    if took && self.write_snapshot() {
                        self.core.take_snapshot_dirty();
                    }
                }
                // "ctl <button> <console button|none>", "ctl stick_dpad on|off", "ctl dpad_stick on|off" or "ctl hold_toggle <console button|none>": the Controls page.
                CoreCommand::Control(key, value) => {
                    if self.mapping.set(key, value) {
                        self.write_snapshot();
                    }
                }
                // "set <key> <value>": a change in the pause menu, applied before it is saved.
                CoreCommand::Set(key, value) => {
                    // Kids Mode keeps the picture as large as fits (`VideoSettings::for_kids`); the menu can't change it.
                    let kids_picture = matches!(key, "scaling" | "frame") && pocket_ui::kids::Config::load(&data_dir()).on;
                    if !kids_picture && !self.video.set(key, value) {
                        self.ex.set(key, value);
                    }
                    #[cfg(feature = "brick")] if !kids_picture { self.brick_picture.changed(key, value); }
                }
                CoreCommand::Quit(order) => {
                    self.publish_status(Some(order.kind));
                    return Some(order);
                }
                _ => {}
            }
            self.ex.hotkeys.lock().unwrap().suppress(self.paused || self.sleeping || self.dark);
            self.publish_status(None);
        }
        if let Some((w, h, seq)) = preview {
            self.preview(w, h, seq);
        }
        None
    }

    /// Renders the last frame as the screen would show it with the current settings, and writes the
    /// centre at 1:1 plus a whole-screen overview for pocket-ui's pause menu.
    fn preview(&mut self, w: u32, h: u32, seq: u32) {
        if self.soft.is_some() {
            self.preview_soft(w, h, seq);
            return;
        }
        let t0 = Instant::now();
        let (sw, sh) = if self.view.0 > 0 { self.view } else { pocket_ui::device::current().screen() };
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let Some(gfx) = self.gfx.as_mut() else { return };
        // A 3D core's context is current between frames; the preview is drawn with ours, from the
        // frame its last picture was copied into.
        if gfx.hw.is_some() {
            gfx.context.make_current(&gfx.surface).ok();
        }
        let rgba = gfx.video.render_offscreen(sw, sh, aspect, &self.video);
        if let Some(hw) = gfx.hw.as_ref() {
            hw.make_current(&gfx.surface);
        }
        let rendered = t0.elapsed();
        let (crop, overview) = pocket_ui::preview::from_screen(&rgba, sw, sh, w, h);
        if let Err(e) = pocket_ui::preview::write(Path::new(pocket_ui::preview::FILE), seq, &[&crop, &overview]) {
            eprintln!("preview: {e}");
        }
        println!(
            "preview {seq}: {}x{} + {}x{} in {:.1} ms (render and read back {:.1} ms)",
            crop.w,
            crop.h,
            overview.w,
            overview.h,
            t0.elapsed().as_secs_f32() * 1000.0,
            rendered.as_secs_f32() * 1000.0
        );
    }

    /// The last frame as the screen shows it, whole and full size, for the pause menu's background
    /// (`pocket_ui::preview::SHOT_FILE`): pocket-ui doesn't wait for a screenshot before it shows the menu.
    fn write_shot(&mut self, seq: u32) {
        if self.soft.is_some() {
            self.write_shot_soft(seq);
            return;
        }
        let t0 = Instant::now();
        let (sw, sh) = if self.view.0 > 0 { self.view } else { pocket_ui::device::current().screen() };
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let Some(gfx) = self.gfx.as_mut() else { return };
        if gfx.hw.is_some() {
            gfx.context.make_current(&gfx.surface).ok();
        }
        let rgba = gfx.video.render_offscreen(sw, sh, aspect, &self.video);
        if let Some(hw) = gfx.hw.as_ref() {
            hw.make_current(&gfx.surface);
        }
        let shot = pocket_ui::preview::shot_from_screen(&rgba, sw, sh);
        // Where the game itself is in it (no black borders, no frame): Zoom crops to that.
        // Keep the picture last: older pocket-ui readers take the last image in a shot.
        let game = gfx.video.picture(sw, sh, aspect, &self.video).map(|p| (p.x as u32, p.y as u32, p.w as u32, p.h as u32));
        if let Err(e) = pocket_ui::preview::write_shot(Path::new(pocket_ui::preview::SHOT_FILE), seq, shot, game) {
            eprintln!("shot: {e}");
        }
        pocket_ui::trace::step("menu shot written");
        println!("menu shot {seq}: {sw}x{sh} in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
    }

    /// The pause menu's Disc row (`pocket_ui::disc`): what the core's disk control says (the disc in the drive, how many),
    /// written to `disc::FILE` when it differs from the last time. A core without disc control writes nothing.
    fn publish_discs(&mut self) {
        let now = self.core.disc().map(|(at, count)| pocket_ui::disc::Discs::from_core(at, count));
        if now != self.discs {
            match now {
                Some(d) => d.write(&self.video_src.1),
                None => pocket_ui::disc::forget(&self.video_src.1),
            }
            self.discs = now;
        }
    }

    /// Buffer underruns of the sound so far (the log lines around a dark screen say whether a click there was one).
    #[cfg(feature = "brick")]
    fn underruns(&self) -> u64 {
        self.audio.as_ref().map_or(0, |a| *a.underruns.lock().unwrap())
    }

    /// Back from the pause menu or from sleep: sound and frames go on unless the other still holds them.
    fn after_pause(&mut self) {
        if !self.paused && !self.sleeping {
            pocket_ui::audio::set_disconnect_mute(false);
            #[cfg(feature = "brick")]
            if self.panel_refresh.as_ref().is_some_and(|p| p.needs_reapply()) {
                self.apply_display_refresh(true);
            }
        }
        if let Some(a) = &self.audio {
            a.pause(self.paused || self.sleeping);
        }
        // The button that ended the pause (or woke the device) reaches the game only after it was let go.
        self.held_mask = std::array::from_fn(|p| self.input.buttons(p));
        // Nothing stays held down for the game across a pause (Controls → Hold to toggle).
        self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
        self.touch.after_pause();
        // The pause is no late frame: restart pacing and the frame-time statistics. Nor is it play (Earlier).
        self.timeline.stop();
        // The first picture may present immediately after a pause. The pacer starts its grid again at the first frame,
        // so the next one waits a whole refresh: an extra burst accumulated each resume until the audio overflow cap
        // discarded valid samples (also with a 60 Hz source).
        self.pacer.restart();
        self.refresh_tracker.break_gap();
        self.pacing.pause();
        self.stats.last_swap = None;
        self.hud.restart();
    }

    /// Immediately mutes and pauses the running game when wired or wireless headphones disconnect.
    fn handle_headphones_disconnected(&mut self) {
        if self.paused || self.sleeping || !pocket_ui::audio::headphone_pause() {
            pocket_ui::audio::set_disconnect_mute(false);
            return;
        }
        pocket_ui::audio::set_disconnect_mute(true);
        self.toggled.iter_mut().for_each(controls::HoldToggle::clear);
        self.hold = false;
        self.crt_on = false;
        self.paused = true;
        self.paused_at = Some(Instant::now());
        #[cfg(feature = "brick")]
        self.brick_release();
        self.timeline.stop();
        pocket_ui::fast_switch::announce_paused();
        if let Some(a) = self.cheevos.as_ref() {
            a.menu_opened();
        }
        self.publish_discs();
        pocket_ui::rumble::stop();
        if let Some(a) = &self.audio {
            a.pause(true);
        }
        self.hud.toast(pocket_ui::audio::HEADPHONES_DISCONNECTED_MSG);
        self.ex.hotkeys.lock().unwrap().suppress(true);
        self.publish_status(None);
        println!("play paused (headphones disconnected)");
    }

    fn should_exit(&mut self) -> bool {
        // The pad still reaches us behind the pause menu; the quit combo is for play only, on one controller.
        let combo = !self.paused && !self.sleeping && !self.dark && self.input.one_player_holds((1 << joypad::SELECT) | (1 << joypad::START));
        self.exit_since = if combo { self.exit_since.or(Some(Instant::now())) } else { None };
        self.exit_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(1))
            || self.bench.is_some_and(|d| self.stats.started.elapsed() >= d)
    }
}

/// The end asked for in the game itself (the window closed, SELECT + START): a wish like the pause menu's, with a number of its
/// own.
const OWN_WISH: Order = Order { kind: Quit::Save, token: None };

impl App {
    /// The core ended the game, or only a new start of it goes on: the process ends without another call for a save.
    fn ends_by_itself(&self) -> bool {
        self.core.ended() || self.fresh.is_some()
    }

    /// Ends the game for `order`, or stays.
    fn leave(&mut self, el: &ActiveEventLoop, order: Order) {
        PROGRESS.exiting();
        self.publish_status(Some(order.kind));
        // Fade out now: the exit save stalls for a while (16-40 MB states of 3D cores), which
        // would otherwise cut the sound off mid-sample.
        if let Some(a) = &self.audio {
            a.pause(true);
        }
        if self.bench.is_none() && !self.end_session(order) {
            PROGRESS.stays();
            // The player's own keys are let go before they count again.
            self.exit_since = None;
            self.publish_status(None);
            return;
        }
        self.publish_status(Some(order.kind));
        pocket_ui::fast_switch::mark("exit save done");
        el.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) { if self.soft.is_some() { return; }
        if self.gfx.is_none() {
            pocket_ui::startup::mark("loop");
            self.create_gfx(el);
            pocket_ui::startup::mark("graphics");
            if let Some(opening) = self.audio_opening.take() {
                self.audio = opening.join().ok().flatten();
                if self.audio.is_none() {
                    eprintln!("no audio output");
                }
            }
            pocket_ui::startup::mark("audio");
            self.apply_display_refresh(true);
            self.stats.started = Instant::now();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            pocket_ui::fast_switch::mark("quit received (window closed)");
            self.leave(el, OWN_WISH);
        }
    }

    /// The window's connection ends with the event loop: what the bridge has of a 3D core's pictures goes back before that.
    #[cfg(feature = "brick")]
    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(h) = self.brick_gles.as_mut() {
            h.end_handover();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        // Quitting (the window's close request): no more waiting for commands, the loop is about to end.
        if self.gfx.is_none() && self.soft.is_none() || el.exiting() {
            return;
        }
        if self.paused || self.sleeping {
            // Nothing runs: wait for pocket-ui's next command. The timeout keeps window events and
            // SIGTERM flowing.
            if let Ok(cmd) = self.commands.recv_timeout(Duration::from_millis(30)) {
                self.early = Some(cmd);
            }
            // Achievements' timers (an unlock being sent again, the two-minute ping) go on in the pause.
            if let Some(a) = self.cheevos.as_mut() {
                a.idle();
            }
            self.core.boot_rests();
            self.timeline_quiet();
        }
        // Commands save and load states, which takes seconds: no frame (`exit_guard::Limits`).
        PROGRESS.busy(true);
        let signalled = TERMINATE.load(Ordering::SeqCst);
        let exit = if signalled {
            // The system ends us: one try at saving, then the end.
            Some(Order { kind: Quit::Forced, token: None })
        } else if self.should_exit() {
            Some(OWN_WISH)
        } else {
            self.handle_commands()
        };
        if self.ends_by_itself() {
            PROGRESS.exiting();
            el.exit();
            return;
        }
        if let Some(order) = exit {
            // Why, in the log: pocket-ui's command, or a signal (SIGTERM: pocket-ui's escalation, a parent that died).
            pocket_ui::fast_switch::mark(if signalled { "quit received (SIGTERM)" } else { "quit received" });
            self.leave(el, order);
            return;
        }
        // A frame, or the pause waiting for its next command: a Pause or Quit is due within `Limits::unanswered`.
        PROGRESS.busy(false);
        if self.headphones_disconnected.swap(false, Ordering::AcqRel)
            || (!self.paused && !self.sleeping && pocket_ui::audio::disconnect_muted())
        {
            self.handle_headphones_disconnected();
        }
        if !self.paused && !self.sleeping {
            let before = self.status_snapshot(None);
            self.step();
            if self.ends_by_itself() {
                PROGRESS.exiting();
                el.exit();
                return;
            }
            // The hold or save health can change in a frame. Unchanged frames allocate and write nothing.
            if before != self.status_snapshot(None) {
                self.publish_status(None);
            }
        }
        PROGRESS.checkpoint();
    }
}

/// `pocket-core --dump-options <core.so>`: what a core declares, with our curated defaults marked. For curating new cores.
fn dump_options(core: &str) {
    let set = match Core::probe_options(Path::new(core)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("# {} options, {} categories", set.options.len(), set.categories.len());
    for c in &set.categories {
        println!("category {}: {} - {}", c.key, c.label, c.info.replace('\n', " "));
    }
    for o in &set.options {
        let values: Vec<String> = o.values.iter().map(|(v, l)| if v == l { v.clone() } else { format!("{v}={l}") }).collect();
        let cat = o.category.as_deref().map(|c| format!(" [{c}]")).unwrap_or_default();
        println!("{} = {}{}{}{}\n    {}  ({})\n    {}", o.key, o.default, if o.hidden { "  (hidden)" } else { "" }, cat, "", o.label, values.join(" | "), o.info.replace('\n', " "));
    }
}

/// `--frame-demo` and `--export-frame` (see the top of this file). Returns false for other arguments.
fn frame_tools(args: &[String]) -> bool {
    use pocket_ui::bezel;
    use pocket_ui::video::FrameMode;
    // Display aspect of the consoles whose pixels aren't square, as their cores report it.
    let aspect = |system: &str| if matches!(system, "nes" | "snes" | "famicom" | "sfc" | "megadrive" | "genesis" | "mastersystem" | "pcengine" | "atari2600" | "atari7800") { 4.0 / 3.0 } else { 0.0 };
    // The Mini V2's 1240x1080 unless FRAME_DEMO_VIEW=<w>x<h> asks for another screen (720x720: the RG Rotate, CubeXX).
    let (view_w, view_h) = std::env::var("FRAME_DEMO_VIEW")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))))
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1240, 1080));
    // Auto's built-in style unless another frame is asked for (Ambient is drawn live only).
    let frame = |system: &str, v: &VideoSettings, w: u32, h: u32| {
        let rect = v.picture_rect(system, view_w, view_h, w, h, aspect(system));
        let style = v.fixed_style(system).unwrap_or(bezel::style_for(system));
        let b = (v.shows_frame() && v.frame != FrameMode::Ambient).then(|| bezel::generate(style, view_w, view_h, rect, rect.h as f32 / h as f32)).flatten();
        (rect, b)
    };
    match args.get(1).map(String::as_str) {
        Some("--frame-demo") if args.len() >= 5 => {
            let (system, out) = (&args[2], &args[4]);
            let Some(pic) = pocket_ui::image::load_png(Path::new(&args[3])) else {
                eprintln!("can't read {}", args[3]);
                std::process::exit(1);
            };
            // [scaling] [frame] [shell colour or TV cabinet]
            let mut v = VideoSettings { frame: FrameMode::Auto, ..Default::default() };
            v.set("scaling", args.get(5).map_or("native", String::as_str));
            v.set("frame", args.get(6).map_or("auto", String::as_str));
            if let Some(sub) = args.get(7) {
                for key in ["frame_colour", "frame_tv", "frame_brick", "frame_pocket", "frame_clamshell", "frame_gb"] {
                    v.set(key, sub);
                }
            }
            let t0 = Instant::now();
            let (rect, mut b) = frame(system, &v, pic.w, pic.h);
            println!("frame drawn in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
            // FRAME_DEMO_LIGHT=<battery %>[,flash|,off] shows the power light as it would be then.
            if let (Some(b), Ok(spec)) = (b.as_mut(), std::env::var("FRAME_DEMO_LIGHT")) {
                use pocket_ui::frame_led;
                let mut parts = spec.split(',');
                let capacity = parts.next().and_then(|c| c.parse().ok());
                let rest = parts.next().unwrap_or("");
                let model = frame_led::Model::of(v.fixed_style(system).unwrap_or(bezel::style_for(system)));
                let mut look = frame_led::look_at(model, capacity, 0, (rest == "flash").then_some(0));
                look.lit &= rest != "off";
                if let Some(led) = b.led.clone() {
                    let patch = frame_led::paint(&led, look, b.hole);
                    frame_led::blit(&mut b.rgba, b.w, led.rect, &patch);
                }
            }
            let rgba = bezel::compose(view_w, view_h, rect, b.as_ref(), pic.w, pic.h, &pic.px);
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out).expect("create output")), view_w, view_h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().and_then(|mut w| w.write_image_data(&rgb)).expect("write png");
            println!("{system}: picture {rect:?}, frame {}", if b.is_some() { "drawn" } else { "none (no room)" });
            true
        }
        // `--lcd-demo <panel> <screen.png> <out-dir> [on|off]`: a handheld's display switching on (over the picture's middle,
        // as pocket-core's quads) or off (over the whole screen, as the way back paints it), 60 frames a second, as PNGs.
        Some("--lcd-demo") if args.len() >= 5 => {
            let panel = pocket_ui::lcd_on::Panel::from_key(&args[2]);
            let Some(pic) = pocket_ui::image::load_png(Path::new(&args[3])) else {
                eprintln!("can't read {}", args[3]);
                std::process::exit(1);
            };
            let out = Path::new(&args[4]);
            let _ = std::fs::create_dir_all(out);
            let off = args.get(5).is_some_and(|a| a == "off");
            let (w, h) = (pic.w, pic.h);
            let len = if off { pocket_ui::eject::LCD_OFF } else { panel.on_len() };
            let frames = (len.as_secs_f32() * 60.0).ceil() as u32 + 1;
            for k in 0..frames {
                let t = Duration::from_micros(k as u64 * 16_667);
                let mut buf = pic.px.clone();
                if off {
                    let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
                    pocket_ui::eject::paint_lcd_off_as(&mut c, Some(&pic), None, (0, 0, w as i32, h as i32), (t.as_secs_f32() / len.as_secs_f32()).min(1.0), panel);
                } else {
                    // The game's picture: what of the screen isn't black around it.
                    let lit = |p: u32| (p >> 16 & 255) + (p >> 8 & 255) + (p & 255) > 24;
                    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                    for (i, p) in pic.px.iter().enumerate() {
                        if lit(*p) {
                            let (x, y) = (i as u32 % w, i as u32 / w);
                            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                        }
                    }
                    let rect = if x1 > x0 && y1 > y0 { (x0, y0, x1 - x0, y1 - y0) } else { (0, 0, w, h) };
                    pocket_ui::lcd_on::paint_washes(&mut buf, w as usize, rect, &pocket_ui::lcd_on::on(panel, t));
                }
                let rgb: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out.join(format!("{k:04}.png"))).expect("create output")), w, h);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).expect("write png");
            }
            println!("{}: {frames} frames ({})", panel.key(), if off { "off" } else { "on" });
            true
        }
        // `--lcd-bench [w h]`: what a handheld's switch-on costs on the Brick's software picture (`soft_screen::fill_quads` over a
        // w x h picture, default 1024x768, every 60 Hz frame of the slowest panel), as milliseconds a frame.
        Some("--lcd-bench") => {
            let (w, h) = (args.get(2).and_then(|v| v.parse().ok()).unwrap_or(1024u32), args.get(3).and_then(|v| v.parse().ok()).unwrap_or(768u32));
            let mut buf: Vec<u32> = (0..w * h).map(|i| i.wrapping_mul(2_654_435_761) & 0xff_ffff).collect();
            let mut worst = 0.0f32;
            let mut total = 0.0f32;
            let panel = pocket_ui::lcd_on::Panel::GameGear;
            let frames = (panel.on_len().as_secs_f32() * 60.0) as u64;
            for k in 0..frames {
                // The Brick's own path: the switch-on's quads filled into the picture (`soft_screen::fill_quads`); elsewhere the
                // same washes folded into one pass (`lcd_on::paint_washes`), for an H700 or another A53 handheld.
                let since = Duration::from_micros(k * 16_667);
                let quads = pocket_ui::lcd_on::quads(panel, since, (0.0, 0.0, w as f32, h as f32));
                let t0 = Instant::now();
                #[cfg(feature = "brick")]
                pocket_ui::soft_screen::fill_quads(&mut buf, w as usize, h as usize, &quads);
                #[cfg(not(feature = "brick"))]
                {
                    let _ = &quads;
                    pocket_ui::lcd_on::paint_washes(&mut buf, w as usize, (0, 0, w, h), &pocket_ui::lcd_on::on(panel, since));
                }
                let ms = t0.elapsed().as_secs_f32() * 1000.0;
                (worst, total) = (worst.max(ms), total + ms);
            }
            println!("lcd-bench {w}x{h}: {frames} frames, mean {:.2} ms, worst {:.2} ms (checksum {})", total / frames as f32, worst, buf.iter().fold(0u32, |a, p| a ^ p));
            true
        }
        Some("--export-frame") if args.len() >= 6 => {
            let system = &args[2];
            let (Ok(w), Ok(h)) = (args[3].parse(), args[4].parse()) else { return false };
            let (rect, b) = frame(system, &VideoSettings { frame: FrameMode::Auto, ..Default::default() }, w, h);
            let Some(b) = b else {
                eprintln!("{system}: no room for a frame at {rect:?}");
                std::process::exit(1);
            };
            bezel::write_pack(Path::new(&args[5]), &format!("pocket-ui {system}"), system, &b).expect("write pack");
            println!("{system}: pack in {}, hole {rect:?}", args[5]);
            true
        }
        _ => false,
    }
}

/// True when a pocket-core other than this process is running (looks at /proc/<pid>/comm).
fn another_pocket_core_runs() -> bool {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        let pid = e.file_name().to_string_lossy().into_owned();
        pid != me && pid.bytes().all(|b| b.is_ascii_digit()) && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "pocket-core")
    })
}

#[derive(Debug, PartialEq, Eq)]
struct WakeOutcome {
    was_dark: bool,
    was_sleeping: bool,
}

/// Updates wake flags and resets frame pacing on `CoreCommand::Wake` so external kernel suspends
/// and `ScreenOff` resumes cannot trigger a multi-frame catch-up burst.
fn handle_wake_command(
    dark: &mut bool,
    sleeping: &mut bool,
    pacer: &mut pocket_ui::core_pacing::Pacer,
    pacing: &mut pocket_ui::core_pacing::Stats,
    last_swap: &mut Option<Instant>,
) -> WakeOutcome {
    let was_dark = std::mem::take(dark);
    let was_sleeping = std::mem::take(sleeping);
    pacer.restart();
    pacing.pause();
    *last_swap = None;
    WakeOutcome { was_dark, was_sleeping }
}

/// Where the reason a game could not start is left for pocket-ui to show (`notice::error_file`, redirected like the
/// other runtime files).
fn error_file() -> PathBuf {
    save_runtime_file(&pocket_ui::notice::error_file().to_string_lossy())
}

/// What the process was doing while a core loaded a game that took long. A PlayStation disc on the Brick's card took 111 s to the first
/// frame (2026-11-02) with the main thread in disk wait and nothing in the log to say where: from the third second on, every five
/// seconds, one line says how much the process asked to read, how much came from the card, and the main thread's state; when the load
/// is over, one line with the total. Nothing is printed for a load under a second. `/proc/self/io` is the kernel's own count.
#[cfg(feature = "brick")]
struct LoadWatch {
    started: Instant,
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(feature = "brick")]
fn proc_io() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    (field("rchar:"), field("read_bytes:"))
}

#[cfg(feature = "brick")]
fn main_thread_state() -> char {
    // "pid (name) S ...": the state follows the last closing bracket.
    std::fs::read_to_string("/proc/self/stat").ok().and_then(|t| t.rsplit_once(')').and_then(|(_, rest)| rest.trim().chars().next())).unwrap_or('?')
}

#[cfg(feature = "brick")]
fn watch_load() -> LoadWatch {
    let started = Instant::now();
    let (stop, rx) = std::sync::mpsc::channel::<()>();
    // Running before the core's dlopen holds the loader's lock (`startup::spawn_ready`).
    let thread = pocket_ui::startup::spawn_ready("load-watch", move || {
        let mut next = Duration::from_secs(3);
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(next.saturating_sub(started.elapsed())) {
            let (asked, card) = proc_io();
            println!("load: {} s so far, {} MB asked of the files, {} MB from the card, main thread {}", started.elapsed().as_secs(), asked >> 20, card >> 20, main_thread_state());
            next = started.elapsed() + Duration::from_secs(5);
        }
    });
    LoadWatch { started, stop: Some(stop), thread: thread.ok() }
}

#[cfg(feature = "brick")]
impl LoadWatch {
    fn done(mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if self.started.elapsed() >= Duration::from_secs(1) {
            let (asked, card) = proc_io();
            println!("load: core and game ready after {:?}, {} MB asked of the files, {} MB from the card", self.started.elapsed(), asked >> 20, card >> 20);
        }
    }
}

/// Reports why the game cannot start (log and [`error_file`]) and exits.
fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    let _ = std::fs::write(error_file(), msg);
    std::process::exit(1);
}

/// `fail`, without the C library's exit handlers: they would meet a thread of the core.
fn fail_at_once(msg: &str) -> ! {
    use std::io::Write;
    eprintln!("{msg}");
    let _ = std::fs::write(error_file(), msg);
    let _ = std::io::stdout().flush();
    unsafe { libc::_exit(1) }
}

/// A game of the second slot's card that starts without a save though another system's is there, which the shelf asked
/// about: takes a copy of that one when it is plainly this game's (`Core::take_over_card_save`). The line for the player,
/// also when the game starts without it.
#[cfg(target_os = "linux")]
fn card_save(core: &mut Core, data: &Path, system: &str, rom: &Path, core_id: &str, patches: &[PathBuf]) -> Option<String> {
    use pocket_ui::{foreign_save, frozen};
    let games = pocket_ui::library::games_card_root().filter(|g| rom.starts_with(g) && system != "psp")?;
    // A game played here before goes on from its Continue moment, as a start of it on the shelf sees it.
    let played = pocket_ui::recents::Recents::load(data).list.into_iter().find(|r| r.path == rom).map(|r| {
        frozen::Game { system: system.into(), path: rom.into(), emulator: "pocket-core".into(), core: core_id.into(), mark: r.frozen, patches: patches.to_vec() }
    });
    if !foreign_save::unread(&games, system, rom, patches, played.as_ref()) {
        return None;
    }
    // A patched game keeps saves of its own, which are no other system's.
    if patches.is_empty() {
        match core.take_over_card_save(&games, system, rom, core_id) {
            Ok(Some(from)) => {
                println!("second card: copied the save from {from}");
                return Some(format!("Took over the save from {from}"));
            }
            Ok(None) => {}
            Err(e) => eprintln!("second card: the save was not copied: {e}"),
        }
    }
    println!("second card: the game starts without the other system's save");
    Some("The card's save was not taken over. The original is unchanged.".into())
}

/// The lock of the game's moments. Never let go: it ends with the process, after every writer that may still be at work, and
/// stays with this one when the launcher is started again meanwhile.
static GAME_LOCK: std::sync::OnceLock<pocket_ui::save_copy::GameLock> = std::sync::OnceLock::new();

/// The PSP's saves, held like [`GAME_LOCK`].
static PSP_SAVES: std::sync::OnceLock<pocket_ui::backup_saves::psp::Playing> = std::sync::OnceLock::new();

/// How long a start waits for whoever is at the game's moments: an earlier run of it that is still saving, or a Continue
/// that comes from RomM or a backup right now. Shorter than any limit of the progress watchdog.
const MOMENTS_WAIT: Duration = Duration::from_secs(10);

/// The lock of the moments at `states`. Without it no game starts: its Quit could meet another writer's.
fn hold_moments(data: &Path, states: &Path) -> pocket_ui::save_copy::GameLock {
    let until = Instant::now() + MOMENTS_WAIT;
    loop {
        let tried = pocket_ui::moments::outside::lock(data, states);
        match tried {
            Ok(Some(lock)) => return lock,
            _ if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => fail(&pocket_ui::i18n::tr(pocket_ui::save_copy::SAVES_IN_USE)),
            Err(e) => {
                eprintln!("no lock for {}: {e}", states.display());
                fail(&pocket_ui::i18n::tr(pocket_ui::save_trouble::Trouble::of(&e).line()))
            }
        }
    }
}

/// When main began, and whether the first frame has been shown: for the start time line in the log.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static FIRST_SWAP: AtomicBool = AtomicBool::new(false);

fn main() {
    // Pocket Media's jailed worker: before anything else, on the first thread. It touches none of a game's files.
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == pocket_ui::pocket_media_worker::worker::WORKER_ARG) {
        pocket_ui::addons::loader::run_worker();
    }
    // The process a film or music of Pocket Media plays in.
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == pocket_ui::pocket_media_host::host::HOST_ARG) {
        std::process::exit(pocket_ui::pocket_media_host::host::run(pocket_ui::pocket_media_host::host::PRODUCT));
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("pocket-core {}", pocket_ui::update::app_version());
        return;
    }
    // The launcher's logger for logs/ on the card (src/logs.rs); it runs under the name pocket-logd.
    if args.get(1).map(String::as_str) == Some("--log-daemon") {
        std::process::exit(pocket_ui::logs::run_daemon());
    }
    if args.get(1).map(String::as_str) == Some("--rumble-test") {
        std::process::exit(pocket_ui::rumble::selftest(&args[2..]));
    }
    if args.len() == 3 && args[1] == "--dump-options" {
        dump_options(&args[2]);
        return;
    }
    if frame_tools(&args) {
        return;
    }
    // The Cabinet's TV playing a game (prototype, `pocket_ui::showcase`): no window, no sound, no saves of the player's.
    if args.get(1).map(String::as_str) == Some("--showcase") {
        std::process::exit(pocket_ui::showcase::headless(&args));
    }
    // pocket-ui runs this after a game ends, in case pocket-core was killed before it could put the CPU
    // and fan settings back; and at its start and the launcher after it ended, for pocket-ui's own fan profile
    // outside games (Settings > Performance & fan), which it only keeps while no game runs.
    if args.get(1).map(String::as_str) == Some("--restore-system") {
        if Power::with_root("/", pocket_ui::power::OUTSIDE_RESTORE_FILE).recover() {
            println!("restored the fan profile pocket-ui left behind outside games");
        }
        // A patched copy of a game a killed run left in /tmp, which is RAM (`softpatch`); a running game's stays.
        pocket_ui::softpatch::clean_stale(&std::env::temp_dir());
        // A PortMaster port's performance a crashed pocket-ui left behind, unless that port still runs (`port_perf`).
        if pocket_ui::port_perf::recover_now() {
            println!("restored the CPU settings a port's run left behind");
        }
        // A game that is running right now still needs its settings: it holds the CPU's lease (`power::Lease`).
        let lease = pocket_ui::power::Lease::take(std::path::Path::new(pocket_ui::power::LEASE_FILE), Duration::from_millis(200), || false);
        if lease.is_none() || another_pocket_core_runs() {
            return;
        }
        if Power::system().recover() {
            println!("restored the CPU and fan settings a previous run left behind");
        }
        return;
    }
    if args.len() < 3 {
        eprintln!("usage: pocket-core <core.so> <rom> [--system NAME] [--bench SECONDS] [--rotate N] [--run-ahead N]");
        std::process::exit(2);
    }
    // Fast switching (`fast_switch`): the start in the log, and the pipe for the hand-over; before any thread starts.
    pocket_ui::fast_switch::process_start();
    let started = Instant::now();
    // Speed guard: the game's process has started (POCKETUI_TRACE, docs/LATENCY.md).
    pocket_ui::mark!("core-start");
    let _ = std::fs::remove_file(error_file());
    // A Disc row file this game left in a run that crashed (`publish_discs` writes it anew).
    pocket_ui::disc::forget(Path::new(&args[2]));
    // A panic aborts (Cargo.toml); the hook still leaves crash.log and the reason for pocket-ui to show.
    let data = data_dir();
    pocket_ui::crash::install("pocket-core", data.clone(), Some(error_file()));
    // Single read/parse of settings.json for all launch-time fields (language, style, boot screen, audio, clock).
    let launch_cfg = pocket_ui::settings::LaunchConfig::load(&data);
    pocket_ui::i18n::set(launch_cfg.language);
    pocket_ui::font_style::set(launch_cfg.font);
    pocket_ui::retro::set_colours(launch_cfg.colours);
    pocket_ui::font_style::set_retro_letters(launch_cfg.retro_letters);
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let bench = arg("--bench").and_then(|s| s.parse().ok()).map(Duration::from_secs);
    unsafe {
        libc::signal(libc::SIGTERM, on_sigterm as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }

    let rom = PathBuf::from(&args[2]);
    // The ROCKNIX system name (pocket-ui passes it); otherwise the ROM's folder, which is the same for most.
    let system = arg("--system").cloned().or_else(|| rom.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).map(str::to_string)).unwrap_or_else(|| "misc".into());
    if pocket_ui::startup::is_r36s_n64(&system) {
        pocket_ui::startup::watch_r36s_n64(started);
        let since = pocket_ui::startup::since_launch_ms().map_or_else(|| "?".into(), |ms| format!("{ms:.0}"));
        println!("n64 start: process pid={} core={} since_request_ms={since}", std::process::id(),
            core_options::core_id(Path::new(&args[1])));
    }
    // What it plays, read once: from here on nothing looks at the patch files again.
    let active_patches = match pocket_ui::softpatch::Edition::for_player(&data, &rom) {
        Ok(edition) => {
            edition.hold(true);
            edition.files
        }
        Err(why) => fail(&why.words()),
    };
    let save_stem = pocket_ui::softpatch::save_stem(&rom, &active_patches);
    let states = pocket_ui::slots::base_for_core_patched(&system, &rom, &core_options::core_id(Path::new(&args[1])), &active_patches);

    // Start before retro_load_game and before deferred Continue. A core can stall in any of these, not only in
    // the exit save. Long operations in other cores retain the existing two-minute save allowance.
    // A Pause or Quit no frame picks up within 2 s means a stuck PPSSPP; other cores keep the 5 s pocket-ui gave a closing
    // window before (`quit::WINDOW_GRACE`), so a merely slow frame of a 3D core isn't taken for a hang. Busy with a state
    // load or save, the main thread gets the exit save's 20 s; once it has taken the Quit, the exit save's own limits.
    let ppsspp = core_options::core_id(Path::new(&args[1])) == "ppsspp";
    spawn_progress_watchdog(pocket_ui::exit_guard::Limits {
        stall: if ppsspp { Duration::from_secs(25) } else { pocket_ui::quit::SAVE_LIMIT },
        unanswered: if ppsspp { Duration::from_secs(2) } else { pocket_ui::quit::WINDOW_GRACE },
        busy: CORE_STATE_LIMIT,
        exiting: pocket_ui::quit::SAVE_LIMIT,
    });
    let (cmd_tx, commands) = std::sync::mpsc::channel();
    #[cfg(target_os = "linux")]
    {
        // Host regression runs get their own FIFO, just like their own states and launch-skip file.
        let fifo = if std::env::var_os("POCKET_CORE_TEST").is_some() { std::env::temp_dir().join("pocket-core.cmd") } else { PathBuf::from("/tmp/pocket-core.cmd") };
        let _ = std::fs::remove_file(&fifo);
        // mkfifo(3) rather than the mkfifo program: no process to start before the first frame.
        // SAFETY: the path is a valid C string that lives through the call.
        let made = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).is_ok_and(|c| unsafe { libc::mkfifo(c.as_ptr(), 0o644) } == 0);
        if made {
            // Read-write: we count as a writer ourselves, so the FIFO never hits EOF and always has a
            // reader, and pocket-ui's writes never block.
            std::thread::spawn(move || {
                use std::io::BufRead;
                let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(fifo) else { return };
                for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                    let command = CoreCommand::parse(&line, false);
                    if command.urgent() {
                        PROGRESS.request();
                    }
                    if matches!(command, CoreCommand::Quit(_)) {
                        // The UI must give the independent guard time to keep the previous moment and exit.
                        pocket_ui::fast_switch::saving(true);
                    }
                    if cmd_tx.send(line).is_err() {
                        return;
                    }
                }
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    drop(cmd_tx);

    pocket_ui::startup::mark("fifo");
    let host = hostsys::find(&system);
    let bios_dir = hostsys::bios_dir();
    #[cfg(feature = "brick")]
    {
        let missing_bios = host.and_then(|h| h.missing_bios_for(&bios_dir, &rom));
        let missing_bios = pocket_ui::brick_profile::missing_bios(&system, &bios_dir).or(missing_bios);
        if let Some(msg) = missing_bios { fail(&msg); }
    }
    #[cfg(not(feature = "brick"))]
    if let Some(msg) = host.and_then(|h| h.missing_bios_for(&bios_dir, &rom)) {
        fail(&msg);
    }
    let save_dir = rom.parent().map_or_else(|| PathBuf::from("/storage/roms/misc"), Path::to_path_buf);
    // PSP: standalone PPSSPP's memory stick for every game, also in a subfolder or on TF2 (`hostsys::psp_memory_stick`).
    let save_dir = if system == "psp" && !pocket_ui::device::darkos_port() { hostsys::psp_memory_stick(&rom, &bios_dir).unwrap_or(save_dir) } else { save_dir };
    #[cfg(feature = "brick")] let save_dir = std::env::var_os("POCKET_CORE_SAVE_DIR").map(|d| PathBuf::from(d).join(&system)).inspect(|d| { let _ = std::fs::create_dir_all(d); }).unwrap_or(save_dir);
    // Before the first look at this game's moments: from here to the end of the process nobody else moves or replaces them.
    let game_lock = GAME_LOCK.get_or_init(|| hold_moments(&data, &states));
    // A PSP save is a folder that a backup puts back as a whole: finished before this game looks into it, and none begins
    // while it runs.
    if system == "psp" {
        match pocket_ui::backup_saves::psp::play(&data, MOMENTS_WAIT) {
            Ok(held) => _ = PSP_SAVES.set(held),
            Err(why) => fail(&pocket_ui::i18n::tr(&why)),
        }
    }
    // Files of 0.9 that the game and the patch beside it both wrote into: read by neither until it is said whose they are
    // (`softpatch::Shared`). pocket-ui asked before this start; one from elsewhere has nobody to ask.
    {
        use pocket_ui::softpatch::{Answers, Ownership, Shared};
        let old_core = core_options::core_id(Path::new(&args[1]));
        let states = pocket_ui::slots::base_for_core_at(&system, &rom, &old_core);
        let stack = if pocket_ui::softpatch::is_patchable(&rom, &[]) { pocket_ui::softpatch::legacy_stack(&rom) } else { Vec::new() };
        let shared = Shared { data: &data, rom: &rom, core: &old_core, stack: &stack, saves: &save_dir, states: &states };
        match shared.settle(Answers::default(), None, Some(game_lock)) {
            Ownership::Clear => {}
            Ownership::Unclear(_) => fail(pocket_ui::softpatch::UNSORTED),
            Ownership::InProgress | Ownership::Failed(_) => fail(pocket_ui::softpatch::UNSORTED_NOW),
        }
    }
    let settings = GameSettings::load(&data, &system, &rom);
    let saved = core_options::saved_from(&settings.values);
    let core_so = Path::new(&args[1]);
    let core_id = core_options::core_id(core_so);
    // Layer 5 & 6: user's saved `opt.*` choices and explicit pocket-ui comfort rows.
    let mut options: Vec<(&str, &str)> = saved.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    // Layers 3 & 4: system-required options, device-tier defaults, and matched per-game compatibility profile.
    let mut recommended: Vec<(String, String)> = host
        .map_or(&[][..], |h| h.options)
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let tier = pocket_ui::device_tier::here();
    let caps = pocket_ui::game_profiles::Capabilities::here();
    let rom_id = pocket_ui::game_profiles::RomIdentity::from_path(&system, &rom, Some(&data_dir()));
    let resolved_profile = pocket_ui::game_profiles::resolve(&system, &core_id, &rom_id, tier, caps);
    if let Some(line) = resolved_profile.log_line(&core_id, &rom_id) {
        println!("{line}");
    }
    recommended.extend(resolved_profile.tier_owned_pairs());
    let game_profile = resolved_profile.game_owned_pairs();
    let profile_summary = resolved_profile
        .profile
        .filter(|_| !game_profile.is_empty())
        .map(|p| p.summary.to_string());
    // Mesa's threaded context (a driver thread per GL context) costs 3D cores more than it saves here:
    // Flycast, Sonic Adventure 2 89 % → 69 % CPU, PPSSPP 20-26 % → 18 %, Mupen level, frames as
    // steady (docs/HOST.md). Set before any GL context exists; no other thread runs yet.
    if hw_render::is_3d_core(core_so) && std::env::var_os("GALLIUM_THREAD").is_none() {
        std::env::set_var("GALLIUM_THREAD", "0");
    }
    // Dreamcast: one memory card per game, the same file the standalone Flycast uses (`vfs`).
    let dc_cards = bios_dir.join("dc");
    if core_id == "flycast" && dc_cards.is_dir() {
        pocket_ui::vfs::share_flycast_vmus(&dc_cards);
    }
    // Layer 1 (3D cores only): RetroArch's options sit strictly beneath curation and game profiles.
    let ra_options: Vec<(String, String)> = if hw_render::is_3d_core(core_so) {
        core_options::filter_retroarch(&core_id, hw_render::retroarch_options(core_so))
    } else {
        Vec::new()
    };
    // Options → Picture → Resolution (N64, PSP, Dreamcast on a handheld measured for it, `render_scale`): an explicit
    // choice wins over every other source; the handheld's default goes into `recommended` (above RetroArch, below saved `opt.*`).
    let scale = pocket_ui::render_scale::for_start(
        pocket_ui::render_scale::here(&system),
        &core_id,
        settings.values.get(pocket_ui::render_scale::KEY).map(String::as_str),
    );
    if let Some(s) = &scale {
        if s.first {
            s.place(&mut options);
        } else {
            s.place_recommended(&mut recommended);
        }
        println!("resolution: {} = {}{}", s.key, s.value, if s.first { " (chosen)" } else { " (this handheld's default)" });
    }
    // Options → Picture → Mode 7 (Super Nintendo, `mode7_hd`): the mode's options of bsnes-hd or bsnes, over any other source.
    let mode7_offer = pocket_ui::mode7_hd::is_snes(&system).then(pocket_ui::mode7_hd::here).flatten();
    let mode7 = mode7_offer.map(|o| {
        let mode = pocket_ui::mode7_hd::mode(Some(o), settings.values.get(pocket_ui::mode7_hd::KEY).map(String::as_str));
        (mode, pocket_ui::mode7_hd::core_options(&core_id, mode, o.scale))
    });
    if let Some((mode, start)) = &mode7 {
        pocket_ui::mode7_hd::place(start, &mut options);
        println!("mode 7: {mode} ({} core options)", start.len());
    }
    // Options → Picture → Widescreen (Dreamcast, `dc_widescreen`): Flycast's patches or hack, over any other source.
    let (dc_ws_mode, dc_ws) = pocket_ui::dc_widescreen::for_start(&system, &core_id, settings.values.get(pocket_ui::dc_widescreen::KEY).map(String::as_str));
    if !dc_ws.is_empty() {
        pocket_ui::dc_widescreen::place(&dc_ws, &mut options);
        println!("widescreen: {dc_ws_mode}");
    }
    // Settings → Playing → Console boot screen: a start that loads no moment runs the console's own boot screen when the player's
    // BIOS file is there (the core's load-time options, so decided here); the file's name for a note when it isn't.
    let auto = pocket_ui::slots::auto_path(&states);
    // What this session has to know of the card before its core runs is read beside the core's load. A bench run writes no
    // moment and never waits for it.
    let opening = pocket_ui::moments::open(&states, &data, pocket_ui::moments::Rotates::in_player(false));
    let mut boot_ran = false;
    let boot_missing = match pocket_ui::boot_screen::for_start(&pocket_ui::boot_screen::Start {
        on: launch_cfg.boot_screen,
        auto: &auto,
        skip_resume: std::env::var_os(pocket_ui::frozen::SKIP_RESUME_ENV).is_some()
            || std::env::var_os(pocket_ui::frozen::START_OVER_ENV).is_some(),
        handed_over: std::env::var_os(pocket_ui::showcase::STATE_ENV).is_some(),
        core: &core_id,
        system: &system,
        rom: &rom,
        bios_dir: &bios_dir,
    }) {
        pocket_ui::boot_screen::Boot::Screen(screen) => {
            pocket_ui::boot_screen::apply(&mut options, screen);
            println!("console boot screen: on");
            boot_ran = true;
            None
        }
        pocket_ui::boot_screen::Boot::Missing(file) => Some(file),
        pocket_ui::boot_screen::Boot::NotHere => None,
    };
    if core_id == "nodosumi" {
        pocket_ui::vfs::prepare_nodosumi_dc_dir(&dc_cards, boot_ran);
    }
    let option_layers = core_options::OptionLayers {
        underlay: ra_options,
        recommended,
        game_profile,
        saved: options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
    };
    // ScummVM's ROCKNIX list names the game folder rather than being a game (`hostsys::content_path`).
    let content = hostsys::content_path(&system, &rom);
    // The core's system directory: the BIOS folder, but ScummVM's may be another (dArkOS: bios/ is read only, `hostsys::scummvm_place`).
    let mut system_dir = bios_dir.clone();
    if core_options::core_id(core_so) == "scummvm" {
        #[cfg(feature = "brick")] let card_prepared = pocket_ui::brick_profile::prepare_scummvm(&bios_dir);
        #[cfg(feature = "brick")]
        if !card_prepared { system_dir = hostsys::prepare_scummvm(&bios_dir); }
        #[cfg(not(feature = "brick"))]
        { system_dir = hostsys::prepare_scummvm(&bios_dir); }
    }
    // PPSSPP's atlas, VFPU tables and fonts live in <system dir>/PPSSPP; ROCKNIX and dArkOS ship them only for their standalone PPSSPP.
    if core_options::core_id(core_so) == "ppsspp" {
        hostsys::prepare_ppsspp(&hostsys::ppsspp_assets_src(), &bios_dir);
    }
    let loaded = {
        let _loading = pocket_ui::startup::watch_load();
        // The Brick: what the load read from the card, every 5 s after the first 3 (a slow card or a stall shows here).
        #[cfg(feature = "brick")]
        let load_log = watch_load();
        if pocket_ui::startup::n64_start_pending() { pocket_ui::startup::mark("loading core and game"); }
        // Asked early only for PPSSPP, which reads its cheat file while it boots.
        if core_id == "ppsspp"
            && !pocket_ui::achievements::hardcore::at_start(&data_dir(), &system, &rom)
            && !pocket_ui::cheats::active_codes(&data_dir(), &system, &rom).is_empty()
        {
            pocket_ui::libretro::cheats_at_start();
        }
        let loaded = Core::start(core_so, &content, &system_dir, &save_dir, &option_layers, &active_patches);
        #[cfg(feature = "brick")]
        load_log.done();
        loaded
    };
    let mut core = match loaded {
        Ok(c) => c,
        Err(pocket_ui::libretro::StartError::Failed(e)) => fail(&e),
        // Its loader may still be at work: nothing of the process is taken down any more.
        Err(pocket_ui::libretro::StartError::Abandoned { line, .. }) => fail_at_once(&line),
    };
    core.on_progress(|| PROGRESS.progressed());
    PROGRESS.checkpoint();
    pocket_ui::startup::mark("core");
    let session = opening.begin(if bench.is_some() { Duration::ZERO } else { pocket_ui::moments::PREV_WAIT });
    *RESCUE.lock().unwrap_or_else(|e| e.into_inner()) = Some(session.rescue());
    if pocket_ui::startup::n64_start_pending() {
        let option = |key| core.option_value(key).unwrap_or_else(|| "?".into());
        println!("n64 start: options rdp={} rsp={} resolution={} threaded={} shader_storage={} texture_cache={} mesa_shader_cache_disable={}",
            option("mupen64plus-rdp-plugin"), option("mupen64plus-rsp-plugin"),
            option("mupen64plus-EnableNativeResFactor"), option("mupen64plus-ThreadedRenderer"),
            option("mupen64plus-EnableShadersStorage"), option("mupen64plus-EnableTextureCache"),
            std::env::var("MESA_SHADER_CACHE_DISABLE").unwrap_or_else(|_| "unset".into()));
    }
    // A note of the game before about saves that didn't reach the card is not this game's (`save_trouble`).
    pocket_ui::save_trouble::publish_to(&pocket_ui::save_trouble::file(), None);
    // A DraStic `.dsv` next to the game became the `.sav` (`dsv`): the toast comes once the window is up.
    let mut took_dsv = false;
    if let Some(h) = host {
        took_dsv = core.use_save_extension(h.save_ext);
        // ScummVM has no states, TIC-80's don't hold the game: no slots, resume or rewind (`hostsys`).
        if h.no_states.is_some() {
            core.disable_states();
        }
        if h.states_vary {
            core.states_vary_in_size();
        }
    }
    #[cfg(target_os = "linux")]
    let card_save = card_save(&mut core, &data, &system, &rom, &core_options::core_id(core_so), &active_patches);
    // GBA and the other HOST_CORES systems have no `HostSystem`: the core decides (`state_policy`, shared with Android).
    core.apply_state_policy(&core_options::core_id(core_so));
    if host.is_some_and(|h| h.analog) {
        println!("player 1: {}", core.use_analog_pad());
    }
    // Players 2 to 4 get a pad in the ports the core lists, as RetroArch plugs them in (couch co-op, `players`).
    for line in core.plug_other_players(host.is_some_and(|h| h.analog)) {
        println!("{line}");
    }
    println!(
        "{}: {}x{} aspect {:.3} @ {:.4} fps, audio {} Hz",
        core.name, core.av.geometry.base_width, core.av.geometry.base_height, core.av.geometry.aspect_ratio, core.av.timing.fps, core.av.timing.sample_rate
    );

    // Reuse the single GameSettings load from above for extras and video settings.
    let values = settings.effective();
    let kids_on = pocket_ui::kids::Config::load(&data).on;
    // The CPU is this game's only once the game before (a port's session, a handed-over pocket-core) has put it back:
    // its caps would otherwise be noted as the system's (`power::Lease`). Held until the
    // restore at the end; uncontended it is one `flock`. Without it nothing is changed until it is free (`Extras::catch_up`).
    let perf_lease = pocket_ui::power::Lease::for_game("pocket-core");
    // A native port's GPU floor that couldn't be put back is this game's to undo, on Battery too.
    let mut power = Power::system().with_system(&system);
    let port_note = [Path::new(pocket_ui::port_perf::RESTORE_FILE)];
    power.start_after(perf_lease.as_ref(), &port_note);
    // Game rumble for every game (Settings > Controls): off wins over this game's Rumble row.
    pocket_ui::rumble::load_games_rumble(&data);
    let mut ex = Extras::new(&values, power);
    ex.keep_lease(perf_lease, Path::new(pocket_ui::power::LEASE_FILE), &port_note);
    // Run-ahead looks at the core's RetroArch info file and the system when it is switched on (`run_ahead`).
    ex.ahead.set_core(core_so, &system);
    // The Brick's F1 and F2 do what Settings > Lights & buttons say (quick save and load unless chosen otherwise).
    #[cfg(feature = "brick")]
    if pocket_ui::device::brick() {
        let keys = pocket_ui::brick_hw::FKeys::load(&data);
        ex.hotkeys.lock().unwrap().set_f_keys_from(keys);
    }
    if let Some(n) = arg("--run-ahead") {
        ex.set("run_ahead", n);
    }

    // Who is which player: the effective order (Auto-Dock or Players page), then everyone connected (`players`).
    let eff = players::EffectiveOrder::load(&data);
    let input = Arc::new(Inputs::new_with_dock(eff.order, eff.dock_prefer_external, Some(PathBuf::from(players::SEATS_FILE))));
    // The pads, the touch screen and the command FIFO are opened on a thread (instant start: walking the input devices
    // took 17-20 ms in the virtual device); the window and the core don't wait for them.
    #[cfg(target_os = "linux")]
    let inputs = std::thread::spawn({
        // Pads that appear later (Bluetooth after a deep sleep, InputPlumber restarted) are picked up by the supervisor.
        let input = input.clone();
        let hotkeys = ex.hotkeys.clone();
        move || {
            let feed = input.clone();
            let names = pocket_ui::pad::linux::supervise(move |e| {
                // Each player's input (`players::Inputs`); the HOME + button shortcuts listen to every controller, both
                // buttons on the same one. HOME itself and the triggers never reach the game.
                feed.feed(e, |e| hotkeys.lock().unwrap().feed(e));
                true
            });
            // Everyone found at the start is seated by the order; later ones are announced with a toast.
            input.arrange();
            names
        }
    });

    // The touch screen, for cores that read a pointer (the Nintendo DS's stylus).
    let touch = Arc::new(pocket_ui::touch::Shared::default());
    #[cfg(target_os = "linux")]
    {
        let touch = touch.clone();
        std::thread::spawn(move || {
            // After the pads: both walk /dev/input, one at a time is enough.
            let _ = inputs.join();
            if let Some((_, dev)) = pocket_ui::touch::linux::open() {
                pocket_ui::touch::linux::pump(dev, true, move |e| {
                    touch.feed(&e);
                    true
                })
            }
        });
    }
    pocket_ui::startup::mark("input");

    // The sound device is opened while the window and GL come up (`resumed` takes it): connecting to PipeWire took
    // 13-18 ms in the virtual device.
    pocket_ui::audio::set_mono(launch_cfg.mono_audio);
    // The pause menu's and quick settings' pill writes the time as Settings → Screen & sound → Clock says.
    pocket_ui::status_corner::set_clock_format(launch_cfg.clock_format);
    pocket_ui::audio::set_night_step(load_reconciled_night_step(&data));
    pocket_ui::audio::set_headphone_pause(launch_cfg.headphone_pause);
    pocket_ui::audio::set_disconnect_mute(false);
    let headphones_disconnected = Arc::new(AtomicBool::new(false));
    let night_data = data.clone();
    let disconnect_watch = (bench.is_none() && std::env::var_os("POCKET_CORE_TEST").is_none()).then(|| {
        let flag = headphones_disconnected.clone();
        pocket_ui::audio_route::DisconnectWatch::spawn(move || {
            if !pocket_ui::volume_steps::allow_subfloor_night_steps(
                pocket_ui::device::current().model,
                pocket_ui::audio_route::RouteKind::Speaker,
            ) && pocket_ui::audio::night_step() > 0 {
                pocket_ui::audio::set_night_step(0);
                pocket_ui::volume_steps::save_night_step(
                    &pocket_ui::volume_steps::night_volume_dir(&night_data),
                    0,
                );
            }
            if pocket_ui::audio::headphone_pause() {
                pocket_ui::audio::set_disconnect_mute(true);
                flag.store(true, Ordering::Release);
            }
        })
    });
    let audio_opening = {
        let (rate, heavy) = (core.av.timing.sample_rate, hw_render::is_3d_core(core_so) || core.name == "DSperate");
        std::thread::spawn(move || Audio::open_until(rate, heavy, &TERMINATE))
    };
    // A pocket-ui recording its frames (POCKETUI_FRAME_DUMP): this game's pictures and sound go into the same dump.
    if pocket_ui::frame_dump::for_game() {
        println!("frame-dump: the game's frames to {}", pocket_ui::frame_dump::dir().map_or_else(String::new, |d| d.display().to_string()));
    }
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    // After A on the Cabinet's playing TV the sound comes up softly (`showcase::FadeIn`).
    let fade_in = pocket_ui::showcase::FadeIn::from_env(core.av.timing.sample_rate);
    let mut app = App {
        // Host test cores isolate the new diagnostic file just like their existing command FIFO.
        status: pocket_ui::core_status::Publisher::new(if std::env::var_os("POCKET_CORE_TEST").is_some() {
            std::env::temp_dir().join("pocket-core.status")
        } else { PathBuf::from(pocket_ui::core_status::FILE) }),
        core,
        window: None,
        gfx: None, soft: None, #[cfg(feature = "brick")] brick_gles: None, #[cfg(feature = "brick")] brick_picture: BrickPicture::default(),
        audio: None,
        audio_opening: Some(audio_opening),
        shown_at: None,
        quiet_picture: false,
        input,
        touch,
        mapping: Mapping::from_values(&system, &settings.values),
        stick_pad: Default::default(),
        exit_since: None,
        frames: 0,
        stats: Stats { emulated: 0, started: Instant::now(), last_swap: None, intervals: Vec::new(), run_ms: Vec::new(), draw_ms: Vec::new(), strip_us: Vec::new() },
        bench,
        period: Duration::from_micros(16_667),
        pacer: pocket_ui::core_pacing::Pacer::new(60.0, 60.0),
        refresh_tracker: pocket_ui::core_pacing::RefreshTracker::new(60.0),
        pacing: Default::default(),
        pacing_at: Instant::now(),
        last_frame: None,
        rendered: false,
        states,
        active_patches,
        commands,
        video: VideoSettings::from_effective(&values, kids_on),
        slot: slots::current(&data, &system, &save_stem),
        album: pocket_ui::album::Camera::start(&data, &system, &rom, pocket_ui::album::on(&data)),
        album_ring: std::collections::VecDeque::new(),
        album_moment: pocket_ui::album::moment_in_play(&data),
        video_src: (system, rom),
        profile_summary,
        paused: false,
        sleeping: false,
        dark: false,
        hold: pocket_ui::startup::held(),
        hold_still: pocket_ui::startup::hold_still(),
        hold_pause: pocket_ui::startup::hold_pause(),
        fade_in,
        hold_down: None,
        crt_on: pocket_ui::startup::held() && pocket_ui::crt_on::wanted(),
        crt_started: false,
        crt_screen: pocket_ui::crt_on::screen(),
        boot_wait: (boot_ran && pocket_ui::startup::held() && pocket_ui::crt_on::wanted()).then(pocket_ui::boot_screen::Wait::default),
        boot_wait_buf: Vec::new(),
        woke_frame: false,
        card_said: false,
        held_mask: [0; players::MAX],
        ds_pad: [pocket_ui::ds_pad::Pad::default(); players::MAX],
        toggled: Default::default(),
        view: (0, 0),
        early: None,
        ex,
        hud: Hud::default(),
        nominal_samples: 1600,
        audio_peak: 0,
        rotate_override: arg("--rotate").and_then(|r| r.parse().ok()),
        inject_release: Vec::new(),
        resume_in: None,
        moment_due: false,
        fresh: None,
        stayed: None,
        cheevos: None,
        hardcore: false,
        pause_wait: false,
        chime: Default::default(),
        shots: None,
        state_writer: pocket_ui::state_writer::StateWriter::start_noting(session.captures()),
        slot_failed: Vec::new(),
        undo_mem: None,
        loaded_with_undo: false,
        chime_gain: {
            let sounds = pocket_ui::ui_sound::Config::load(&data);
            if sounds.on { sounds.gain() } else { 0.0 }
        },
        pixel_window: Default::default(),
        pixel_live: Default::default(),
        discs: None,
        timeline: pocket_ui::timeline::Timeline::noting(session.captures()),
        paused_at: None,
        freeze: Default::default(),
        session,
        headphones_disconnected,
        _disconnect_watch: disconnect_watch,
        #[cfg(feature = "brick")]
        panel_refresh: pocket_ui::baseos::PanelRefresh::open(),
    };
    // RetroAchievements (an account signed in, a console that has them): returns at once, works on its own threads.
    // Hardcore is decided before the resume below: it doesn't load the moment then (`achievements::hardcore`).
    if bench.is_none() {
        let hardcore = pocket_ui::achievements::hardcore::at_start(&data, &app.video_src.0, &app.video_src.1);
        app.cheevos = pocket_ui::achievements::game::start(&data, &app.video_src.0, &app.video_src.1, &app.core, hardcore);
        app.hardcore = hardcore && app.cheevos.is_some();
        if app.hardcore {
            println!("achievements: hardcore");
        }
    }
    // Instant resume: continue exactly where the last session ended (not in bench runs). A 3D core
    // gets its state once it has presented frames with its GL context (see `hw_frame`).
    if bench.is_none() {
        if app.core.watched() {
            app.moment_due = true;
        } else if hw_render::requested().is_some() {
            app.resume_in = Some(resume_delay(&core_id));
        } else {
            app.resume();
        }
    }
    // Hardcore: the game's switched-on cheats wait until Hardcore is off.
    pocket_ui::cheats::say_unclear(None);
    if !app.hardcore() {
        if let Some(line) = app.apply_cheats().trouble() {
            app.hud.note(line);
        }
    }
    // The colour temperature chosen on the shelf (display.json, written by pocket-ui when it draws the Soft look), and
    // the night light by the clock (its own file and the same function pocket-ui uses; only the Soft backend is drawn here).
    let mut look = pocket_ui::display::Look::load(&data);
    if look.soft {
        look.night = pocket_ui::night_light::level_now(&pocket_ui::night_light::Prefs::load(&data));
    }
    app.hud.set_look(&look);
    if took_dsv {
        app.hud.note("Took over the DraStic save");
    }
    if let Some(file) = boot_missing {
        app.hud.note(pocket_ui::boot_screen::missing_note(file));
    }
    // pocket-ui's word that this game plays with something else than chosen or usual (`swap_note`): never a quiet swap.
    if let Some(swap) = std::env::var(pocket_ui::swap_note::ENV).ok().filter(|s| !s.trim().is_empty()) {
        app.hud.note(swap);
    }
    // Last, so no other line of the start takes its place.
    #[cfg(target_os = "linux")]
    if let Some(line) = card_save {
        app.hud.note(line);
        app.card_said = true;
    }
    if app.write_snapshot() {
        app.core.take_snapshot_dirty();
    }
    // Multi-disc games: the discs for the pause menu's Disc row, known once the game is loaded (`publish_discs`).
    app.publish_discs();
    app.publish_status(None);
    PROGRESS.checkpoint();
    pocket_ui::startup::mark("resume");
    STARTED.set(started).ok();
    event_loop.run_app(&mut app).expect("run");
    // Slot saves still on their way (a bench run's quit skips the exit save), before a teardown that may `_exit`.
    let _ = app.drain_state_writes();
    pocket_ui::frame_dump::finish(pocket_ui::frame_dump::tick(), 0);
    PROGRESS.exiting();
    pocket_ui::fast_switch::mark("event loop left");
    // The Disc row's file ends with the game (a game started meanwhile keeps its own).
    pocket_ui::disc::forget(&app.video_src.1);
    // A core with a thread of its own is taken down only when that thread is known to run, with its context current. Else
    // nothing in it is called any more, and the process ends around it.
    let calm = {
        if let Some(Gfx { surface, hw: Some(hw), .. }) = app.gfx.as_ref() {
            hw.make_current(surface);
        }
        app.core.calm()
    };
    let mut hw_context_ok = calm == pocket_ui::libretro::Calm::Proven;
    if !hw_context_ok {
        eprintln!("the core can't be unloaded ({calm:?}); the process ends without it");
        app.core.lose_context();
    }
    #[cfg(feature = "brick")]
    if let Some(h) = app.brick_gles.as_mut().filter(|_| hw_context_ok) {
        hw_context_ok &= h.destroy();
    }
    // Drain our frontend context before tearing down the core's shared context (a swap does not
    // guarantee GPU completion), then run context_destroy with the core's context current so
    // retro_unload_game (when `core` drops below) sees RetroArch's order.
    let core_there = calm == pocket_ui::libretro::Calm::Proven;
    if let Some(gfx) = app.gfx.as_mut().filter(|_| core_there) {
        hw_context_ok &= drain_frontend_and_destroy_hw(
            gfx,
            |g| {
                if g.context.make_current(&g.surface).is_ok() {
                    unsafe { glow::HasContext::finish(g.video.gl()) };
                }
            },
            |g| g.hw.as_mut().map_or(true, |hw| hw.destroy(&g.surface)),
        );
    }
    // Achievements end before the core unloads (they read its memory); an unlock still on its way gets a moment.
    if let Some(a) = app.cheevos.take() {
        a.close(Duration::from_millis(300));
        pocket_ui::fast_switch::mark("achievements closed");
    }
    let will_hand_over = pocket_ui::fast_switch::requested()
        && pocket_ui::fast_switch::may_hand_over(&core_options::core_id(core_so), &app.video_src.0);
    app.ex.power.restore();
    #[cfg(feature = "brick")]
    if let Some(p) = app.panel_refresh.as_mut() {
        if will_hand_over {
            // Complete panel reset and permanently disarm before announcing handover so a delayed
            // Drop during teardown can never clobber the successor core's live refresh rate.
            p.handover_reset();
        } else {
            p.reset();
        }
    }
    // The next game (a hand-over starts it right after the line below) may note the CPU now.
    app.ex.let_go();
    pocket_ui::rumble::stop();
    pocket_ui::fast_switch::mark("cpu, fan and rumble back");
    // Fast switching (`fast_switch`): the exit save is on the card and the CPU, fan and rumble are back, so pocket-ui
    // may start the next game while the rest of this process ends. PipeWire's quantum stays for that game. Only for
    // the cores whose unload writes nothing of their own; any other ends first, as before (no line).
    if will_hand_over {
        if let Some(a) = app.audio.as_mut() {
            a.keep_quantum();
        }
        pocket_ui::fast_switch::announce_saved();
        // Pending older-saves captures to the spool on the card after the announcement: the Brick's card is mounted
        // `sync`, so even unsynced writes would hold the next game. One the drain after this game
        // misses is drained after the next one, or at the next start (`save_history::drain_spools`).
        app.core.spool_pending_history();
    }
    if std::env::var_os("POCKET_CORE_TEST").is_some() {
        println!("player pacing: {}", app.pacing.line(app.pacer.refreshes_per_frame(), app.core.av.timing.fps, 1.0 / app.period.as_secs_f64(), -1, 0, "all"));
    }
    app.stats.report(app.audio.as_ref());
    println!("core rate {:.3} fps  audio peak {}  {}", app.core.av.timing.fps, app.audio_peak, if app.pacer.locked() { "one per refresh" } else { "scheduled by time" });
    app.ex.report();
    if let Some(line) = app.timeline.report() {
        println!("{line}");
    }
    // pocket-ui starts the game again once this process is gone.
    if let Some(how) = app.fresh {
        let asked = pocket_ui::fast_switch::PocketCoreGroup::of(exit_receipt::own_pgid()).is_some_and(|g| exit_receipt::ask_again(&exit_receipt::again_file(), &g, how));
        if !asked {
            let _ = std::fs::write(error_file(), pocket_ui::i18n::tr(exit_receipt::START_AGAIN));
        }
    }
    if let Some(a) = &app.audio {
        // Bursts: underruns less than 0.2 s apart count as one stall, "time s ×count".
        let mut bursts: Vec<(f32, u32, f32)> = Vec::new();
        for &t in a.underrun_at.lock().unwrap().iter() {
            match bursts.last_mut() {
                Some((_, n, last)) if t - *last < 0.2 => (*n, *last) = (*n + 1, t),
                _ => bursts.push((t, 1, t)),
            }
        }
        let list: Vec<String> = bursts.iter().map(|(t, n, _)| format!("{t:.1}s×{n}")).collect();
        println!("audio buffered at exit {:.0} ms, underruns at {}", a.buffered_ms(), list.join(" "));
    } else {
        println!("audio session {{\"schema\":1,\"available\":false,\"reason\":\"audio stream did not open\"}}");
    }
    pocket_ui::fast_switch::mark("system restored, reported");
    // The core drops first (and writes the battery save), with GL still there for a 3D core;
    // then drain any GL work from unload/deinit, destroy GL/EGL before its native window, and
    // close the sound stream. If the core's GL context could not be activated above, flush SRAM
    // without running core unload/deinit against a missing or wrong GL context.
    // A window that never resumed may still have an audio opener on another thread.
    let audio_ready = app.audio_opening.is_none();
    if !core_there {
        // Its thread may be in the middle of a picture: window, GL and core stay as they are.
        app.core.finish_writes();
        pocket_ui::vfs::forget_private_cheats();
        let _ = app.audio.take().is_none_or(Audio::close);
        PROGRESS.stop();
        end_after_teardown(false, false);
    }
    let (window, gfx, audio) = (app.window.take(), app.gfx.take(), app.audio.take());
    #[cfg(feature = "brick")]
    let brick_gles = app.brick_gles.take();
    struct LiveTeardown {
        gl_released: bool,
        app: Option<App>,
        gfx: Option<Gfx>,
        window: Option<Window>,
        #[cfg(feature = "brick")]
        brick_gles: Option<pocket_ui::brick_gles::BrickGles>,
    }
    impl ExitTeardown for LiveTeardown {
        fn unload_core(&mut self) {
            drop(self.app.take());
            pocket_ui::fast_switch::mark("core unloaded");
        }
        fn final_hw_finish(&mut self) {
            if let Some(Gfx { surface, hw: Some(hw), .. }) = self.gfx.as_ref() {
                self.gl_released = hw.finish(surface);
            }
        }
        fn flush_sram_without_unload(&mut self) {
            eprintln!("[hw] core context unavailable at teardown; flushing SRAM and skipping core GL unload");
            if let Some(a) = self.app.as_mut() {
                let _ = a.core.write_sram();
            }
        }
        fn drop_gl(&mut self) {
            #[cfg(feature = "brick")]
            drop(self.brick_gles.take());
            if let Some(gfx) = self.gfx.take() {
                // Both glutin contexts share the same display and API. Release whichever is current
                // on this thread (EGL_NO_SURFACE, EGL_NO_CONTEXT) before destroying either or the window.
                if let Err(e) = gfx.context.make_not_current_in_place() {
                    eprintln!("game: could not release the graphics context: {e}");
                    self.gl_released = false;
                }
                drop(gfx);
            }
        }
        fn drop_window(&mut self) {
            drop(self.window.take());
            pocket_ui::fast_switch::mark("window and GL closed");
        }
    }
    let mut teardown = LiveTeardown {
        gl_released: true,
        app: Some(app),
        gfx,
        window,
        #[cfg(feature = "brick")]
        brick_gles,
    };
    finish_teardown_after_destroy(hw_context_ok, &mut teardown);
    let sound_closed = audio.is_none_or(Audio::close) && audio_ready;
    pocket_ui::fast_switch::mark("torn down");
    PROGRESS.stop();
    if !hw_context_ok {
        // Skip Core::drop (`retro_unload_game`/`retro_deinit`) when the core's GL context was lost; a core thread left
        // running may hold a stdio lock, so no flush either.
        std::mem::forget(teardown);
        unsafe { libc::_exit(0) };
    }
    let gl_released = teardown.gl_released;
    drop(teardown);
    end_after_teardown(gl_released, sound_closed);
}

/// Whether pocket-ui may take this game for ended before its process has: the core was unloaded with its GL context there,
/// the sound device is closed (pocket-ui opens it next), and the exit save's receipt says it is on the card. Anything else
/// (a lost context, a hanging sound server, a save that failed, an end without an exit save) ends with the process.
fn may_announce_closed(hw_context_ok: bool, sound_closed: bool, receipt: Option<exit_receipt::Receipt>) -> bool {
    hw_context_ok && sound_closed && receipt.is_some_and(|r| r.saved() && !r.alive)
}

/// Ends the process once the teardown above is done, without the C library's exit handlers. The Wayland connection
/// closed with the window above, and a GPU driver's handler still reaches into it: libmali on the RG Rotate (T618) ends
/// EGL there (`eglTerminate` → `wl_proxy_destroy`) and wrote into the freed display, a crash on quitting Mario Kart DS
/// with a save (02.12.2026; the save was already on the card). Everything of ours is closed and written by now; printed
/// lines are flushed first.
fn end_after_teardown(gl_released: bool, sound_closed: bool) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // A core can leave buffered writes behind at unload. Never release the shelf before they finish.
    let flushed = unsafe { libc::fflush(std::ptr::null_mut()) } == 0;
    if flushed && may_announce_closed(gl_released, sound_closed, exit_receipt::last_word(&exit_receipt::file(), exit_receipt::own_pgid())) {
        pocket_ui::fast_switch::announce_closed();
    }
    unsafe { libc::_exit(0) }
}

/// Drains the frontend's GL context (which samples the core's shared texture and draws the final
/// frame) before tearing down the core's context.
fn drain_frontend_and_destroy_hw<C>(
    ctx: &mut C,
    frontend_finish: impl FnOnce(&mut C),
    hw_destroy: impl FnOnce(&mut C) -> bool,
) -> bool {
    frontend_finish(ctx);
    hw_destroy(ctx)
}

trait ExitTeardown {
    fn unload_core(&mut self);
    fn final_hw_finish(&mut self);
    fn flush_sram_without_unload(&mut self);
    fn drop_gl(&mut self);
    fn drop_window(&mut self);
}

/// Completes exit teardown after `context_destroy`:
/// - Healthy context: unload core (`retro_unload_game`/`retro_deinit`), drain once more on the
///   core context, destroy GL/EGL resources, then destroy the native window.
/// - Lost context: flush SRAM without calling core unload/deinit or GL finish, then destroy GL/EGL
///   and the native window.
fn finish_teardown_after_destroy(hw_context_ok: bool, teardown: &mut impl ExitTeardown) {
    if hw_context_ok {
        teardown.unload_core();
        teardown.final_hw_finish();
    } else {
        teardown.flush_sram_without_unload();
    }
    teardown.drop_gl();
    teardown.drop_window();
}

/// The way a picture reached the screen (`App::picture_out`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawPath {
    /// GL (`draw`'s swap): `ready` once a real game picture was on it, not a pending one; a boot screen's light was read off
    /// the back buffer before (`boot_screen::Wait::see`).
    Gl { ready: bool },
    /// Software picture (`SoftScreen::show`): the last frame, its light read off the frame itself.
    Soft,
}

/// Whether a software frame has light in it for a boot screen's start (`boot_screen::lit` over the middle quarter of the
/// picture, as the GL path reads it off its back buffer).
fn frame_lit(frame: &Frame) -> bool {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let rgb = frame.to_rgb();
    let mut rgba = Vec::with_capacity(w * h);
    for y in h / 4..h / 4 + (h / 2).max(1) {
        for x in w / 4..w / 4 + (w / 2).max(1) {
            if let Some(p) = rgb.get((y * w + x) * 3..(y * w + x) * 3 + 3) {
                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
    }
    pocket_ui::boot_screen::lit(&rgba)
}


/// The pause menu's picture and Picture preview without GL (`soft_screen`: the Brick, RG556 without a GPU render node,
/// or `POCKET_CORE_SOFTWARE`): the last frame placed with the same aspect ratio and rotation as `SoftScreen::show`.
impl App {
    /// The Picture page's live preview without GL: on the Brick the bridge's renderer draws it when active; otherwise
    /// the CPU copy uses the same placement and rotation as the live picture.
    fn preview_soft(&mut self, w: u32, h: u32, seq: u32) {
        let t0 = Instant::now();
        let (sw, sh) = if self.view.0 > 0 { self.view } else { pocket_ui::device::current().screen() };
        #[cfg(feature = "brick")]
        if let Some((rgba, _)) = self.brick_direct_shot(sw, sh) {
            let (crop, overview) = pocket_ui::preview::from_screen(&rgba, sw, sh, w, h);
            if let Err(e) = pocket_ui::preview::write(Path::new(pocket_ui::preview::FILE), seq, &[&crop, &overview]) {
                eprintln!("preview: {e}");
            }
            println!("preview {seq}: {w}x{h} by the direct way's renderer in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
            return;
        }
        #[cfg(feature = "brick")]
        if self.brick_picture.on && (self.last_frame.is_some() || self.brick_on_gpu()) {
            self.sync_brick_picture();
            if self.brick_picture.on && pocket_ui::brick_picture::send_preview(seq, (sw, sh), (w, h)) {
                println!("preview {seq}: {w}x{h} by the bridge's GPU in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
                return;
            }
        }
        let read = if self.last_frame.is_none() { self.hw_snapshot() } else { None };
        let Some(frame) = self.last_frame.as_ref().or(read.as_ref()) else {
            println!("preview {seq}: no picture of the game yet");
            return;
        };
        let mut px = vec![0u32; sw as usize * sh as usize];
        #[cfg(not(feature = "brick"))]
        {
            let (rect, turns) = self.soft_placement(frame, (sw, sh));
            pocket_ui::soft_screen::blit_placed(frame, &mut px, sw as usize, sh as usize, rect, turns);
        }
        #[cfg(feature = "brick")]
        pocket_ui::soft_screen::blit(frame, &mut px, sw as usize, sh as usize);
        let rgba: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 0xff]).collect();
        let (crop, overview) = pocket_ui::preview::from_screen(&rgba, sw, sh, w, h);
        if let Err(e) = pocket_ui::preview::write(Path::new(pocket_ui::preview::FILE), seq, &[&crop, &overview]) {
            eprintln!("preview: {e}");
        }
        println!("preview {seq}: {w}x{h} in {:.1} ms (CPU copy)", t0.elapsed().as_secs_f32() * 1000.0);
    }

    fn write_shot_soft(&mut self, seq: u32) {
        let t0 = Instant::now();
        let (sw, sh) = if self.view.0 > 0 { self.view } else { pocket_ui::device::current().screen() };
        // The direct way's renderer has the game's picture (the bridge's stopped at the screen's hand-over): it draws it, as the bridge would.
        #[cfg(feature = "brick")]
        if let Some((rgba, game)) = self.brick_direct_shot(sw, sh) {
            let shot = pocket_ui::preview::shot_from_screen(&rgba, sw, sh);
            if let Err(e) = pocket_ui::preview::write_shot(Path::new(pocket_ui::preview::SHOT_FILE), seq, shot, game) {
                eprintln!("shot: {e}");
            }
            println!("menu shot {seq}: {sw}x{sh} by the direct way's renderer in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
            return;
        }
        // With the GPU's picture path the bridge draws the background with the shaders and the frame (a Picture choice just made shows
        // behind the menu at once); the settings go out first.
        #[cfg(feature = "brick")]
        if self.brick_picture.on && (self.last_frame.is_some() || self.brick_on_gpu()) {
            self.sync_brick_picture();
            if self.brick_picture.on && pocket_ui::brick_picture::send_shot(seq, sw, sh) {
                println!("menu shot {seq}: {sw}x{sh} by the bridge's GPU in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
                return;
            }
        }
        let read = if self.last_frame.is_none() { self.hw_snapshot() } else { None };
        let Some(frame) = self.last_frame.as_ref().or(read.as_ref()) else { return };
        let mut px = vec![0u32; sw as usize * sh as usize];
        #[cfg(not(feature = "brick"))]
        let rect = {
            let (rect, turns) = self.soft_placement(frame, (sw, sh));
            pocket_ui::soft_screen::blit_placed(frame, &mut px, sw as usize, sh as usize, rect, turns);
            rect
        };
        #[cfg(feature = "brick")]
        let rect = {
            pocket_ui::soft_screen::blit(frame, &mut px, sw as usize, sh as usize);
            pocket_ui::soft_screen::placement((frame.width, frame.height), (sw, sh))
        };
        let shot = pocket_ui::preview::Pixels { w: sw, h: sh, px };
        // The game's rectangle first, as `write_shot` does: where the CPU blit put it (Zoom crops to it).
        if let Err(e) = pocket_ui::preview::write_shot(Path::new(pocket_ui::preview::SHOT_FILE), seq, shot, Some(rect)) {
            eprintln!("shot: {e}");
        }
        println!("menu shot {seq}: {sw}x{sh} in {:.1} ms (CPU copy)", t0.elapsed().as_secs_f32() * 1000.0);
    }
}

/// What the Brick's bridge knows about this game's picture (`pocket_ui::brick_picture`): with `pocket-fb --gl` pocket-core hands over the
/// core's picture at its own size and the Picture settings, and the bridge draws it with the renderer ROCKNIX devices run here. Without
/// the GPU nothing changes: the CPU copy scales the picture in `soft_screen`.
#[cfg(feature = "brick")]
#[derive(Default)]
struct BrickPicture {
    /// The bridge draws the pictures: it has the GPU path and took the settings.
    on: bool,
    /// Whether it has the GPU path; None until it said so. A bridge that said no is not asked again.
    gpu: Option<bool>,
    /// The settings had no usable answer: when to ask again, and for how long.
    patience: pocket_ui::brick_picture::Patience,
    /// The Picture settings by key; None until read, and again after the menu saved or restored them.
    values: Option<std::collections::BTreeMap<String, String>>,
    /// Changes that came while `values` was None: over what is read then.
    early: std::collections::BTreeMap<String, String>,
    /// What was last sent: the aspect's bits and the turns, and whether the values changed since.
    sent: Option<(u32, u32)>,
    stale: bool,
    /// Over the game: what the overlay shows goes to the bridge, which draws it over the picture (`pocket_overlay`); the last one sent.
    hud: Option<pocket_ui::brick_picture::HudSender>,
    hud_sent: [String; 4],
    /// The first picture is out: the first-game note was asked for (ROCKNIX asks after its first swap, which the Brick never reaches).
    first_shown: bool,
    /// Counts the changes of `values` (`changed`, `reload`); the direct way's renderer took the settings at this count, aspect and turn.
    generation: u64,
    direct_sent: Option<(u32, u32, u64)>,
}

#[cfg(feature = "brick")]
impl BrickPicture {
    /// Whether the bridge draws this game's picture; None while it has not said so.
    fn drawn(&self) -> Option<bool> {
        if self.on { Some(true) } else { self.gpu.filter(|has| !has) }
    }

    fn changed(&mut self, key: &str, value: &str) {
        match self.values.as_mut() {
            Some(v) if v.contains_key(key) => {
                v.insert(key.to_string(), value.to_string());
            }
            Some(_) => return,
            // Not read yet: kept for `settings`, which drops what is no Picture setting.
            None => {
                self.early.insert(key.to_string(), value.to_string());
            }
        }
        self.stale = true;
        self.generation += 1;
        println!("brick picture: {key} = {value}");
    }

    /// The Picture settings, read with `load` the first time, with what changed before that over them.
    fn settings(&mut self, load: impl FnOnce() -> std::collections::BTreeMap<String, String>) -> std::collections::BTreeMap<String, String> {
        let early = std::mem::take(&mut self.early);
        let values = self.values.get_or_insert_with(load);
        for (key, value) in early {
            if let Some(v) = values.get_mut(&key) {
                *v = value;
            }
        }
        values.clone()
    }

    /// How long to wait for the bridge's answer to the settings for this aspect and turn; None when it has them, or was late a moment ago.
    fn due(&self, shown: (u32, u32), now: Instant) -> Option<Duration> {
        if self.sent == Some(shown) && !self.stale {
            return None;
        }
        self.patience.next(now)
    }

    /// The bridge's answer to the settings for `shown`. A late one changes nothing: whoever draws now goes on, and the settings go out again.
    fn answered(&mut self, shown: (u32, u32), answer: pocket_ui::brick_picture::Answer, now: Instant) {
        use pocket_ui::brick_picture::Answer;
        self.patience.heard(answer, now);
        match answer {
            Answer::Yes => {
                self.on = true;
                self.sent = Some(shown);
                self.stale = false;
            }
            Answer::No => {
                println!("brick picture: the bridge took no settings, back to the CPU copy");
                self.on = false;
                self.gpu = Some(false);
            }
            Answer::Late => {
                println!("brick picture: no answer from the bridge yet, the settings go out again");
                self.stale = true;
            }
        }
    }

    fn reload(&mut self) {
        self.values = None;
        self.early.clear();
        self.stale = true;
        self.generation += 1;
    }
}

#[cfg(feature = "brick")]
impl App {
    /// Over the game on the Brick: the overlay's texts (the FPS line, toasts, the volume bar) to the bridge when they changed. Only with the
    /// GPU path; without it `draw` hands the same texts to the CPU copy, which blends them in itself (`soft_hud`).
    fn sync_brick_hud(&mut self) {
        // Only where it can be seen: `tell_once` marks it told. The bridge draws it with the GPU path, the CPU copy without it.
        if !std::mem::replace(&mut self.brick_picture.first_shown, true) && !self.card_said && pocket_ui::first_game::tell_once(&data_dir()) {
            self.hud.note(pocket_ui::first_game::NOTE);
        }
        if !self.brick_picture.on {
            return;
        }
        let texts = self.hud.texts();
        let bp = &mut self.brick_picture;
        if texts == bp.hud_sent {
            return;
        }
        if bp.hud.is_none() {
            println!("brick picture: over the game drawn by the bridge");
        }
        bp.hud.get_or_insert_with(pocket_ui::brick_picture::HudSender::new).send(&texts);
        bp.hud_sent = texts;
    }

    /// Before a picture goes out: asks the bridge for the GPU path until it says yes or no, and tells it again whenever the settings, the
    /// aspect or the turn changed. The CPU copy draws until it has answered.
    fn sync_brick_picture(&mut self) {
        let bp = &mut self.brick_picture;
        if bp.gpu.is_none() {
            bp.gpu = pocket_ui::brick_picture::shaders_answer();
            if let Some(on) = bp.gpu {
                println!("brick picture: shaders and frames {}", if on { "on the GPU" } else { "off, the CPU copy" });
            }
        }
        if bp.gpu != Some(true) {
            return;
        }
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let turns = self.rotate_override.unwrap_or_else(|| self.core.rotation());
        let shown = (aspect.to_bits(), turns);
        let Some(timeout) = self.brick_picture.due(shown, Instant::now()) else { return };
        let request = self.brick_request(aspect, turns);
        let answer = pocket_ui::brick_picture::send(&request, timeout);
        self.brick_picture.answered(shown, answer, Instant::now());
        if let Some(soft) = self.soft.as_mut() {
            soft.set_native(self.brick_picture.on);
        }
        if self.brick_picture.gpu == Some(false) {
            if let Some(h) = self.brick_gles.as_mut() {
                h.picture_refused();
            }
        }
    }

    /// The Picture settings of this game as the bridge's renderer reads them (`brick_picture::Request`), read once.
    fn brick_request(&mut self, aspect: f32, turns: u32) -> pocket_ui::brick_picture::Request {
        let (system, rom) = (&self.video_src.0, &self.video_src.1);
        let values = self.brick_picture.settings(|| pocket_ui::brick_picture::values(&data_dir(), system, rom, pocket_ui::kids::Config::load(&data_dir()).on));
        pocket_ui::brick_picture::Request { system: system.clone(), aspect, turns, frames_dirs: frame_dirs(), values }
    }

    /// The direct way (`brick_gles`) draws with the bridge's renderer inside pocket-core: the same settings as the bridge, given again
    /// whenever they, the aspect or the turn changed.
    fn sync_brick_direct(&mut self) {
        if !self.brick_gles.as_ref().is_some_and(|h| h.direct_way()) {
            return;
        }
        let aspect = Self::display_aspect(&self.core, &self.video_src.0);
        let turns = self.rotate_override.unwrap_or_else(|| self.core.rotation());
        let key = (aspect.to_bits(), turns, self.brick_picture.generation);
        if self.brick_picture.direct_sent == Some(key) {
            return;
        }
        let request = self.brick_request(aspect, turns);
        if let Some(h) = self.brick_gles.as_mut() {
            h.set_picture(&request);
        }
        self.brick_picture.direct_sent = Some(key);
    }

    /// The pause menu's picture or the Picture page's preview by the direct way's renderer (`BrickGles::shot`), the settings as the
    /// menu has them now. None before the direct way had a frame (the bridge's renderer has the picture then).
    fn brick_direct_shot(&mut self, w: u32, h: u32) -> Option<(Vec<u8>, Option<pocket_ui::preview::GameRect>)> {
        self.sync_brick_direct();
        self.brick_gles.as_mut()?.shot(w, h)
    }
}

#[cfg(test)]
mod teardown_tests {
    use super::{drain_frontend_and_destroy_hw, finish_teardown_after_destroy, ExitTeardown};

    struct Recorded(Vec<&'static str>);

    impl ExitTeardown for Recorded {
        fn unload_core(&mut self) { self.0.push("unload_core"); }
        fn final_hw_finish(&mut self) { self.0.push("final_hw_finish"); }
        fn flush_sram_without_unload(&mut self) { self.0.push("flush_sram"); }
        fn drop_gl(&mut self) { self.0.push("drop_gl"); }
        fn drop_window(&mut self) { self.0.push("drop_window"); }
    }

    #[test]
    fn exit_teardown_drains_frontend_destroys_hw_unloads_drains_again_then_drops_gl_before_window() {
        let mut rec = Recorded(Vec::new());
        let ok = drain_frontend_and_destroy_hw(
            &mut rec,
            |r| r.0.push("frontend_finish"),
            |r| {
                r.0.push("hw_destroy");
                true
            },
        );
        assert!(ok);
        finish_teardown_after_destroy(ok, &mut rec);
        assert_eq!(
            rec.0,
            ["frontend_finish", "hw_destroy", "unload_core", "final_hw_finish", "drop_gl", "drop_window"]
        );
    }

    #[test]
    fn lost_hw_context_flushes_sram_and_skips_unload_and_final_gl_finish() {
        let mut rec = Recorded(Vec::new());
        let ok = drain_frontend_and_destroy_hw(
            &mut rec,
            |r| r.0.push("frontend_finish"),
            |r| {
                r.0.push("hw_destroy_failed");
                false
            },
        );
        assert!(!ok);
        finish_teardown_after_destroy(ok, &mut rec);
        assert_eq!(rec.0, ["frontend_finish", "hw_destroy_failed", "flush_sram", "drop_gl", "drop_window"]);
    }

    #[test]
    fn closed_goes_out_only_after_a_whole_teardown_with_a_confirmed_save() {
        use super::exit_receipt::{Receipt, Verdict};
        let receipt = |verdict, alive| Some(Receipt { pgid: 7, verdict, alive });
        assert!(super::may_announce_closed(true, true, receipt(Verdict::Saved, false)));
        assert!(!super::may_announce_closed(false, true, receipt(Verdict::Saved, false)), "lost GL context: the core was not unloaded");
        assert!(!super::may_announce_closed(true, false, receipt(Verdict::Saved, false)), "a hanging sound server still holds the device");
        assert!(!super::may_announce_closed(true, true, None), "no exit save ran");
        assert!(!super::may_announce_closed(true, true, receipt(Verdict::Failed(None), false)), "the save is not on the card");
        assert!(!super::may_announce_closed(true, true, receipt(Verdict::Frozen, false)));
        assert!(!super::may_announce_closed(true, true, receipt(Verdict::Saved, true)), "a game that was kept");
    }

    #[test]
    fn external_and_screen_off_wakes_reset_pacer_without_catch_up_burst() {
        use std::time::{Duration, Instant};

        for (mut dark, mut sleeping, label) in [
            (false, false, "external suspend wake"),
            (true, false, "screen-off wake"),
            (false, true, "own sleep wake"),
        ] {
            let mut pacer = pocket_ui::core_pacing::Pacer::new(60.0, 60.0);
            let mut pacing = pocket_ui::core_pacing::Stats::default();
            let t0 = Instant::now();
            assert_eq!(pacer.due(t0), 1);
            let mut last_swap = Some(t0);

            let woke = super::handle_wake_command(&mut dark, &mut sleeping, &mut pacer, &mut pacing, &mut last_swap);
            assert!(!dark && !sleeping, "{label}: flags must be cleared");
            assert_eq!(woke.was_dark, label == "screen-off wake");
            assert_eq!(woke.was_sleeping, label == "own sleep wake");
            assert!(last_swap.is_none(), "{label}: swap baseline must reset");

            // 250 ms monotonic resume gap (15 refreshes, below the 60-refresh stall cutoff)
            // must produce exactly 1 frame with 0 missed refreshes, never a 4-frame catch-up burst.
            let due = pacer.due(t0 + Duration::from_millis(250));
            assert_eq!(due, 1, "{label}: expected single frame after wake, not a catch-up burst");
            assert_eq!(pacer.missed(), 0, "{label}: wake gap must not count as missed frames");
        }
    }

    #[test]
    fn fast_forward_skips_frames_for_2d_and_software_cores_but_not_3d_cores() {
        let ff = Some(pocket_ui::play_speed::FastForward::parse("2"));
        // Plain Linux 2D (gfx without hw) and Brick/software 2D (no gfx, no brick_gles) both skip skipped frames.
        assert!(super::fast_forward_skip(ff, false, false));
        // Hardware-rendered 3D cores on Linux GL or Brick GLES render every frame.
        assert!(!super::fast_forward_skip(ff, true, false));
        assert!(!super::fast_forward_skip(ff, false, true));
        // Normal play never skips.
        assert!(!super::fast_forward_skip(None, false, false));
    }

    #[test]
    fn freeze_guard_excludes_both_linux_and_brick_hardware_cores() {
        assert!(super::freeze_guard_eligible(true, 1, false, false, false));
        assert!(!super::freeze_guard_eligible(true, 1, false, true, false));
        assert!(!super::freeze_guard_eligible(true, 1, false, false, true));
        assert!(!super::freeze_guard_eligible(false, 1, false, false, false));
        assert!(!super::freeze_guard_eligible(true, 0, false, false, false));
        assert!(!super::freeze_guard_eligible(true, 1, true, false, false));
    }

    #[test]
    fn resume_delay_matches_per_core_3d_bootstrap_needs() {
        // N64 and Dreamcast cores are ready quickly (~5 frames).
        for fast in ["mupen64plus_next", "mupen64plus", "parallel_n64", "arq_n64", "flycast", "nodosumi"] {
            assert_eq!(super::resume_delay(fast), 5, "{fast}");
        }
        // Unknown/other 3D cores use a conservative 10-frame default rather than a blanket 30-frame stall.
        assert_eq!(super::resume_delay("swanstation"), 10);
        assert_eq!(super::resume_delay("kronos"), 10);
    }

    #[test]
    fn boot_wait_sampling_skips_redundant_60hz_gpu_readbacks() {
        // First two frames sample immediately so an already-lit boot screen never waits; afterwards every 4th frame.
        let sampled: Vec<u64> = (0..60).filter(|&f| super::should_sample_boot_wait(f)).collect();
        assert!(sampled.contains(&0) && sampled.contains(&1));
        assert!(sampled.len() <= 17, "expected <= 17 readbacks per 60 frames, got {}", sampled.len());
    }

    #[test]
    fn resume_in_ticks_on_direct_brick_frames_after_early_claim() {
        // A core may need 10 frames before auto-resume while Brick claims direct mode after 8 frames:
        // direct frames (returning None from BrickGles::frame) still increment `frames_seen` and must decrement `resume_in`.
        let mut resume_in = Some(super::resume_delay("kronos"));
        for _ in 0..10 {
            super::tick_resume_on_hw_frame(&mut resume_in, true);
        }
        assert_eq!(resume_in, Some(0));
        // Duped frames (no new HW frame presented) must not decrement the countdown.
        let mut duped = Some(5);
        super::tick_resume_on_hw_frame(&mut duped, false);
        assert_eq!(duped, Some(5));
    }
}

/// Decrements a pending 3D auto-resume countdown whenever the hardware core presented a new frame
/// (whether read back to CPU or presented via Brick zero-blit direct mode).
fn tick_resume_on_hw_frame(resume_in: &mut Option<u32>, frame_presented: bool) {
    if frame_presented {
        if let Some(n) = resume_in.as_mut() {
            *n = n.saturating_sub(1);
        }
    }
}

/// Frames a 3D hardware-rendered core runs after GL context setup before auto-resume loads its state. A core that boots on a
/// thread of its own says so itself (`App::boot_turn`).
fn resume_delay(core_id: &str) -> u32 {
    match core_id {
        "mupen64plus_next" | "mupen64plus" | "parallel_n64" | "arq_n64" | "flycast" | "nodosumi" => 5,
        _ => 10,
    }
}

/// Cadence for `boot_wait` `glReadPixels` on 3D cores: sample frame 0/1 immediately and every 4th frame thereafter.
fn should_sample_boot_wait(frames: u64) -> bool {
    frames <= 1 || frames % 4 == 0
}

/// Whether fast-forward skips video and audio on non-final emulated frames in a refresh.
/// Software and 2D cores (including devices where `gfx` is `None`) can skip intermediate frames;
/// hardware-rendered 3D cores (`gfx.hw` or Brick GLES) must render every frame.
fn fast_forward_skip(ff: Option<pocket_ui::play_speed::FastForward>, gfx_has_hw: bool, has_brick_gles: bool) -> bool {
    ff.is_some() && !gfx_has_hw && !has_brick_gles
}

/// Whether Continue's freeze guard judges this refresh. Hardware-rendered 3D cores on either
/// Linux GL or Brick GLES leave no software frame here and are excluded.
fn freeze_guard_eligible(judged: bool, ran: u32, dark: bool, gfx_has_hw: bool, has_brick_gles: bool) -> bool {
    judged && ran > 0 && !dark && !gfx_has_hw && !has_brick_gles
}

#[cfg(test)]
#[path = "pocket_core/quit_regression.rs"]
mod psp_quit_regression;

#[cfg(test)]
#[path = "pocket_core/save_safety.rs"]
mod save_safety;

#[cfg(test)]
#[path = "pocket_core/hardcore_rules.rs"]
mod hardcore_rules;

#[cfg(test)]
#[path = "pocket_core/core_contract.rs"]
mod core_contract;

#[cfg(all(test, feature = "brick"))]
#[path = "pocket_core/brick_picture_start.rs"]
mod brick_picture_start;

#[cfg(all(test, feature = "brick"))]
#[path = "pocket_core/ritual_render.rs"]
mod ritual_render;

#[cfg(feature = "brick")]
impl App {
    /// The direct way (`brick_gles::Direct`): the pause menu takes the screen; the frame on show goes into the game's window first, read back
    /// once, so the bridge, the menu's picture and the previews have it.
    fn brick_release(&mut self) {
        let Some(frame) = self.brick_gles.as_mut().and_then(|h| h.release()) else { return };
        self.last_frame = Some(frame);
        self.draw();
    }

    /// The direct way with the screen taken: the frame on it with the overlay, swapped under the stall guard like the GL path's swap.
    /// No picture in pocket-core's own hands meanwhile (`last_frame`): what needs one reads it (`hw_snapshot`).
    fn brick_direct_show(&mut self) {
        self.last_frame = None;
        let (Some(h), hud) = (self.brick_gles.as_mut(), &mut self.hud) else { return };
        PROGRESS.display(|| h.show(hud));
    }
}

/// A picture kept for a moment's photo (`album_keep`): the frame, or on the Brick's direct way a copy on the GPU (`BrickGles::keep`),
/// read back only when the photo is taken.
enum Kept {
    Frame(Frame),
    #[cfg(feature = "brick")]
    Gpu(usize),
}


/// A core that draws in GL, through our own context (`gfx_hw`) or the card's GLES bridge (`brick_gles`): its states are
/// never serialized every frame (run-ahead, Earlier's in-play captures) and Pixel Path calls its source hardware-rendered.
fn core_renders_in_gl(gfx_hw: bool, brick_gles: bool) -> bool {
    gfx_hw || brick_gles
}

#[cfg(test)]
mod gl_core_tests {
    /// A GLES-3 core on the card's bridge (N64 on BaseOS) has no `gfx.hw`: it still counts as hardware-rendered, so
    /// run-ahead refuses it, Earlier takes its moments only in quiet, and Pixel Path says "hw". Red before: only `gfx.hw`
    /// was asked, and run-ahead serialized GLideN64 every frame.
    #[test]
    fn a_core_on_the_gles_bridge_is_hardware_rendered_everywhere() {
        assert!(super::core_renders_in_gl(false, true));
        assert!(super::core_renders_in_gl(true, false));
        assert!(!super::core_renders_in_gl(false, false));
        let hw = super::core_renders_in_gl(false, true);
        assert_eq!(pocket_ui::timeline::moment(hw, Some(0.1), Some(1024), 16.6), pocket_ui::timeline::Moment::Quiet);
        assert_eq!(pocket_ui::timeline::moment(false, Some(0.1), Some(1024), 16.6), pocket_ui::timeline::Moment::InPlay);
    }
}
