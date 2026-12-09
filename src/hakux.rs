//! Xbox games: hakuX (rfandango's Xbox emulator, libretro/Linux port by portare-ch) played by ROCKNIX's RetroArch as a
//! standalone guest of the pause menu (`standalone::Emu::Hakux`). docs/XBOX.md has the whole story.
//!
//! - The core ships in pocket-ui's own folder (`DIR`), never in ROCKNIX's libretro folder; RetroArch is started with
//!   `-L` on it, ROCKNIX's global `retroarch.cfg` and an appendconfig of ours (`appendconfig`) that wins over it.
//! - The appendconfig makes the game fullscreen on Vulkan, takes the RetroArch hotkeys that clash with pocket-ui's
//!   HOME away, keeps every file of the game (HDD image, caches, saves, screenshots) under pocket-ui's data folder
//!   (`<data>/hakux`, never in `roms/xbox`) and opens RetroArch's network commands on a port picked for this session.
//! - Quit is RetroArch's own `QUIT` command; `standalone` falls back to signals and the process group.
//! - Save states are experimental and off by default: the Options row "Save states" (`STATES_KEY`, `states_for`) turns
//!   them on for a game whose core has them (hakuX-lr 0.37 and later). The shipped `.info` keeps `savestate = "false"`;
//!   for such a start `prepare` points RetroArch at a copy that says `true` (`info_with_states`), since RetroArch refuses
//!   every state command of a core whose `.info` says false. Every Xbox state passes through `TRANSIT_SLOTS` and is only
//!   renamed into place once the core said it was saved and the file checks out (`CoreLog`, `check_state_file`).

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Where the core and its `.info` live (the install package puts them there; the release folders don't hold them,
/// so an update of pocket-ui leaves them as they are).
pub const DIR: &str = "/storage/pocket-ui/hakux";
pub const CORE_FILE: &str = "hakux_libretro.so";
pub const INFO_FILE: &str = "hakux_libretro.info";
/// ROCKNIX's RetroArch and its global configuration, which our appendconfig is laid over.
pub const RETROARCH: &str = "/usr/bin/retroarch";
pub const GLOBAL_CFG: &str = "/storage/.config/retroarch/retroarch.cfg";
/// RetroArch's own default is 55355 (`control::retroarch`, ROCKNIX's RetroArch games); a game of ours never uses it, so a
/// command meant for one can't reach the other.
const FALLBACK_PORT: u16 = 55359;

/// What the pause menu says in place of Save and Load while the core has no save states.
pub const NO_STATES: &str = "No save states for Xbox games yet: save in the game before you quit.";

pub fn core_path() -> PathBuf {
    Path::new(DIR).join(CORE_FILE)
}

/// The core and RetroArch are there: Xbox games can start from the shelf.
pub fn installed() -> bool {
    installed_in(Path::new(DIR), Path::new(RETROARCH))
}

fn installed_in(dir: &Path, retroarch: &Path) -> bool {
    dir.join(CORE_FILE).is_file() && dir.join(INFO_FILE).is_file() && retroarch.exists()
}

/// These ROCKNIX Snapdragon handhelds have Vulkan 1.3 through Turnip and enough RAM for hakuX.
/// The RG556 (Unisoc T820) is included for on-device hakuX testing.
pub fn supported(device: &crate::device::Device) -> bool {
    use crate::device::Model;
    device.is_sm8550() || matches!(device.model, Some(Model::MiniV1 | Model::MiniV2 | Model::Pocket5 | Model::Flip2 | Model::Rg556))
}

/// A running ROCKNIX release can carry hakuX in its app archive. The updater in the previous
/// version already extracts it here. Publish it beside the releases so rollback and pruning keep it.
#[cfg(target_os = "linux")]
pub fn seed_running_release(root: &Path) -> std::io::Result<()> {
    if !supported(crate::device::current()) { return Ok(()); }
    let exe = std::env::current_exe()?;
    let Some(release) = exe.parent().filter(|p| p.parent() == Some(root.join("releases").as_path())) else {
        return Ok(());
    };
    seed_bundle(&release.join("hakux"), root)
}

#[cfg(target_os = "linux")]
fn bundle_version(dir: &Path) -> Option<String> {
    let info = std::fs::read_to_string(dir.join(INFO_FILE)).ok()?;
    info.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "display_version").then(|| value.trim().trim_matches('"').to_string())
    })
}

#[cfg(target_os = "linux")]
fn bundle_usable(dir: &Path) -> bool {
    use std::io::Read;
    let mut header = [0; 4];
    std::fs::File::open(dir.join(CORE_FILE)).and_then(|mut f| f.read_exact(&mut header)).is_ok()
        && header == *b"\x7fELF"
        && dir.join(INFO_FILE).is_file()
}

#[cfg(target_os = "linux")]
fn bundle_sums_match(dir: &Path, sums: &Path) -> bool {
    Command::new("sha256sum").arg("-c").arg(sums).current_dir(dir)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .status().is_ok_and(|s| s.success())
}

/// Verifies a staged hakuX bundle before activation: `.info` has a `display_version`, `.so` is an ELF,
/// and `SHA256SUMS` is present and matches every listed file.
#[cfg(target_os = "linux")]
pub(crate) fn verify_bundle(source: &Path) -> std::io::Result<()> {
    use std::io;
    bundle_version(source).ok_or_else(|| io::Error::other("hakuX bundle has no version"))?;
    let sums = source.join("SHA256SUMS");
    if !bundle_usable(source) || !sums.is_file() || !bundle_sums_match(source, &sums) {
        return Err(io::Error::other("hakuX bundle failed its checksum"));
    }
    Ok(())
}

/// True when `root/hakux` is missing, unusable, lacks a verified `SHA256SUMS` (so truncated legacy
/// binaries that kept the 4-byte ELF header never evade repair), or is older than `offered_version`.
/// Preserves a usable manually-installed newer core.
#[cfg(target_os = "linux")]
pub fn needs_update(root: &Path, offered_version: &str) -> bool {
    let target = root.join("hakux");
    if !bundle_usable(&target) { return true; }
    let cur = bundle_version(&target);
    if cur.as_deref().is_some_and(|v| crate::update::newer(offered_version, v)) {
        return true;
    }
    let old_sums = target.join("SHA256SUMS");
    if !offered_version.is_empty() && cur.as_deref().is_some_and(|v| crate::update::newer(v, offered_version)) {
        return old_sums.is_file() && !bundle_sums_match(&target, &old_sums);
    }
    !old_sums.is_file() || !bundle_sums_match(&target, &old_sums)
}

#[cfg(target_os = "linux")]
fn seed_bundle(source: &Path, root: &Path) -> std::io::Result<()> {
    seed_bundle_checked(source, root, false)
}

#[cfg(target_os = "linux")]
pub(crate) fn seed_bundle_checked(source: &Path, root: &Path, verify_existing: bool) -> std::io::Result<()> {
    use std::fs;
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    if !source.is_dir() { return Ok(()); }
    let target = root.join("hakux");
    let current = bundle_version(&target);
    let bundled = bundle_version(source).ok_or_else(|| io::Error::other("hakuX bundle has no version"))?;
    let old_sums = target.join("SHA256SUMS");
    let sums = source.join("SHA256SUMS");
    let older = current.as_deref().is_some_and(|v| crate::update::newer(&bundled, v));
    let newer_live = current.as_deref().is_some_and(|v| crate::update::newer(v, &bundled));
    let same = current.as_deref() == Some(bundled.as_str());
    if !older && bundle_usable(&target) {
        // Check listed checksums on an actual upgrade, including older/unversioned installs without
        // SHA256SUMS. When `verify_existing` is set and SHA256SUMS is missing on a non-newer install
        // (same version or unversioned legacy core), replace it with the verified bundle so
        // `needs_update` and `seed_bundle_checked` agree and future checks verify locally.
        // Preserve a manually installed strictly newer core when its files are usable.
        let check_now = verify_existing || root.join("update-pending").is_file();
        if !check_now || if old_sums.is_file() { bundle_sums_match(&target, &old_sums) }
            else if verify_existing { newer_live }
            else { !same || bundle_sums_match(&target, &sums) } {
            return Ok(());
        }
    }
    if !bundle_usable(source) || !bundle_sums_match(source, &sums) {
        return Err(io::Error::other("hakuX bundle failed its checksum"));
    }
    let stage = root.join(format!(".hakux-seed-{}", std::process::id()));
    if stage.is_dir() { fs::remove_dir_all(&stage)?; }
    fs::create_dir(&stage)?;
    let result = (|| {
        let status = Command::new("cp").arg("-a").arg(source.join(".")).arg(&stage).status()?;
        if !status.success() { return Err(io::Error::other("could not copy hakuX bundle")); }
        crate::fsutil::sync_tree(&stage)?;
        if !target.exists() {
            crate::fsutil::rename_no_replace(&stage, &target)?;
        } else {
            // Exchange whole directories on STORAGE (ext4). Power loss leaves the old or the
            // new bundle in place, including its matching core info and licence files.
            let from = std::ffi::CString::new(stage.as_os_str().as_bytes())?;
            let to = std::ffi::CString::new(target.as_os_str().as_bytes())?;
            // SAFETY: the two paths are NUL-terminated and outlive the syscall.
            let rc = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, from.as_ptr(),
                libc::AT_FDCWD, to.as_ptr(), libc::RENAME_EXCHANGE) };
            if rc != 0 { return Err(io::Error::last_os_error()); }
        }
        crate::fsutil::sync_dir(root);
        Ok(())
    })();
    if stage.is_dir() { let _ = fs::remove_dir_all(&stage); }
    result
}

/// Whether the core's `.info` says it has save states (RetroArch's own source for it: its menu and run-ahead read the same key).
pub fn states_supported(info: &str) -> bool {
    info.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix("savestate").and_then(|r| r.trim_start().strip_prefix('=')).is_some_and(|v| v.trim().trim_matches('"') == "true")
    })
}

/// An `.info` file on the card says the core has save states (`states_supported`), a missing or damaged one that it hasn't.
#[cfg(test)]
fn core_has_states_in(info: &Path) -> bool {
    std::fs::read_to_string(info).is_ok_and(|i| states_supported(&i))
}

/// system.cfg keys of the Options page (`emu_settings::XBOX`): per game (`xbox["<file>"].<key>`) or for all Xbox games (`xbox.<key>`).
pub const RESOLUTION_KEY: &str = "pocket_resolution";
pub const SCALING_KEY: &str = "pocket_scaling";

/// The picture size, as the core's render scale: 1 is the Xbox's own 640x480, 2 is twice that.
pub const DEFAULT_SCALE: &str = "1";

/// The render scale of a game nobody has set: 2x on the SM8550 handhelds (Odin 2 Mini measured: 2x held the same 58 guest fps
/// and 48 new images per second as 1x, GPU 27 % against 10 %, no hotter), the Xbox's own size elsewhere.
pub fn default_scale() -> &'static str {
    if crate::device::current().is_sm8550() { "2" } else { DEFAULT_SCALE }
}

/// Screen scaling, the names of pocket-core's Options → Picture → Screen scaling (`options.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scaling {
    /// As large as fits in the core's shape (4:3, or 16:9 with the widescreen screen format), black bars.
    Aspect,
    /// The whole 1240x1080 panel; the picture stretches.
    Fullscreen,
    /// Whole-number multiples of the picture's height.
    Integer,
}

/// What the player chose for a game (`emu_settings::XBOX`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// The core's `hakux_render_scale`: "1" to "4" (we offer 1 and 2).
    pub render_scale: String,
    pub scaling: Scaling,
}

impl Default for Picture {
    fn default() -> Picture {
        Picture { render_scale: DEFAULT_SCALE.into(), scaling: Scaling::Aspect }
    }
}

/// The game's picture settings from system.cfg's text: its own key, then the Xbox's, then the defaults.
pub fn picture_of(cfg: &str, file: &str) -> Picture {
    picture_with_default(cfg, file, default_scale())
}

fn picture_with_default(cfg: &str, file: &str, default_scale: &str) -> Picture {
    let get = |key: &str| crate::emu_settings::es_get(cfg, "xbox", file, key);
    Picture {
        render_scale: get(RESOLUTION_KEY).filter(|v| matches!(v.as_str(), "1" | "2" | "3" | "4")).unwrap_or_else(|| default_scale.into()),
        scaling: match get(SCALING_KEY).as_deref() {
            Some("fullscreen") => Scaling::Fullscreen,
            Some("integer") => Scaling::Integer,
            _ => Scaling::Aspect,
        },
    }
}

/// Everything under pocket-ui's data folder that the game writes.
pub fn data_in(data_dir: &Path) -> PathBuf {
    data_dir.join("hakux")
}

/// The core's options at every start: hakuX's own defaults and the game's resolution (the core reads it once, before the
/// console boots). RetroArch's menu is off, so nobody changes the others meanwhile.
///
/// The console's network cable stays out and its memory at the retail 64 MB: hakuX-lr (0.37 and later) refuses save
/// states when the network is or was on since the game opened, or with 128/256 MB (`retro_serialize_size` in its
/// `native/libretro/core.c`). Its own default is network on (Insignia and system link at once), which pocket-ui offers
/// no way to set up (no dashboard, no RetroArch menu), so nothing a player uses is lost.
pub fn core_options(p: &Picture) -> String {
    format!(
        "hakux_render_scale = \"{}\"\nhakux_crop_overscan = \"enabled\"\nhakux_screen_format = \"normal\"\nhakux_language = \"english\"\nhakux_video_region = \"auto\"\nhakux_network = \"disabled\"\nhakux_console_ram = \"64\"\nhakux_ram_patch = \"disabled\"\n",
        p.render_scale
    )
}

/// RetroArch keys that open its menu, close the game or act on states, taken away so only pocket-ui's HOME (pause menu)
/// reaches the player: RetroArch's menu over pocket-ui's would pause the game twice, a hotkey exit would skip the Quit.
const NO_HOTKEYS: &[&str] = &[
    "input_menu_toggle",
    "input_menu_toggle_btn",
    "input_exit_emulator",
    "input_exit_emulator_btn",
    "input_close_content",
    "input_close_content_btn",
    "input_enable_hotkey_btn",
    "input_save_state",
    "input_save_state_btn",
    "input_load_state",
    "input_load_state_btn",
    "input_state_slot_increase",
    "input_state_slot_increase_btn",
    "input_state_slot_decrease",
    "input_state_slot_decrease_btn",
    "input_pause_toggle",
    "input_pause_toggle_btn",
    "input_reset",
    "input_reset_btn",
    "input_game_focus_toggle",
    "input_game_focus_toggle_btn",
    "input_fps_toggle_btn",
    "input_toggle_fast_forward_btn",
    "input_hold_fast_forward_btn",
    "input_rewind_btn",
    "input_screenshot_btn",
    "input_shader_toggle_btn",
    "input_toggle_fullscreen_btn",
    "input_ai_service_btn",
    "input_recording_toggle_btn",
    "input_streaming_toggle_btn",
    "input_overlay_next_btn",
    "input_disk_eject_toggle_btn",
    "input_disk_next_btn",
    "input_disk_prev_btn",
    "input_cheat_index_plus_btn",
    "input_cheat_index_minus_btn",
    "input_cheat_toggle_btn",
    "input_audio_mute_btn",
    "input_volume_up_btn",
    "input_volume_down_btn",
    "input_netplay_game_watch_btn",
    "input_slowmotion_btn",
    "input_frame_advance_btn",
    "input_grab_mouse_toggle_btn",
    "input_osk_toggle_btn",
];

/// The appendconfig: what a hakuX game needs on top of ROCKNIX's `retroarch.cfg`. `data` is `data_in(..)`; `states_dir`
/// is where RetroArch keeps save states, which only count once the core has them; `info_dir` holds the core's `.info`
/// (`DIR`, or the copy with save states that `prepare` writes).
pub fn appendconfig(data: &Path, states_dir: &Path, info_dir: &Path, port: u16, picture: &Picture) -> String {
    let d = |sub: &str| data.join(sub).display().to_string();
    let mut c = String::from("# Written by pocket-ui at every Xbox start (src/hakux.rs); changes here don't last.\n");
    let mut set = |k: &str, v: &str| c.push_str(&format!("{k} = \"{v}\"\n"));
    // Picture: fullscreen on the Vulkan device the core negotiates, nothing between the core and the screen.
    set("video_driver", "vulkan");
    set("video_context_driver", "wayland");
    set("video_fullscreen", "true");
    set("video_windowed_fullscreen", "true");
    set("video_threaded", "false");
    set("video_vsync", "true");
    // Pacing: RetroArch's own clock at the core's 59.94 Hz, not the audio's. With audio_sync on, RetroArch blocks in each
    // audio write until PipeWire takes the next quantum (ROCKNIX forces 1024 frames: 21.3 ms), so retro_run comes in
    // bursts 46.9 times a second and RetroArch took only ~47.5 new pictures a second from the core's 59.9 (Mini V2 and
    // Odin 2 Mini alike). audio_sync off alone lets Mesa's Wayland swapchain run the loop at ~62.5 Hz, and the core's
    // sound, made as fast as retro_run takes it, then runs 4 % ahead. With RetroArch's own limiter (vrr_runloop_enable)
    // on the Mini V2: 59.94 retro_run/s, 59.9 new pictures a second at 59.9 guest fps, the core's audio at 1500 frames/s
    // with no short period, no xrun (docs/XBOX.md "Frame pacing").
    set("audio_sync", "false");
    set("vrr_runloop_enable", "true");
    set("video_shader_enable", "false");
    // RetroArch's aspect_ratio_index (setsettings.sh's CORE_RATIOS): 22 core provided, 24 full; integer scaling is its own switch.
    set("aspect_ratio_index", if picture.scaling == Scaling::Fullscreen { "24" } else { "22" });
    set("video_scale_integer", if picture.scaling == Scaling::Integer { "true" } else { "false" });
    set("video_fps_show", "false");
    set("run_ahead_enabled", "false");
    set("preemptive_frames_enable", "false");
    set("video_gpu_screenshot", "true");
    // Where everything goes: the HDD image, caches and saves of the console, never next to the ISO.
    set("savefile_directory", &d("save"));
    set("system_directory", &d("system"));
    set("cache_directory", &d("cache"));
    set("screenshot_directory", &d("screenshots"));
    // core_options_path is the file of the *global* options: RetroArch reads it only with this on (else <config>/hakuX/hakuX.opt).
    set("global_core_options", "true");
    set("core_options_path", &d("core-options.cfg"));
    set("content_history_path", &d("history.lpl"));
    set("content_favorites_path", &d("favorites.lpl"));
    set("savestate_directory", &states_dir.display().to_string());
    set("libretro_directory", DIR);
    set("libretro_info_path", &info_dir.display().to_string());
    // One small `.info` to read: no cache file of RetroArch's beside it that could outlive a change of the copy.
    set("core_info_cache_enable", "false");
    set("savefiles_in_content_dir", "false");
    set("savestates_in_content_dir", "false");
    set("sort_savefiles_enable", "false");
    set("sort_savefiles_by_content_enable", "false");
    set("sort_savestates_enable", "false");
    set("sort_savestates_by_content_enable", "false");
    set("screenshots_in_content_dir", "false");
    set("content_history_write", "false");
    set("history_list_enable", "false");
    set("config_save_on_exit", "false");
    // ROCKNIX's retroarch.cfg has quit_press_twice on, which makes RetroArch ignore a single QUIT command (measured on the
    // Mini V2: a QUIT sent to the running game did nothing, SIGTERM only worked after a 10 s wait).
    set("quit_press_twice", "false");
    set("auto_overrides_enable", "false");
    set("auto_remaps_enable", "false");
    set("auto_shaders_enable", "false");
    set("savestate_auto_load", "false");
    set("savestate_auto_save", "false");
    // hakuX-lr's states carry the game's cache drive (15 to 250+ MiB, its blobs already gzip'd): ROCKNIX's rzip on top
    // only costs time on one core. pocket-ui writes each state's `<file>.png` preview itself (`slots`), the name
    // RetroArch's thumbnail would take. Rewind asks for a state every frame; the core refuses that anyway.
    set("savestate_file_compression", "false");
    set("savestate_thumbnail_enable", "false");
    set("rewind_enable", "false");
    set("cheevos_enable", "false");
    // Our pause menu does the pausing; RetroArch's own menu and hotkeys stay out of the way.
    set("menu_pause_libretro", "true");
    set("pause_nonactive", "false");
    set("menu_swap_ok_cancel_buttons", "false");
    set("menu_toggle_gamepad_combo", "0");
    set("menu_show_start_screen", "false");
    set("notification_show_when_menu_is_alive", "false");
    for k in NO_HOTKEYS {
        set(k, "nul");
    }
    // The commands pocket-ui sends (`send`), on a port of this session.
    set("network_cmd_enable", "true");
    set("network_cmd_port", &port.to_string());
    set("stdin_cmd_enable", "false");
    c
}

/// A UDP port on localhost that nobody holds right now.
fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0").and_then(|s| s.local_addr()).map_or(FALLBACK_PORT, |a| a.port())
}

/// What `prepare` made for the game about to start.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub port: u16,
    pub config: PathBuf,
    /// The game this start is for, and whether it has save states (`states_for`), decided once for the whole start.
    pub rom: PathBuf,
    pub states: bool,
}

static PREPARED: Mutex<Option<Prepared>> = Mutex::new(None);

/// Makes the folders, the core options and the appendconfig for one start (before the process is spawned) and
/// remembers the port. None when the files can't be written.
pub fn prepare(data_dir: &Path, rom: &Path) -> Option<Prepared> {
    // An earlier start's decision and port never stand for this one, also when this one can't be prepared.
    if let Ok(mut p) = PREPARED.lock() {
        *p = None;
    }
    let data = data_in(data_dir);
    for sub in ["save", "system", "cache", "screenshots"] {
        std::fs::create_dir_all(data.join(sub)).ok()?;
    }
    let cfg = std::fs::read_to_string(crate::emu_settings::SYSTEM_CFG).unwrap_or_default();
    let file = rom.file_name().and_then(|f| f.to_str()).unwrap_or_default();
    let picture = picture_of(&cfg, file);
    crate::fsutil::write_atomic(&data.join("core-options.cfg"), core_options(&picture).as_bytes()).ok()?;
    // RetroArch ignores a savestate_directory that isn't there ("is not a directory, ignoring", seen on the Mini V2) and
    // would write next to its own config instead. Not fatal: the game runs without states.
    let states_dir = crate::slots::states_dir().join("xbox");
    let states_dir_there = std::fs::create_dir_all(&states_dir).is_ok();
    let shipped = std::fs::read_to_string(Path::new(DIR).join(INFO_FILE)).unwrap_or_default();
    let states = states_dir_there && states_in(&shipped, &cfg, file);
    // The shipped `.info` stays as the bundle's checksums have it; a start with states gets a copy that says so.
    let info_dir = if states && !states_supported(&shipped) {
        let dir = data.join("info");
        let written = std::fs::create_dir_all(&dir).is_ok()
            && crate::fsutil::write_atomic(&dir.join(INFO_FILE), info_with_states(&shipped).as_bytes()).is_ok();
        if !written {
            println!("hakux: the core info for save states could not be written; this start has none");
        }
        written.then_some(dir)
    } else {
        None
    };
    let states = states && (info_dir.is_some() || states_supported(&shipped));
    let port = free_port();
    let config = data.join("pocket-ui.cfg");
    let info_path = info_dir.unwrap_or_else(|| PathBuf::from(DIR));
    crate::fsutil::write_atomic(&config, appendconfig(&data, &states_dir, &info_path, port, &picture).as_bytes()).ok()?;
    println!("hakux: save states {}", if states { "on (experimental)" } else { "off" });
    let p = Prepared { port, config, rom: rom.to_path_buf(), states };
    *PREPARED.lock().ok()? = Some(p.clone());
    Some(p)
}

#[cfg(test)]
fn picture_at(cfg: &Path, rom: &Path) -> Picture {
    let text = std::fs::read_to_string(cfg).unwrap_or_default();
    picture_of(&text, rom.file_name().and_then(|f| f.to_str()).unwrap_or_default())
}

/// The command that starts the game: ROCKNIX's RetroArch on our core with our appendconfig (`prepare` has run).
pub fn command(rom: &Path) -> Command {
    let prepared = PREPARED.lock().ok().and_then(|p| p.clone());
    let mut c = Command::new(RETROARCH);
    c.arg("--config").arg(GLOBAL_CFG);
    if let Some(p) = prepared {
        c.arg("--appendconfig").arg(p.config);
    }
    c.arg("-L").arg(core_path()).arg(rom);
    c
}

/// The port of the running game's RetroArch.
pub fn port() -> u16 {
    PREPARED.lock().ok().and_then(|p| p.as_ref().map(|p| p.port)).unwrap_or(FALLBACK_PORT)
}

/// Sends one RetroArch network command (`QUIT`, `SAVE_STATE_SLOT 1`, …) to this game's RetroArch.
pub fn send(cmd: &str) -> bool {
    send_to(port(), cmd)
}

fn send_to(port: u16, cmd: &str) -> bool {
    UdpSocket::bind("127.0.0.1:0").and_then(|s| s.send_to(cmd.as_bytes(), ("127.0.0.1", port))).is_ok()
}

/// RetroArch's `GET_STATUS` answer ("GET_STATUS PLAYING xbox,<content>,crc32=…"), None when it doesn't answer in time.
pub fn status() -> Option<String> {
    let s = UdpSocket::bind("127.0.0.1:0").ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_millis(400))).ok()?;
    s.send_to(b"GET_STATUS", ("127.0.0.1", port())).ok()?;
    let mut buf = [0u8; 512];
    let n = s.recv(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf[..n]).trim().to_string())
}

/// The game runs (not just RetroArch's start-up).
pub fn playing(status: &str) -> bool {
    status.starts_with("GET_STATUS PLAYING")
}

/// The slot numbers RetroArch takes for pocket-ui's states: its manual slots, `-1` for the auto state it names
/// `<game>.state.auto`, and 98 for "Before load".
pub const AUTO_SLOT: i32 = -1;
pub const UNDO_SLOT: i32 = 98;
/// "Previous quit" (`states::Target::Prev`): the auto state a Quit replaced.
pub const PREV_SLOT: i32 = 97;

pub fn save_command(slot: i32) -> String {
    format!("SAVE_STATE_SLOT {slot}")
}

pub fn load_command(slot: i32) -> String {
    format!("LOAD_STATE_SLOT {slot}")
}

/// RetroArch's state file names: `<game>.state` (slot 0), `.state<N>`, `.state.auto`.
pub fn state_file(dir: &Path, base: &str, slot: i32) -> PathBuf {
    dir.join(match slot {
        -1 => format!("{base}.state.auto"),
        0 => format!("{base}.state"),
        n => format!("{base}.state{n}"),
    })
}

/// The slots every Xbox state passes through (`.state96`, `.state95`, in turn): RetroArch writes a state in place, and a
/// 250 MiB write cut short (Quit's last resort, power, memory) would leave neither the old state nor the new one. The state
/// is written there and renamed over its real name only once it is whole (`standalone::hakux_save`). Two in turn: a save
/// that ran out of time may still be written by RetroArch later, and must never pass for the next one.
pub const TRANSIT_SLOTS: [i32; 2] = [96, 95];

/// system.cfg key of the Options row "Save states" (`emu_settings::XBOX`): `on` turns them on for this game
/// (`xbox["<file>"].pocket_states`) or all Xbox games (`xbox.pocket_states`). Off by default: they are a beta of the core,
/// tested by its authors on x86-64 only.
pub const STATES_KEY: &str = "pocket_states";

/// hakuX-lr's first version with save states.
const STATES_SINCE: (u32, u32, u32) = (0, 37, 0);

/// The player turned save states on for this game (or for all Xbox games).
pub fn states_chosen(cfg: &str, file: &str) -> bool {
    crate::emu_settings::es_get(cfg, "xbox", file, STATES_KEY).as_deref() == Some("on")
}

/// The core's version from its `.info` (`display_version = "0.38.0 (hakuX-lr)"`).
fn info_version(info: &str) -> Option<(u32, u32, u32)> {
    let v = info.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "display_version").then(|| v.trim().trim_matches('"').to_string())
    })?;
    let mut n = v.split_whitespace().next()?.split('.').map(|p| p.parse::<u32>().ok());
    Some((n.next()??, n.next().flatten().unwrap_or(0), n.next().flatten().unwrap_or(0)))
}

/// The installed core can save states: its `.info` says so, or it is hakuX-lr 0.37 or later (whose states our `.info`
/// keeps hidden until the player turns them on).
pub fn core_can_states(info: &str) -> bool {
    states_supported(info) || info_version(info).is_some_and(|v| v >= STATES_SINCE)
}

/// Whether a start of `file` has save states: the player turned them on, for a core that has them.
fn states_in(info: &str, cfg: &str, file: &str) -> bool {
    core_can_states(info) && states_chosen(cfg, file)
}

/// Whether the running start of `rom` has save states: what `prepare` decided for it (the whole start keeps it, whatever
/// the Options page says meanwhile). A start `prepare` couldn't make ready has none.
pub fn states_this_start(rom: &Path) -> bool {
    PREPARED.lock().ok().and_then(|p| p.clone()).filter(|p| p.rom == rom).is_some_and(|p| p.states)
}

/// Whether a start of `rom` would have save states now: the core's `.info` and system.cfg as they are.
pub fn states_for(rom: &Path) -> bool {
    let info = std::fs::read_to_string(Path::new(DIR).join(INFO_FILE)).unwrap_or_default();
    let cfg = std::fs::read_to_string(crate::emu_settings::SYSTEM_CFG).unwrap_or_default();
    states_in(&info, &cfg, rom.file_name().and_then(|f| f.to_str()).unwrap_or_default())
}

/// The shipped `.info` with save states on, for RetroArch (it refuses every state command of a core whose `.info` says
/// false). Only the two state keys change.
pub fn info_with_states(info: &str) -> String {
    let mut out = String::new();
    for line in info.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim());
        match key {
            Some("savestate") => out.push_str("savestate = \"true\""),
            Some("savestate_features") => out.push_str("savestate_features = \"basic\""),
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    if !info.lines().any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == "savestate")) {
        out.push_str("savestate = \"true\"\nsavestate_features = \"basic\"\n");
    }
    out
}

/// What the core said about a save or a load (its lines on stderr, which RetroArch and pocket-ui share).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// `hakuX-lr: save state: 61.2 MiB of 61.2, … ms` / `hakuX-lr: load state: loaded in … ms`.
    Done,
    /// Refused or failed, with the core's words: the state on the card was not touched by it (a refused load leaves the
    /// running game; a load that failed after its checks starts the game again from its disc).
    Failed(String),
}

/// Whether a save or a load is being watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Save,
    Load,
}

/// One line of the core's: what it says about `act`, if anything.
pub fn said(line: &str, act: Act) -> Option<Said> {
    let rest = line.trim_end().strip_prefix("hakuX-lr: ")?;
    match act {
        Act::Save => {
            if let Some(r) = rest.strip_prefix("save state: ") {
                // "taken for its size" is RetroArch's size question, not the save; "not taken for its size" is retried by
                // the save that follows, which says how it went.
                if r.contains(" MiB of ") {
                    return Some(Said::Done);
                }
                if r.starts_with("asked for every few frames") {
                    return Some(Said::Failed(r.to_string()));
                }
                return None;
            }
            rest.strip_prefix("Save state: ").map(|r| Said::Failed(r.to_string()))
        }
        Act::Load => {
            if let Some(r) = rest.strip_prefix("load state: ") {
                // The core also reports its steps on the way ("the core stopped in 150 ms", "no watchdog over the stop"):
                // only "loaded", a load that gave up ("The game starts again.") or a process that ends decide.
                return if r.starts_with("loaded in ") {
                    Some(Said::Done)
                } else if r.contains("The game starts again.") || r.contains("ending the process") {
                    Some(Said::Failed(r.to_string()))
                } else {
                    None
                };
            }
            rest.strip_prefix("Load state: ").map(|r| Said::Failed(r.to_string()))
        }
    }
}

/// Where pocket-ui's stderr goes, and with it RetroArch's and the core's (`deploy/run-pocket-ui.sh`).
fn log_path() -> PathBuf {
    std::env::var_os("POCKETUI_LOG").map_or_else(|| PathBuf::from("/var/log/pocket-ui.log"), PathBuf::from)
}

/// The log from a mark on: reads only what was added since the last look.
pub struct CoreLog {
    path: PathBuf,
    at: u64,
    partial: Vec<u8>,
    /// The log was there at the mark: then only the core's words confirm, also while the file can't be read for a moment.
    there: bool,
}

impl CoreLog {
    /// From the end of the log as it is now.
    pub fn mark() -> CoreLog {
        CoreLog::mark_at(&log_path())
    }

    pub fn mark_at(path: &Path) -> CoreLog {
        // Readable means it opens: metadata alone can be there for a file pocket-ui may not read.
        let len = std::fs::File::open(path).and_then(|f| f.metadata()).ok().filter(|m| m.is_file()).map(|m| m.len());
        CoreLog { path: path.to_path_buf(), at: len.unwrap_or(0), partial: Vec::new(), there: len.is_some() }
    }

    /// The log was a file pocket-ui could read at the mark (on a device it is; a test run without it has none to wait for).
    pub fn readable(&self) -> bool {
        self.there
    }

    /// What the core has said about `act` since the mark (or the last look), if anything. The launcher may start the log
    /// anew: then it is read from its start.
    pub fn look(&mut self, act: Act) -> Option<Said> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(&self.path).ok()?;
        let len = f.metadata().ok()?.len();
        if len < self.at {
            self.at = 0;
            self.partial.clear();
        }
        f.seek(SeekFrom::Start(self.at)).ok()?;
        let mut new = Vec::new();
        // The core's own traces can be several MB a minute: a look reads at most 8 MiB, the next one the rest.
        let n = f.take(8 << 20).read_to_end(&mut new).ok()?;
        self.at += n as u64;
        self.partial.extend_from_slice(&new);
        let end = self.partial.iter().rposition(|b| *b == b'\n')?;
        let lines: Vec<u8> = self.partial.drain(..=end).collect();
        String::from_utf8_lossy(&lines).lines().find_map(|l| said(l, act))
    }
}

/// Checks a state file RetroArch wrote for hakuX without reading it whole: `RASTATE` version 1, a `MEM ` block that
/// holds a hakuX-lr state (`HXLR` version 1, its own length inside the block, at least one file), the `END ` block right
/// after it, and nothing missing at the end. Err says what is wrong.
pub fn check_state_file(path: &Path) -> Result<u64, &'static str> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|_| "can't be opened")?;
    let size = f.metadata().map_err(|_| "can't be read")?.len();
    let mut head = [0u8; 36];
    f.read_exact(&mut head).map_err(|_| "too short")?;
    if &head[..7] != b"RASTATE" || head[7] != 1 {
        return Err("not a RetroArch state");
    }
    if &head[8..12] != b"MEM " {
        return Err("no core block first");
    }
    let mem = u64::from(u32::from_le_bytes([head[12], head[13], head[14], head[15]]));
    if &head[16..20] != b"HXLR" || u32::from_le_bytes([head[20], head[21], head[22], head[23]]) != 1 {
        return Err("not a hakuX-lr state");
    }
    let inner = u64::from_le_bytes(head[24..32].try_into().map_err(|_| "too short")?);
    let files = u32::from_le_bytes([head[32], head[33], head[34], head[35]]);
    if inner < 4 || 16u64.checked_add(inner).is_none_or(|end| end > mem) || files == 0 {
        return Err("the core's part is cut short");
    }
    let end_at = 16 + mem.div_ceil(8) * 8;
    if size != end_at + 8 {
        return Err("its length doesn't add up");
    }
    let mut end = [0u8; 8];
    f.seek(SeekFrom::Start(end_at)).and_then(|_| f.read_exact(&mut end)).map_err(|_| "cut short")?;
    if &end != b"END \0\0\0\0" {
        return Err("no end block");
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbox_is_only_offered_on_supported_handhelds() {
        for model in ["mini", "miniv2", "rp5", "flip2", "rp6", "odin2mini", "rg556"] {
            assert!(supported(&crate::device::from_override(model)), "{model}");
        }
        for model in ["rg35xx-plus", "r36s", "rg353m", "rg-ds-plus", "Retroid Pocket Classic", "generic"] {
            assert!(!supported(&crate::device::from_override(model)), "{model}");
        }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn xbox_is_unavailable_on_trimui_and_darkos() {
        use crate::device::{self, Model};
        use crate::brick_profile::Board;
        // The own card names its board through POCKETUI_DEVICE. The pak identifies it by the
        // panel instead. Once identified, both use the same capability check.
        let root = crate::testutil::TestDir::new("hakux-trimui");
        for (key, board, framebuffer) in [("brick", Board::Brick, "1024,1536"), ("smartpro", Board::SmartPro, "1280,1440")] {
            let device = device::from_override(key);
            assert_eq!(device.model, Some(Model::Brick(board)));
            assert!(!supported(&device));
            std::fs::create_dir_all(root.join("usr/trimui/bin")).unwrap();
            std::fs::create_dir_all(root.join("mnt/SDCARD/.system")).unwrap();
            std::fs::create_dir_all(root.join("sys/class/graphics/fb0")).unwrap();
            std::fs::write(root.join("usr/trimui/bin/MainUI"), board.name()).unwrap();
            std::fs::write(root.join("sys/class/graphics/fb0/virtual_size"), framebuffer).unwrap();
            let device = device::read(&root);
            assert_eq!(device.model, Some(Model::Brick(board)));
            assert!(!supported(&device));
        }
        for key in ["darkos-r36s", "darkos-rg353m"] {
            let device = device::from_override(key);
            assert!(device.model.is_some(), "{key}");
            assert!(!supported(&device), "{key}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn running_update_seeds_missing_and_repairs_old_or_damaged_xbox_core() {
        use std::fs;
        let root = crate::testutil::TestDir::new("hakux-seed");
        let source = root.join("releases/next/hakux");
        fs::create_dir_all(source.join("licenses")).unwrap();
        let core = b"\x7fELF bundled";
        let info = b"display_version = \"1.3.0\"\n";
        fs::write(source.join(CORE_FILE), core).unwrap();
        fs::write(source.join(INFO_FILE), info).unwrap();
        fs::write(source.join("licenses/COPYING"), b"licence").unwrap();
        fs::write(source.join("SHA256SUMS"), format!("{}  ./{}\n{}  ./{}\n",
            crate::signed_data::sha256_hex(core), CORE_FILE, crate::signed_data::sha256_hex(info), INFO_FILE)).unwrap();
        fs::write(root.join("update-pending"), b"next").unwrap();

        // A damaged source may be left by an incomplete copy. Nothing is installed until
        // both the .info and the exact core bytes are available.
        for (file, good) in [(INFO_FILE, info.as_slice()), (CORE_FILE, core.as_slice())] {
            for (label, payload) in crate::file_faults::faults(good) {
                fs::remove_file(source.join(file)).ok();
                if let Some(bytes) = payload { fs::write(source.join(file), bytes).unwrap(); }
                if fs::read(source.join(file)).is_ok_and(|b| b == good) { continue; }
                assert!(seed_bundle(&source, &root).is_err(), "{file}: {label}");
                assert!(!root.join("hakux").exists(), "{file}: {label}");
            }
            fs::write(source.join(file), good).unwrap();
        }

        let target = root.join("hakux");
        seed_bundle(&source, &root).unwrap();
        assert_eq!(fs::read(target.join(CORE_FILE)).unwrap(), core);
        assert!(target.join("licenses/COPYING").is_file());

        fs::write(target.join("owner-marker"), b"keep").unwrap();
        seed_bundle(&source, &root).unwrap();
        seed_bundle(&root.join("releases/without-xbox/hakux"), &root).unwrap();
        assert!(target.join("owner-marker").is_file());

        fs::write(target.join(CORE_FILE), b"\x7fELF truncated").unwrap();
        seed_bundle(&source, &root).unwrap();
        assert_eq!(fs::read(target.join(CORE_FILE)).unwrap(), core);

        fs::remove_file(target.join("SHA256SUMS")).unwrap();
        fs::write(target.join(INFO_FILE), b"display_version = \"1.4.0\"").unwrap();
        fs::write(target.join(CORE_FILE), b"\x7fELF newer").unwrap();
        seed_bundle(&source, &root).unwrap();
        assert_eq!(fs::read(target.join(CORE_FILE)).unwrap(), b"\x7fELF newer");
        fs::write(target.join(INFO_FILE), b"display_version = \"1.2.0\"").unwrap();
        seed_bundle(&source, &root).unwrap();
        assert_eq!(fs::read(target.join(CORE_FILE)).unwrap(), core);
    }

    #[test]
    fn file_source_rule_hakux_settings() {
        let d = crate::testutil::TestDir::new("hakux-file-rule");
        let info = d.join(INFO_FILE);
        for (label, bytes) in crate::file_faults::faults(b"savestate = \"true\"\n") {
            let _ = std::fs::remove_file(&info);
            if let Some(bytes) = bytes { std::fs::write(&info, bytes).unwrap(); }
            let yes = core_has_states_in(&info);
            if label == "valid" { assert!(yes); }
            if !yes { assert!(!NO_STATES.trim().is_empty()); }
        }
        let cfg = d.join("system.cfg");
        for (label, bytes) in crate::file_faults::faults(b"xbox.pocket_resolution=3\nxbox.pocket_scaling=integer\n") {
            let _ = std::fs::remove_file(&cfg);
            if let Some(bytes) = bytes { std::fs::write(&cfg, bytes).unwrap(); }
            let picture = picture_at(&cfg, Path::new("Rule.iso"));
            assert!(!picture.render_scale.is_empty());
            if label == "valid" { assert_eq!(picture.render_scale, "3"); assert_eq!(picture.scaling, Scaling::Integer); }
        }
        // Save states: only a whole `on` turns them on; a damaged or missing system.cfg leaves them off.
        let shipped = include_str!("../deploy/hakux/hakux_libretro.info");
        for (label, bytes) in crate::file_faults::faults(b"xbox.pocket_states=on\n") {
            let _ = std::fs::remove_file(&cfg);
            if let Some(bytes) = bytes { std::fs::write(&cfg, bytes).unwrap(); }
            let on = states_in(shipped, &std::fs::read_to_string(&cfg).unwrap_or_default(), "Rule.iso");
            if label == "valid" { assert!(on); }
        }
    }

    const INFO_NO: &str = "display_name = \"Microsoft - Xbox (hakuX)\"\nsavestate = \"false\"\nsavestate_features = \"null\"\n";

    #[test]
    fn states_follow_the_core_info() {
        assert!(!states_supported(INFO_NO), "the shipped info says no save states");
        assert!(states_supported(&INFO_NO.replace("\"false\"\nsavestate_f", "\"true\"\nsavestate_f")));
        assert!(states_supported("savestate=true\n"));
        assert!(!states_supported("# savestate = \"true\"\n"), "a comment says nothing");
        assert!(!states_supported("savestate_features = \"true\"\n"), "another key");
        assert!(!states_supported(""));
        // The info file that ships with the core (deploy/hakux) is the one the rule applies to.
        assert!(!states_supported(include_str!("../deploy/hakux/hakux_libretro.info")));
    }

    #[test]
    fn appendconfig_keeps_the_game_out_of_the_roms_and_off_the_ra_menu() {
        let data = Path::new("/storage/.config/pocket-ui/hakux");
        let c = appendconfig(data, Path::new("/storage/roms/savestates/xbox"), Path::new(DIR), 41234, &Picture::default());
        assert!(!c.contains("/storage/roms/xbox"), "nothing is written into the ROM folder");
        for (k, v) in [
            ("video_driver", "vulkan"),
            ("video_fullscreen", "true"),
            ("video_vsync", "true"),
            ("audio_sync", "false"),
            ("vrr_runloop_enable", "true"),
            ("network_cmd_enable", "true"),
            ("network_cmd_port", "41234"),
            ("savefile_directory", "/storage/.config/pocket-ui/hakux/save"),
            ("system_directory", "/storage/.config/pocket-ui/hakux/system"),
            ("savestate_directory", "/storage/roms/savestates/xbox"),
            ("global_core_options", "true"),
            ("config_save_on_exit", "false"),
            ("quit_press_twice", "false"),
            ("input_menu_toggle_btn", "nul"),
            ("input_exit_emulator_btn", "nul"),
            ("savestate_auto_save", "false"),
            ("savestate_file_compression", "false"),
            ("savestate_thumbnail_enable", "false"),
            ("rewind_enable", "false"),
        ] {
            assert!(c.lines().any(|l| l == format!("{k} = \"{v}\"")), "{k} = {v} in:\n{c}");
        }
        // Every key once: RetroArch takes the last, but a repeat means two rules fight.
        let mut keys: Vec<&str> = c.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split(" = ").next()).collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    #[test]
    fn the_picture_follows_the_game_then_the_xbox_then_the_defaults() {
        let file = "Jade Empire (USA).iso";
        assert_eq!(picture_with_default("", file, DEFAULT_SCALE), Picture::default());
        assert_eq!(picture_with_default("", file, "2").render_scale, "2", "the device's default when nothing is set");
        assert_eq!(picture_with_default("xbox.pocket_resolution=1\n", file, "2").render_scale, "1", "a chosen Original stays");
        assert_eq!(Picture::default().scaling, Scaling::Aspect);
        let cfg = format!("xbox.{RESOLUTION_KEY}=2\nxbox.{SCALING_KEY}=fullscreen\nxbox[\"{file}\"].{SCALING_KEY}=integer\nxbox[\"{file}\"].{RESOLUTION_KEY}=1\n");
        assert_eq!(picture_of(&cfg, file), Picture { render_scale: "1".into(), scaling: Scaling::Integer }, "the game's own keys win");
        assert_eq!(picture_of(&cfg, "Other.iso"), Picture { render_scale: "2".into(), scaling: Scaling::Fullscreen }, "the Xbox's keys for the others");
        assert_eq!(picture_of(&format!("xbox.{RESOLUTION_KEY}=9\nxbox.{SCALING_KEY}=weird\n"), file), Picture::default(), "nonsense is the default");
    }

    /// Save states are the player's choice (the Options row, off by default), for a core that has them: a game nobody set
    /// has none, `on` for the game or for all Xbox games turns them on, and an older core (before 0.37) never gets them.
    #[test]
    fn xbox_save_states_are_off_until_the_player_turns_them_on() {
        let shipped = include_str!("../deploy/hakux/hakux_libretro.info");
        let file = "Jade Empire (USA).iso";
        assert!(core_can_states(shipped), "the shipped core (0.38) has states");
        assert!(!states_in(shipped, "", file), "off by default");
        assert!(!states_in(shipped, &format!("xbox.{STATES_KEY}=off\n"), file));
        assert!(states_in(shipped, &format!("xbox.{STATES_KEY}=on\n"), file), "on for every Xbox game");
        let one = format!("xbox[\"{file}\"].{STATES_KEY}=on\n");
        assert!(states_in(shipped, &one, file), "on for this game");
        assert!(!states_in(shipped, &one, "Halo (USA).iso"), "another game keeps them off");
        let old = shipped.replace("0.38.0 (hakuX-lr)", "0.36.2 (hakuX-lr)");
        assert!(!core_can_states(&old) && !states_in(&old, &format!("xbox.{STATES_KEY}=on\n"), file), "a core without states");
        assert!(core_can_states(&shipped.replace("0.38.0", "1.2.0")), "later cores keep them");
        // The Options row writes exactly what is read here.
        let row = crate::emu_settings::XBOX.settings.iter().find(|s| s.name == "Save states").expect("the Xbox row");
        assert_eq!(row.choices.iter().map(|c| c.stored).collect::<Vec<_>>(), ["off", "on"], "Off first: the default");
    }

    /// RetroArch refuses every state command for a core whose `.info` says `savestate = "false"`; the copy for a start with
    /// states says true and changes nothing else.
    #[test]
    fn the_info_copy_turns_on_only_the_state_keys() {
        let shipped = include_str!("../deploy/hakux/hakux_libretro.info");
        let copy = info_with_states(shipped);
        assert!(states_supported(&copy) && !states_supported(shipped));
        let changed: Vec<(&str, &str)> = shipped.lines().zip(copy.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(changed, [("savestate = \"false\"", "savestate = \"true\""), ("savestate_features = \"null\"", "savestate_features = \"basic\"")]);
        assert_eq!(shipped.lines().count(), copy.lines().count());
        let c = appendconfig(Path::new("/d"), Path::new("/s"), Path::new("/d/info"), 1, &Picture::default());
        assert!(c.lines().any(|l| l == "libretro_info_path = \"/d/info\""), "{c}");
        assert!(c.lines().any(|l| l == "core_info_cache_enable = \"false\""), "{c}");
        assert!(c.lines().any(|l| l == format!("libretro_directory = \"{DIR}\"")), "the core itself stays where it is: {c}");
    }

    /// The core's own lines decide a save and a load (hakuX-lr 0.38's `native/libretro/core.c`): RetroArch's replies are the
    /// same whether it worked or not, and its size question is no save.
    #[test]
    fn the_cores_lines_decide_a_save_and_a_load() {
        let save = |l: &str| said(l, Act::Save);
        let load = |l: &str| said(l, Act::Load);
        assert_eq!(save("hakuX-lr: save state: taken for its size, 61.2 MiB, in 10123 ms"), None);
        assert_eq!(save("hakuX-lr: save state: 61.2 MiB of 61.2, taken with its size; handed over in 52 ms"), Some(Said::Done));
        assert_eq!(save("hakuX-lr: save state: 30.0 MiB of 30.0, in 9800 ms\n"), Some(Said::Done));
        assert!(matches!(save("hakuX-lr: Save state: refused, the console's network is or was on for this content"), Some(Said::Failed(_))));
        assert!(matches!(save("hakuX-lr: Save state: save states need the console's standard 64 MiB (the Console Memory option)"), Some(Said::Failed(_))));
        assert!(matches!(save("hakuX-lr: save state: asked for every few frames (rewind, run-ahead or netplay): refused until that stops"), Some(Said::Failed(_))));
        assert_eq!(save("hakuX-lr: save state: not taken for its size: its files can't be read"), None, "the save that follows says");
        assert_eq!(save("hakuX-lr: load state: loaded in 15200 ms"), None, "a load is no save");
        assert_eq!(load("hakuX-lr: load state: loaded in 15200 ms"), Some(Said::Done));
        assert!(matches!(load("hakuX-lr: load state: The state did not load. The game starts again."), Some(Said::Failed(_))));
        assert!(matches!(load("hakuX-lr: Load state: the save state is cut short"), Some(Said::Failed(_))));
        assert_eq!(load("hakuX-lr-native: ke: console clock 2026-12-05 20:40:54 UTC"), None);
        assert_eq!(load("standalone: load Auto: Watched(Held)"), None);
        // A Continue on the Mini V2 (hakuX-lr 0.38): the core's step line comes before "loaded" and decides nothing.
        assert_eq!(load("hakuX-lr: load state: the core stopped in 150 ms"), None);
        assert_eq!(load("hakuX-lr: load state: no watchdog over the stop: Resource temporarily unavailable"), None);
        assert!(matches!(load("hakuX-lr: load state: the core did not stop in 8000 ms (load state): ending the process"), Some(Said::Failed(_))));
        // After a load that gave up, the core starts the game again; that step's line follows the deciding one.
        assert_eq!(load("hakuX-lr: load state failed: the core stopped in 90 ms"), None);
    }

    /// The log is read from the mark on, a line only once it is whole, and from its start again after the launcher began it
    /// anew.
    #[test]
    fn the_core_log_is_read_from_the_mark_line_by_line() {
        use std::io::Write;
        let d = crate::testutil::TestDir::new("hakux-corelog");
        std::fs::create_dir_all(&*d).unwrap();
        let path = d.join("pocket-ui.log");
        std::fs::write(&path, "hakuX-lr: save state: 1.0 MiB of 1.0, in 5 ms\n").unwrap();
        let mut log = CoreLog::mark_at(&path);
        assert!(log.readable());
        assert_eq!(log.look(Act::Save), None, "what was there before the mark doesn't count");
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"hakuX-lr-native: a trace\nhakuX-lr: save state: 2.0 MiB of 2").unwrap();
        assert_eq!(log.look(Act::Save), None, "half a line isn't read yet");
        f.write_all(b".0, in 7 ms\n").unwrap();
        assert_eq!(log.look(Act::Save), Some(Said::Done));
        assert_eq!(log.look(Act::Save), None, "read once");
        std::fs::write(&path, "hakuX-lr: load state: loaded in 3 ms\n").unwrap();
        assert_eq!(log.look(Act::Load), Some(Said::Done), "a log started anew is read from its start");
        assert!(!CoreLog::mark_at(&d.join("none.log")).readable());
        // A whole Continue as the Mini V2 logged it: RetroArch's size question, the core's stop, then "loaded".
        let mut log = CoreLog::mark_at(&path);
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"hakuX-lr: save state: taken for its size, 11.9 MiB, in 781 ms\nhakuX-lr: save state: 11.9 MiB of 11.9, taken with its size; handed over in 10 ms\nhakuX-lr: load state: the core stopped in 150 ms\n").unwrap();
        assert_eq!(log.look(Act::Load), None, "on its way");
        f.write_all(b"hakuX-lr-native: vm: guest base 0xfffe6bff0000, RAM 64 MiB\nhakuX-lr: load state: loaded in 1380 ms\n").unwrap();
        assert_eq!(log.look(Act::Load), Some(Said::Done));
    }

    /// A state file as RetroArch 1.22 writes it for hakuX-lr: `RASTATE1`, `MEM ` + the core's `HXLR` buffer (padded to 8),
    /// `END `.
    fn state_bytes(files: u32, inner_len: u64, mem_len: u32) -> Vec<u8> {
        let mut v = b"RASTATE\x01MEM ".to_vec();
        v.extend_from_slice(&mem_len.to_le_bytes());
        let mut mem = b"HXLR".to_vec();
        mem.extend_from_slice(&1u32.to_le_bytes());
        mem.extend_from_slice(&inner_len.to_le_bytes());
        mem.extend_from_slice(&files.to_le_bytes());
        mem.resize(mem_len as usize, 0x5a);
        v.extend_from_slice(&mem);
        v.resize(16 + (mem_len as usize).div_ceil(8) * 8, 0);
        v.extend_from_slice(b"END \0\0\0\0");
        v
    }

    #[test]
    fn a_state_file_is_checked_without_reading_it_whole() {
        let d = crate::testutil::TestDir::new("hakux-statefile");
        std::fs::create_dir_all(&*d).unwrap();
        let p = d.join("Jade Empire (USA).state96");
        let good = state_bytes(3, 1000, 1021);
        std::fs::write(&p, &good).unwrap();
        assert_eq!(check_state_file(&p), Ok(good.len() as u64));
        let bad = |bytes: &[u8]| {
            std::fs::write(&p, bytes).unwrap();
            check_state_file(&p)
        };
        assert!(bad(&good[..good.len() - 8]).is_err(), "cut before its end block");
        assert!(bad(&good[..good.len() / 2]).is_err(), "cut in half");
        assert!(bad(&[&good[..], b"x"].concat()).is_err(), "more than it says");
        assert!(bad(&state_bytes(0, 1000, 1021)).is_err(), "no files");
        assert!(bad(&state_bytes(3, 2000, 1021)).is_err(), "the core's part longer than its block");
        assert!(bad(&state_bytes(3, u64::MAX, 1021)).is_err(), "a length that would wrap around");
        let mut other = good.clone();
        other[16..20].copy_from_slice(b"XXXX");
        assert!(bad(&other).is_err(), "another core's state");
        let mut compressed = good.clone();
        compressed[..8].copy_from_slice(b"#RZIPv1#");
        assert!(bad(&compressed).is_err(), "RetroArch's compressed state");
        assert!(bad(b"").is_err());
    }

    /// hakuX-lr refuses save states with the network on (its default) or more than 64 MB; a start that forgot either would
    /// show Save in the menu and fail every time.
    #[test]
    fn core_options_meet_the_cores_save_state_rules() {
        for p in [Picture::default(), Picture { render_scale: "2".into(), scaling: Scaling::Fullscreen }] {
            let c = core_options(&p);
            for (k, v) in [("hakux_network", "disabled"), ("hakux_console_ram", "64"), ("hakux_ram_patch", "disabled")] {
                assert!(c.lines().any(|l| l == format!("{k} = \"{v}\"")), "{k} = {v} in:\n{c}");
            }
            let mut keys: Vec<&str> = c.lines().filter_map(|l| l.split(" = ").next()).collect();
            let n = keys.len();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), n, "every option once:\n{c}");
        }
    }

    #[test]
    fn resolution_and_scaling_reach_the_core_and_retroarch() {
        let data = Path::new("/d");
        let states = Path::new("/s");
        let has = |c: &str, k: &str, v: &str| c.lines().any(|l| l == format!("{k} = \"{v}\""));
        let two = Picture { render_scale: "2".into(), scaling: Scaling::Fullscreen };
        assert!(core_options(&two).contains("hakux_render_scale = \"2\""));
        assert!(core_options(&Picture::default()).contains("hakux_render_scale = \"1\""));
        let full = appendconfig(data, states, Path::new(DIR), 1, &two);
        assert!(has(&full, "aspect_ratio_index", "24") && has(&full, "video_scale_integer", "false"), "Fullscreen is RetroArch's Full");
        let aspect = appendconfig(data, states, Path::new(DIR), 1, &Picture::default());
        assert!(has(&aspect, "aspect_ratio_index", "22") && has(&aspect, "video_scale_integer", "false"), "Aspect is what the core reports");
        let int = appendconfig(data, states, Path::new(DIR), 1, &Picture { scaling: Scaling::Integer, ..Picture::default() });
        assert!(has(&int, "aspect_ratio_index", "22") && has(&int, "video_scale_integer", "true"));
    }

    #[test]
    fn the_command_loads_our_core_with_our_config() {
        let c = command(Path::new("/storage/roms/xbox/Game.iso"));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().to_string()).collect();
        assert_eq!(c.get_program(), RETROARCH);
        assert!(args.windows(2).any(|w| w[0] == "-L" && w[1] == "/storage/pocket-ui/hakux/hakux_libretro.so"), "{args:?}");
        assert_eq!(args.last().map(String::as_str), Some("/storage/roms/xbox/Game.iso"));
        assert!(!args.iter().any(|a| a.contains("/usr/lib/libretro") || a.contains("/tmp/cores")), "ROCKNIX's core folders stay out of it");
    }

    #[test]
    fn installed_needs_core_info_and_retroarch() {
        let d = crate::testutil::TestDir::new("hakux-inst");
        let ra = d.join("retroarch");
        assert!(!installed_in(&d, &ra));
        std::fs::write(d.join(CORE_FILE), b"x").unwrap();
        std::fs::write(d.join(INFO_FILE), b"x").unwrap();
        assert!(!installed_in(&d, &ra), "no RetroArch");
        std::fs::write(&ra, b"x").unwrap();
        assert!(installed_in(&d, &ra));
    }

    #[test]
    fn commands_and_state_names() {
        assert_eq!(save_command(3), "SAVE_STATE_SLOT 3");
        assert_eq!(load_command(AUTO_SLOT), "LOAD_STATE_SLOT -1");
        let dir = Path::new("/s");
        assert_eq!(state_file(dir, "Game", AUTO_SLOT), PathBuf::from("/s/Game.state.auto"));
        assert_eq!(state_file(dir, "Game", 0), PathBuf::from("/s/Game.state"));
        assert_eq!(state_file(dir, "Game", 2), PathBuf::from("/s/Game.state2"));
        assert!(playing("GET_STATUS PLAYING xbox,Game,crc32=0"));
        assert!(!playing("GET_STATUS CONTENTLESS"));
    }

    #[test]
    fn a_command_reaches_the_port_of_this_game_only() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(crate::testutil::timeout(std::time::Duration::from_secs(2)))).unwrap();
        let port = rx.local_addr().unwrap().port();
        assert!(send_to(port, "QUIT"));
        let mut buf = [0u8; 16];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"QUIT");
    }
}
