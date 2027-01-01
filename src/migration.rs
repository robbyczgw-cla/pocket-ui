//! Unified, zero-risk library migration scanner and non-destructive importer (`B-022`).
//!
//! Hard safety invariants:
//! 1. [`scan`] is 100% read-only: every directory walk uses handle-relative `DirFd` with
//!    `O_NOFOLLOW`, bounded recursion depth, and a strict entry budget. Zero bytes are ever
//!    written during scanning.
//! 2. ROMs and existing covers (`Imgs/`, `.media/`, `covers/`, `boxart/`, `media/covers/`,
//!    `downloaded_media/`, `images/`) stay 100% duplication-free in place.
//! 3. Incompatible legacy save states are counted read-only and never copied, moved, or deleted.
//!    Nintendo DS `.dsv` files are battery saves and are never misclassified as legacy save states.
//! 4. Existing `pocket-ui` cards (for example a previous `STORAGE` card in slot 2 with
//!    `.config/pocket-ui/` or `pocket-ui/`) are detected non-destructively so battery saves,
//!    favourites, play log, allowlisted settings, and artwork transfer cleanly without ever
//!    overwriting local files or touching the source card.
//! 5. Every file copy stages into an exclusive temp file, fsyncs, verifies read-back when needed,
//!    and publishes via `RENAME_NOREPLACE`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::card_save_import::{
    self, copy_save_pair_in_dir, copy_single_file_in_dir, inspect_pair_journal_in_dir,
    recover_pair_journal_in_dir, same_open_files, FileCopyOutcome, GameIndex, MatchResult,
    PairCopyOutcome, PairJournalPreview, PlannedCopy, PlannedUnit, ScanResult, ShelfGame,
};
pub use crate::fsutil::DirId;
use crate::fsutil::dirfd::{
    anchor_dst_dir, is_plain_relative, open_verified_roots, DirFd, EntryKind, MountIdentity,
};
use crate::gamelist::{Index as GamelistIndex, Locations};
use crate::library_meta::{Foreign, LibraryMeta};
use crate::curator::store;
use crate::{migration_data, play_log, sd_import};

/// Maximum directory depth explored during read-only migration scans.
const MAX_SCAN_DEPTH: usize = 4;
/// Maximum total entries inspected while scanning for legacy save states so huge cards never stall.
const MAX_STATE_SCAN_ENTRIES: usize = 25_000;
/// Maximum bytes read from a plain-text favourites list or small JSON metadata file.
const MAX_LIST_BYTES: u64 = 4 << 20;
/// Maximum size of a BIOS file imported via migration.
const MAX_BIOS_BYTES: u64 = 512 << 20;
/// Maximum size of a cover image imported from an existing pocket-ui card.
const MAX_ARTWORK_BYTES: u64 = 4 << 20;

/// Read-only BaseOS migration mount for a previous ROCKNIX slot-2 card.
pub const ROCKNIX_TF2_ROOT: &str = "/run/pocket-rocknix-tf2";
/// Environment variable override for [`ROCKNIX_TF2_ROOT`] (used by offline tests).
pub const ROCKNIX_TF2_ENV: &str = "POCKETUI_ROCKNIX_TF2_ROOT";

/// Returns the read-only ROCKNIX slot-2 migration mount when present on disk (or overridden via
/// [`ROCKNIX_TF2_ENV`] for offline tests), verified via `DirFd::open_root_allow_mount`.
pub fn rocknix_tf2_root() -> Option<PathBuf> {
    let candidate = match std::env::var_os(ROCKNIX_TF2_ENV) {
        Some(val) if val.is_empty() => return None,
        Some(val) => PathBuf::from(val),
        None => PathBuf::from(ROCKNIX_TF2_ROOT),
    };
    DirFd::open_root_allow_mount(&candidate).ok().map(|_| candidate)
}

/// Public UI strings for `Step::Migrate` and `Settings › System › Advanced › Import existing library`.
pub const TITLE: &str = "Existing library found";
pub const REASSURANCE: &str = "Your original files stay untouched. Nothing is moved or replaced.";
pub const LEGACY_STATES_NOTE: &str = "Save states only work in the exact emulator build that made them, so pocket-ui leaves them where they are. Your in-game saves come across safely.";
pub const IMPORT_BUTTON: &str = "Import selected & continue";
pub const SKIP_BUTTON: &str = "Skip for now";
pub const SECOND_CARD_ROW: &str = "Copy from second card";
pub const SETTINGS_NAME: &str = "Import existing library";
pub const SETTINGS_LINE: &str = "Bring saves, favourites, ratings, play log and artwork from your existing folders. Originals stay untouched.";

/// Directory names known to hold legacy emulator save states (never battery saves).
const STATE_DIR_NAMES: &[&str] = &[
    "states",
    "savestates",
    "savestate",
    "ppsspp_state",
];

/// Directory names known to hold BIOS / firmware files.
const BIOS_DIR_NAMES: &[&str] = &["bios", "system"];

/// Battery save extensions recognized beside a ROM for in-place counting.
const BATTERY_SAVE_EXTS: &[&str] = &["srm", "sav", "rtc", "dsv", "mcr"];

/// Canonical system folder/IDs permitted as console scopes under `game-settings/` and `core-options/`.
const KNOWN_SETTINGS_SYSTEMS: &[&str] = &[
    "3ds", "amiga", "arcade", "atari2600", "atari5200", "atari7800", "atarijaguar", "atarilynx",
    "atomiswave", "c64", "colecovision", "cps1", "cps2", "cps3", "dos", "dreamcast", "easyrpg",
    "famicom", "fbn", "fbneo", "fds", "gamecube", "gamegear", "gb", "gba", "gbc", "genesis",
    "intellivision", "j2me", "mame", "mastersystem", "megacd", "megacdjp", "megadrive", "msx",
    "n64", "naomi", "nds", "neogeo", "nes", "ngp", "ngpc", "pc", "pc-9800", "pc98", "pcengine",
    "pcenginecd", "pico-8", "pico8", "pokemini", "ports", "ps2", "psp", "psx", "saturn",
    "scummvm", "sega32x", "segacd", "sfc", "sg-1000", "sg1000", "sgb", "snes", "supergrafx",
    "tg16", "tg16cd", "tic-80", "tic80", "vectrex", "virtualboy", "wii", "wonderswan",
    "wonderswancolor",
];

/// Substrings never permitted in migration settings/core-option filenames or subdirectories.
const FORBIDDEN_MIGRATION_NAME_PARTS: &[&str] = &[
    "secret", "token", "key", "cred", "pass", "wifi", "ssh", "cache", "log", "backup", "session",
    "cookie", "id_rsa", "id_ed25519",
];

/// Returns true when `sys` is a recognized console/system ID for `game-settings/` or `core-options/`.
pub fn is_known_settings_system(sys: &str) -> bool {
    // `systems_for_folder` takes any name for a folder of its own, so a service's file (`screenscraper.json`) is refused here.
    if sys.is_empty() || sys.starts_with('.') || has_forbidden_migration_name(sys) || is_private_name(sys) {
        return false;
    }
    let low = sys.to_ascii_lowercase();
    KNOWN_SETTINGS_SYSTEMS.contains(&low.as_str())
        || !crate::layouts::system_ids(sys).is_empty()
        || !card_save_import::systems_for_folder(sys).is_empty()
}

/// Whether `low` (lower case) is a system's own id, not another name for it.
pub(crate) fn is_system_id(low: &str) -> bool {
    KNOWN_SETTINGS_SYSTEMS.contains(&low)
}

/// Returns true when a filename or directory name looks like a credential, key, cache, log, or backup.
pub fn has_forbidden_migration_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    FORBIDDEN_MIGRATION_NAME_PARTS.iter().any(|p| low.contains(p))
}

/// Words that make a name a credential's or another program's file when nothing but such words is in it.
const PRIVATE_NAME_WORDS: &[&str] = &[
    "secret", "secrets", "token", "tokens", "key", "keys", "cred", "creds", "credential", "credentials", "password",
    "passwords", "passwd", "passphrase", "psk", "wifi", "ssh", "auth", "oauth", "bearer", "cache", "log", "logs", "backup",
    "backups", "session", "sessions", "cookie", "cookies", "rsa", "ed25519", "screenscraper", "retroachievements", "romm", "web",
];

/// Words that say nothing alone (`pass` is an arcade game's file name) but belong to such a name beside another one.
const PRIVATE_NAME_FILLERS: &[&str] = &["api", "id", "pass", "private", "client", "user", "access", "refresh", "login", "account"];

/// Whether `stem`, the name of a file that is called after a game, is a credential's instead: `wifi`, `api_token`, `ssh_key`.
/// Whole words count and every one of them must be such a word: Donkey Kong Country, Monkey Island, Password Quest and
/// Prologue are games. What the file holds is checked against its schema as well (`validate_settings_subdir_bytes`).
fn is_private_name(stem: &str) -> bool {
    let low = stem.to_lowercase();
    let mut telling = false;
    for word in low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if PRIVATE_NAME_WORDS.contains(&word) {
            telling = true;
        } else if !PRIVATE_NAME_FILLERS.contains(&word) {
            return false;
        }
    }
    telling
}

/// Strict shared allowlist for `game-settings/` and `core-options/` relative paths (without a
/// leading `data/` prefix), enforced identically by slot-2 migration and Web Companion bundles:
/// - `game-settings/<system>.json`
/// - `game-settings/<system>/<game>.json`
/// - `core-options/<system>.json`
///
/// Rejects arbitrary subdirectories (such as `backup/`), deep nesting, non-system scopes, `.opt`
/// files, and a game file with a credential's name (`is_private_name`).
pub fn is_allowed_settings_subdir_rel(rel: &str) -> bool {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.contains(':')
    {
        return false;
    }
    let parts: Vec<&str> = rel.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with('.'))
    {
        return false;
    }
    match parts.as_slice() {
        ["game-settings", file] => {
            let Some((stem, ext)) = file.rsplit_once('.') else { return false };
            ext.eq_ignore_ascii_case("json") && is_known_settings_system(stem)
        }
        ["game-settings", system, file] => {
            let Some((stem, ext)) = file.rsplit_once('.') else { return false };
            ext.eq_ignore_ascii_case("json")
                && is_known_settings_system(system)
                && !stem.is_empty()
                && !is_private_name(stem)
        }
        ["core-options", file] => {
            let Some((stem, ext)) = file.rsplit_once('.') else { return false };
            ext.eq_ignore_ascii_case("json") && is_known_settings_system(stem)
        }
        _ => false,
    }
}

/// Sensitive word tokens never accepted as a segment of a libretro core option key.
const FORBIDDEN_OPT_KEY_SEGMENTS: &[&str] = &[
    "secret", "token", "password", "passwd", "pass", "cred", "credential", "credentials",
    "auth", "oauth", "bearer", "cookie", "session", "wifi", "psk", "ssh", "private", "apikey", "account", "email", "mail",
    "login", "user", "username", "romm", "screenscraper", "retroachievements",
];

/// Words that no option key holds anywhere in it, in lower case.
const SECRET_WORDS: &[&str] = &[
    "token", "secret", "password", "passwd", "apikey", "api_key", "api-key", "api.key", "auth", "email", "cookie", "session", "bearer", "credential",
];

/// What a core's option keys begin with, up to the first `_`, `-` or `.`: libretro names them after the core. A key that
/// begins with anything else is no core option, whatever wrote it.
const CORE_OPTION_FAMILIES: &[&str] = &[
    "81", "a5200", "ardens", "armgba", "arduous", "atari800", "azahar", "beetle", "bk", "blastem", "bluemsx", "bsnes", "cap32",
    "cemu", "citra", "crocods", "desmume", "desmume2015", "dolphin", "dosbox", "drastic", "dsperate", "duckstation", "easyrpg",
    "ecwolf", "fake08", "fbalpha", "fbalpha2012", "fbneo", "fceumm", "flycast", "fmsx", "freechaf", "freeintv", "freej2me",
    "frodo", "fuse", "gambatte", "gba", "gbads", "gearboy", "gearcoleco", "geargrafx", "gearlynx", "gearsystem", "genesis", "geolith",
    "gpsp", "gw", "hakux", "handy", "hatari", "holani", "jaxe", "kronos", "lutro", "mame", "mame2000", "mame2003", "mame2010",
    "mame2015", "mame2016", "mednafen", "melonds", "melondsds", "mesen", "meteor", "mgba", "minivmac", "mojozork", "mupen64plus",
    "neocd", "nestopia", "ngp", "nodosumi", "np2", "np2kai", "o2em", "opera", "panda3ds", "parallel", "pce", "pcee", "pcfx", "pcsx",
    "pcsx2", "picodrive", "play", "pokemini", "potator", "ppsspp", "prboom", "prosystem", "puae", "puae2021", "px68k", "quasi88",
    "quicknes", "race", "reicast", "retro8", "same", "sameboy", "sameduck", "saturn", "scummvm", "sgx", "smsplus", "snes9x",
    "snes9x2002", "snes9x2005", "snes9x2010", "stella", "stella2014", "supafaust", "supergrafx", "swanstation", "tgbdual", "theodore",
    "tic80", "tyrquake", "uae4arm", "uzem", "vb", "vba", "vbam", "vbanext", "vecx", "vemulator", "vice", "virtualjaguar",
    "vitaquake2", "wasm4", "wswan", "x1", "xemu", "xroar", "yabasanshiro", "yabause",
];

/// Whether a setting's value holds a web address or an email address. No option of a core or of a game has one, and either may
/// carry a login.
fn holds_an_address(value: &str) -> bool {
    value.contains("://") || holds_a_login(value)
}

/// Whether a text names an email address, or a web address with a login or a query in it.
fn holds_a_login(text: &str) -> bool {
    text.split_whitespace().any(|w| {
        w.split_once('@').is_some_and(|(who, host)| !who.is_empty() && host.contains('.')) || w.contains("://") && w.contains(['@', '?'])
    })
}

fn is_valid_core_option_key(opt_key: &str) -> bool {
    if opt_key.is_empty() || opt_key.len() > 128 || opt_key.starts_with('.') || opt_key.ends_with('.') {
        return false;
    }
    if !opt_key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return false;
    }
    let low = opt_key.to_ascii_lowercase();
    let mut parts = low.split(['_', '-', '.']);
    // Also inside a word: `mgba_accessToken` is no option.
    if !parts.next().is_some_and(|core| CORE_OPTION_FAMILIES.contains(&core)) || SECRET_WORDS.iter().any(|w| low.contains(w)) {
        return false;
    }
    !parts
        .any(|seg| FORBIDDEN_OPT_KEY_SEGMENTS.iter().any(|bad| seg.eq_ignore_ascii_case(bad)))
}

fn is_valid_game_setting_key(key: &str) -> bool {
    if crate::option_table::setting(key).is_some_and(|s| s.key != crate::option_table::LOOK) {
        return true;
    }
    if matches!(key, "show_fps" | "hk_pixel") || crate::android_hotkeys::KEYS.contains(&key) {
        return true;
    }
    if let Some(ctl) = key.strip_prefix(crate::controls::KEY_PREFIX) {
        return crate::controls::KEYS.contains(&ctl)
            || matches!(
                ctl,
                crate::controls::STICK_KEY
                    | crate::controls::DPAD_STICK_KEY
                    | crate::controls::HOLD_KEY
            );
    }
    if let Some(opt) = key.strip_prefix(crate::core_options::KEY_PREFIX) {
        return is_valid_core_option_key(opt);
    }
    false
}

/// Validates a `game-settings/*.json` file against the real `pocket-ui` game-settings schema
/// (strict known setting keys, `ctl.*` control keys, and `opt.*` core-option override keys; no
/// arbitrary or unknown fields such as credential maps).
pub fn validate_game_settings_json(bytes: &[u8]) -> Result<(), String> {
    let map: BTreeMap<String, String> =
        serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    for (k, v) in &map {
        if !is_valid_game_setting_key(k) {
            return Err(format!("unsupported game setting key '{k}'"));
        }
        if v.len() > 256 || v.bytes().any(|b| b == 0 || b == b'\n' || b == b'\r') || holds_an_address(v) {
            return Err(format!("invalid value for game setting '{k}'"));
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictFileValue {
    #[allow(dead_code)]
    value: String,
    #[allow(dead_code)]
    label: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictFileCategory {
    #[allow(dead_code)]
    key: String,
    #[allow(dead_code)]
    label: String,
    #[serde(default)]
    #[allow(dead_code)]
    info: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictFileOption {
    #[allow(dead_code)]
    key: String,
    #[allow(dead_code)]
    label: String,
    #[serde(default)]
    #[allow(dead_code)]
    info: String,
    #[serde(default)]
    #[allow(dead_code)]
    category: Option<String>,
    #[allow(dead_code)]
    values: Vec<StrictFileValue>,
    #[allow(dead_code)]
    default: String,
    #[serde(default)]
    #[allow(dead_code)]
    system_default: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    system_underlay: bool,
    #[allow(dead_code)]
    current: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictTarget {
    #[allow(dead_code)]
    id: u8,
    #[allow(dead_code)]
    label: String,
}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct StrictControlsFile {
    #[serde(default)]
    #[allow(dead_code)]
    targets: Vec<StrictTarget>,
    #[serde(default)]
    mapping: BTreeMap<String, String>,
    #[serde(default)]
    #[allow(dead_code)]
    stick_dpad: bool,
    #[serde(default)]
    #[allow(dead_code)]
    dpad_stick: bool,
    #[serde(default)]
    #[allow(dead_code)]
    hold_toggle: Option<u8>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictCoreOptionsFile {
    core: String,
    rom: String,
    #[serde(default)]
    #[allow(dead_code)]
    categories: Vec<StrictFileCategory>,
    #[serde(default)]
    #[allow(dead_code)]
    options: Vec<StrictFileOption>,
    #[serde(default)]
    controls: StrictControlsFile,
    #[serde(default)]
    retroarch_underlay: BTreeMap<String, String>,
}

/// Validates a `core-options/<system>.json` file strictly against `CoreOptionsFile` with no
/// unknown fields and no arbitrary key-value maps.
pub fn validate_core_options_json(bytes: &[u8]) -> Result<(), String> {
    let parsed: StrictCoreOptionsFile =
        serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if parsed.core.trim().is_empty()
        || parsed.core.len() > 128
        || parsed.core.bytes().any(|b| b < 0x20)
    {
        return Err("invalid core name in CoreOptionsFile".into());
    }
    // Its texts are the core's own, and its lists are of the core's making: neither names an address or a key of anyone's.
    // An option's description may point to a manual; a game's file name may have an `@` in it.
    fn addressed(key: &str, v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::String(s) if key == "info" => holds_a_login(s),
            serde_json::Value::String(s) if key == "rom" => s.contains("://"),
            serde_json::Value::String(s) => holds_an_address(s),
            serde_json::Value::Array(a) => a.iter().any(|v| addressed(key, v)),
            serde_json::Value::Object(m) => m.iter().any(|(k, v)| holds_an_address(k) || addressed(k, v)),
            _ => false,
        }
    }
    if addressed("", &serde_json::from_slice(bytes).map_err(|e| e.to_string())?) {
        return Err("an address in CoreOptionsFile".into());
    }
    for option in &parsed.options {
        if !is_valid_core_option_key(&option.key) {
            return Err(format!("unsupported core option key '{}'", option.key));
        }
        // What is chosen is one of the values the core offers.
        let offered = |v: &str| v.is_empty() || option.values.iter().any(|o| o.value == v);
        if !offered(&option.current) || !offered(&option.default) || !option.system_default.as_deref().is_none_or(offered) {
            return Err(format!("a value the core doesn't offer for '{}'", option.key));
        }
    }
    if parsed.rom.bytes().any(|b| b == 0 || b == b'\n' || b == b'\r') {
        return Err("invalid rom path in CoreOptionsFile".into());
    }
    for k in parsed.retroarch_underlay.keys() {
        if !is_valid_core_option_key(k) {
            return Err(format!("unsupported core option underlay key '{k}'"));
        }
    }
    for k in parsed.controls.mapping.keys() {
        if !crate::controls::KEYS.contains(&k.as_str()) {
            return Err(format!("unsupported control mapping key '{k}'"));
        }
    }
    Ok(())
}

/// Shared path + typed content validator for `game-settings/` and `core-options/` files, enforced
/// identically by slot-2 migration (`scan` + `apply`) and Web Companion export/import.
pub fn validate_settings_subdir_bytes(rel: &str, bytes: &[u8]) -> Result<(), String> {
    if !is_allowed_settings_subdir_rel(rel) {
        return Err("path is outside allowed game-settings/core-options layout".into());
    }
    if rel.starts_with("game-settings/") {
        validate_game_settings_json(bytes)
    } else if rel.starts_with("core-options/") {
        validate_core_options_json(bytes)
    } else {
        Err("unsupported settings subdirectory".into())
    }
}

/// True when `rel` under `frames/` is a safe bezel frame asset or layout JSON.
fn is_allowed_frames_rel(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() < 2 || parts.len() > 3 || parts[0] != "frames" {
        return false;
    }
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with('.')) {
        return false;
    }
    let Some((file, dirs)) = parts.split_last() else { return false };
    let Some((stem, ext)) = file.rsplit_once('.') else { return false };
    if stem.is_empty() || dirs.iter().any(|d| has_forbidden_migration_name(d)) {
        return false;
    }
    match ext.to_ascii_lowercase().as_str() {
        // Named after the game, as its settings are.
        "png" | "jpg" | "jpeg" => !is_private_name(stem),
        // The one JSON file pocket-ui reads there, and the only one whose contents are checked (`migration_data::clean`).
        "json" => migration_data::is_frame_pack(rel),
        _ => false,
    }
}

fn dir_id(fd: &DirFd) -> io::Result<DirId> {
    fd.dir_id()
}

/// Opens `root` and verifies that its `(dev, ino)` identity still matches `expected`.
fn open_verified_root(root: &Path, expected: DirId) -> io::Result<DirFd> {
    DirFd::open_verified_root(root, expected)
}

/// Opens `root` (re-checking `expected_root`), walks `rel` component-by-component with
/// `O_NOFOLLOW`, and verifies that the final directory identity still matches `expected_dir`.
fn open_verified_subdir(
    root: &Path,
    expected_root: DirId,
    rel: &Path,
    expected_dir: DirId,
) -> io::Result<DirFd> {
    DirFd::open_verified_subdir(root, expected_root, rel, expected_dir, false)
}

/// Opens a destination directory anchored at verified `root`, walking `rel` component-by-component
/// with `O_NOFOLLOW` and verifying `expected_dir` (or `existing_ancestor`) before writing.
fn open_or_ensure_verified_dst(
    root: &Path,
    expected_root: DirId,
    rel: &Path,
    expected_dir: Option<DirId>,
    existing_ancestor: Option<&(PathBuf, DirId)>,
) -> io::Result<(DirFd, Vec<DirFd>)> {
    DirFd::open_or_ensure_verified_dst(root, expected_root, rel, expected_dir, existing_ancestor)
}

/// Inputs for a read-only migration scan.
#[derive(Clone, Debug)]
pub struct ScanContext {
    pub roms_root: PathBuf,
    pub card_root: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub bios_dir: PathBuf,
    pub games: Vec<ShelfGame>,
    pub extra_roots: Vec<PathBuf>,
    pub existing_favorites: HashSet<PathBuf>,
    pub existing_ratings: HashMap<PathBuf, u8>,
    pub existing_recents: HashMap<PathBuf, u64>,
    pub gamelist_locations: Locations,
    /// When true (Android), battery saves are handled exclusively by `android_save_import` into
    /// app-private storage (+ `pocket-ui/` mirror) and Linux ROM-adjacent save imports are skipped.
    pub android_save_mode: bool,
}

impl ScanContext {
    pub fn new(roms_root: PathBuf, card_root: Option<PathBuf>, data_dir: PathBuf, bios_dir: PathBuf, games: Vec<ShelfGame>) -> Self {
        Self {
            roms_root,
            card_root,
            data_dir,
            bios_dir,
            games,
            extra_roots: Vec::new(),
            existing_favorites: HashSet::new(),
            existing_ratings: HashMap::new(),
            existing_recents: HashMap::new(),
            gamelist_locations: Locations::none(),
            android_save_mode: false,
        }
    }
}

/// Read-only count of incompatible legacy save states found on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyStatesReport {
    pub count: usize,
    pub systems: Vec<String>,
    /// Always true: pocket-ui never modifies, moves, or deletes legacy save states.
    pub untouched: bool,
}

impl Default for LegacyStatesReport {
    fn default() -> Self {
        Self {
            count: 0,
            systems: Vec::new(),
            untouched: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedFavorite {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedRating {
    pub path: PathBuf,
    pub stars: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedPlayLog {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
    pub last_played: u64,
    pub play_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBios {
    pub src_root: PathBuf,
    pub src_root_id: Option<DirId>,
    pub src_rel: PathBuf,
    pub src_dir_id: Option<DirId>,
    pub dst_rel: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedArtwork {
    pub src_root: PathBuf,
    pub src_root_id: Option<DirId>,
    pub src_rel: PathBuf,
    pub src_dir_id: Option<DirId>,
    pub dst_rel: PathBuf,
    pub bytes: u64,
}

/// A file directly in a card's data folder as it may arrive here, with nothing unknown in it; None when it is damaged. The smart
/// shelves with exclusions come as their own file between cards only: a Web Companion move has them inside `curator.json`
/// (`web::migration_bundle`), because older versions refuse a bundle with a file they don't know.
fn clean_top_level(name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    if name.eq_ignore_ascii_case(store::FILE) { store::from_card(bytes) } else { migration_data::clean(name, bytes).ok() }
}

/// Verified allowlisted data or settings file discovered on an existing `pocket-ui` card
/// (`migration_data::top_level_files` and `smart-shelves.json` but the lists and the play log, `game-settings/`, `core-options/`, `frames/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedDataFile {
    pub src_root: PathBuf,
    pub src_root_id: DirId,
    pub src_rel: PathBuf,
    pub src_dir_id: DirId,
    pub dst_rel: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedCardSave {
    pub system: String,
    pub src_root: PathBuf,
    pub src_root_id: DirId,
    pub src_rel: PathBuf,
    pub src_dir_id: DirId,
    pub dst_dir: PathBuf,
    pub dst_name: String,
    pub siblings: Vec<String>,
    pub bytes: u64,
}

/// Grouped per-game save import unit from an existing `pocket-ui` card, anchored on both sides at
/// verified roots so SRAM+RTC pairs publish atomically with a journal and directory swaps fail closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PlannedCardSaveUnit {
    Single {
        save: PlannedCardSave,
        stem: String,
        dst_root: PathBuf,
        dst_root_id: DirId,
        dst_dir_rel: PathBuf,
        dst_dir_id: Option<DirId>,
        dst_existing_ancestor: Option<(PathBuf, DirId)>,
        siblings: Vec<String>,
    },
    Pair {
        sram: PlannedCardSave,
        rtc: PlannedCardSave,
        stem: String,
        dst_root: PathBuf,
        dst_root_id: DirId,
        dst_dir_rel: PathBuf,
        dst_dir_id: Option<DirId>,
        dst_existing_ancestor: Option<(PathBuf, DirId)>,
        siblings: Vec<String>,
    },
}

impl PlannedCardSaveUnit {
    fn target_key(&self) -> (PathBuf, String) {
        match self {
            Self::Single { save, stem, .. } => (save.dst_dir.clone(), stem.to_ascii_lowercase()),
            Self::Pair { sram, stem, .. } => (sram.dst_dir.clone(), stem.to_ascii_lowercase()),
        }
    }

    fn planned_copies(&self) -> Vec<PlannedCopy> {
        let to_copy = |s: &PlannedCardSave| PlannedCopy {
            src: s.src_root.join(&s.src_rel),
            dst: s.dst_dir.join(&s.dst_name),
            system: s.system.clone(),
        };
        match self {
            Self::Single { save, .. } => vec![to_copy(save)],
            Self::Pair { sram, rtc, .. } => vec![to_copy(sram), to_copy(rtc)],
        }
    }
}

/// Existing `pocket-ui` card (for example a previous slot-2 `STORAGE` card) discovered read-only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PocketUiCardFound {
    pub card_root: PathBuf,
    pub card_root_id: DirId,
    pub data_dir: PathBuf,
    pub data_rel: PathBuf,
    pub data_dir_id: DirId,
    pub favorites_count: usize,
    pub play_log_count: usize,
    pub settings_files: Vec<PathBuf>,
    pub(crate) settings_entries: Vec<PlannedDataFile>,
    pub artwork: Vec<PlannedArtwork>,
    pub saves: Vec<PlannedCardSave>,
    pub(crate) save_units: Vec<PlannedCardSaveUnit>,
    pub saves_count: usize,
}

/// Complete read-only summary produced by [`scan`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationSummary {
    pub games_in_place: usize,
    pub systems_in_place: usize,
    pub covers_in_place: usize,
    pub covers_missing: usize,
    pub saves_in_place: usize,
    pub saves_to_import: ScanResult,
    pub favorites_to_add: Vec<ImportedFavorite>,
    pub ratings_to_add: Vec<ImportedRating>,
    pub play_log_to_add: Vec<ImportedPlayLog>,
    /// What else the card's `library.json` knows of the games here (hidden, status, note, stickers, play time, the preferred
    /// version): empty when there is nothing new in it. Ratings are in `ratings_to_add`.
    pub library_to_add: Foreign,
    /// The sessions, status changes and older totals of the card's play log that this device's doesn't have.
    pub play_history: Arc<play_log::Log>,
    pub bios_to_import: Vec<PlannedBios>,
    pub legacy_states: LegacyStatesReport,
    pub pocket_ui_card: Option<PocketUiCardFound>,
    pub external_cards: Vec<PathBuf>,
    /// True when scanned under Android save rules (battery saves go strictly to app-private storage).
    pub android_save_mode: bool,
}

impl MigrationSummary {
    /// True only when genuine migration items were discovered. Fresh cards return `false` so
    /// first-start onboarding adds zero extra steps.
    pub fn has_migration_items(&self) -> bool {
        (!self.android_save_mode && !self.saves_to_import.to_copy.is_empty())
            || !self.favorites_to_add.is_empty()
            || !self.ratings_to_add.is_empty()
            || !self.play_log_to_add.is_empty()
            || !self.library_to_add.is_empty()
            || !self.play_history.is_empty()
            || self.covers_in_place > 0
            || !self.bios_to_import.is_empty()
            || self.legacy_states.count > 0
            || self.pocket_ui_card.is_some()
            || !self.external_cards.is_empty()
    }

    /// Number of actionable items currently selected for import.
    pub fn selected_work_units(&self, sel: &MigrationSelection) -> usize {
        let mut total = 0usize;
        if sel.saves && !self.android_save_mode {
            total += self.saves_to_import.to_copy.len();
        }
        if sel.favorites_and_ratings {
            total += self.favorites_to_add.len() + self.ratings_to_add.len() + self.library_to_add.len();
        }
        if sel.bios {
            total += self.bios_to_import.len();
        }
        if sel.pocket_ui_play_log {
            total += self.play_log_to_add.len() + usize::from(!self.play_history.is_empty());
        }
        if let Some(card) = &self.pocket_ui_card {
            if sel.saves && !self.android_save_mode {
                total += card.saves.len();
            }
            if sel.pocket_ui_artwork {
                total += card.artwork.len();
            }
            if sel.pocket_ui_settings {
                total += card.settings_files.len();
            }
        }
        total
    }

    /// What is already in place, in one line, for the setup's page and Settings' (`setup.rs`, `app_migration.rs`).
    pub fn in_place_line(&self) -> String {
        let (games, systems) = (self.games_in_place, self.systems_in_place);
        // Whole sentences for one game and one system: the tables translate sentences, not their parts.
        match (games, systems, self.covers_in_place) {
            (1, 1, 0) => "1 game across 1 system ready in place.".into(),
            (1, 1, _) => "1 game across 1 system, 1 cover ready in place.".into(),
            (_, 1, 0) => format!("{games} games across 1 system ready in place."),
            (_, 1, 1) => format!("{games} games across 1 system, 1 cover ready in place."),
            (_, 1, covers) => format!("{games} games across 1 system, {covers} covers ready in place."),
            (_, _, 0) => format!("{games} games across {systems} systems ready in place."),
            (_, _, 1) => format!("{games} games across {systems} systems, 1 cover ready in place."),
            (_, _, covers) => format!("{games} games across {systems} systems, {covers} covers ready in place."),
        }
    }

    /// Whether "Favourites & ratings" has something: one of those, or what else is known of the games.
    pub fn has_favorites_or_details(&self) -> bool {
        !self.favorites_to_add.is_empty() || !self.ratings_to_add.is_empty() || !self.library_to_add.is_empty()
    }

    /// Games whose play the import brings: recently played ones, or those of the play log when it holds more.
    pub fn played_games(&self) -> usize {
        self.play_log_to_add.len().max(self.play_history.games.len())
    }

    /// Demo summary used for headless visual QA snapshots (`--snapshot setup:first-migrate`).
    pub fn demo() -> Self {
        Self {
            games_in_place: 148,
            systems_in_place: 6,
            covers_in_place: 132,
            covers_missing: 16,
            saves_in_place: 14,
            saves_to_import: ScanResult {
                to_copy: (0..24)
                    .map(|i| card_save_import::PlannedCopy {
                        src: PathBuf::from(format!("/card/saves/gba/game_{i}.srm")),
                        dst: PathBuf::from(format!("/roms/gba/game_{i}.srm")),
                        system: "gba".to_string(),
                    })
                    .collect(),
                ..Default::default()
            },
            favorites_to_add: (0..19)
                .map(|i| ImportedFavorite {
                    system: "gba".to_string(),
                    name: format!("Game {i}"),
                    path: PathBuf::from(format!("/roms/gba/game_{i}.gba")),
                })
                .collect(),
            ratings_to_add: (0..12)
                .map(|i| ImportedRating {
                    path: PathBuf::from(format!("/roms/gba/game_{i}.gba")),
                    stars: 5,
                })
                .collect(),
            play_log_to_add: (0..8)
                .map(|i| ImportedPlayLog {
                    system: "snes".to_string(),
                    name: format!("Played {i}"),
                    path: PathBuf::from(format!("/roms/snes/played_{i}.sfc")),
                    last_played: 1_700_000_000 + i as u64,
                    play_secs: 3600,
                })
                .collect(),
            library_to_add: Foreign::default(),
            play_history: Arc::default(),
            bios_to_import: (0..3)
                .map(|i| PlannedBios {
                    src_root: PathBuf::from("/card"),
                    src_root_id: None,
                    src_rel: PathBuf::from(format!("bios/bios_{i}.bin")),
                    src_dir_id: None,
                    dst_rel: PathBuf::from(format!("bios_{i}.bin")),
                    bytes: 524_288,
                })
                .collect(),
            legacy_states: LegacyStatesReport {
                count: 17,
                systems: vec!["gba".to_string(), "snes".to_string(), "psx".to_string()],
                untouched: true,
            },
            pocket_ui_card: None,
            external_cards: Vec::new(),
            android_save_mode: false,
        }
    }
}

/// Which discovered categories the player chose to import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationSelection {
    pub saves: bool,
    pub favorites_and_ratings: bool,
    pub bios: bool,
    pub pocket_ui_artwork: bool,
    pub pocket_ui_settings: bool,
    pub pocket_ui_play_log: bool,
}

impl Default for MigrationSelection {
    fn default() -> Self {
        Self {
            saves: true,
            favorites_and_ratings: true,
            bios: true,
            pocket_ui_artwork: true,
            pocket_ui_settings: true,
            pocket_ui_play_log: true,
        }
    }
}

/// Outcome returned by [`apply`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub saves_copied: usize,
    pub saves_kept: usize,
    pub saves_failed: usize,
    pub favorites_added: usize,
    pub ratings_added: usize,
    pub play_log_added: usize,
    /// Games that got something from the card's `library.json` beside a rating.
    pub library_added: usize,
    /// Records added to the play log (`play_log::merge_into`).
    pub history_added: usize,
    pub history_failed: bool,
    pub bios_copied: usize,
    pub bios_failed: usize,
    pub artwork_copied: usize,
    pub artwork_failed: usize,
    pub settings_copied: usize,
    pub legacy_states_untouched: usize,
    pub stopped: bool,
    pub receipt_path: Option<PathBuf>,
}

impl MigrationReport {
    /// Whether something the shelf shows changed, so it has to be built again.
    pub fn changes_shelf(&self) -> bool {
        self.saves_copied > 0 || self.artwork_copied > 0 || self.favorites_added > 0 || self.library_added > 0
    }

    pub fn summary_line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.saves_copied == 1 {
            parts.push("1 save".to_string());
        } else if self.saves_copied > 1 {
            parts.push(format!("{} saves", self.saves_copied));
        }
        if self.favorites_added == 1 {
            parts.push("1 favourite".to_string());
        } else if self.favorites_added > 1 {
            parts.push(format!("{} favourites", self.favorites_added));
        }
        if self.ratings_added == 1 {
            parts.push("1 rating".to_string());
        } else if self.ratings_added > 1 {
            parts.push(format!("{} ratings", self.ratings_added));
        }
        if self.library_added == 1 {
            parts.push("details for 1 game".to_string());
        } else if self.library_added > 1 {
            parts.push(format!("details for {} games", self.library_added));
        }
        let played = if self.play_log_added > 0 { self.play_log_added } else { self.history_added };
        if played > 0 {
            parts.push(format!("{played} play log entries"));
        }
        if self.bios_copied == 1 {
            parts.push("1 BIOS file".to_string());
        } else if self.bios_copied > 1 {
            parts.push(format!("{} BIOS files", self.bios_copied));
        }
        if self.artwork_copied == 1 {
            parts.push("1 cover".to_string());
        } else if self.artwork_copied > 1 {
            parts.push(format!("{} covers", self.artwork_copied));
        }
        if self.settings_copied > 0 {
            parts.push("settings".to_string());
        }
        if parts.is_empty() {
            if self.saves_failed > 0 || self.bios_failed > 0 || self.artwork_failed > 0 || self.history_failed {
                "Could not finish importing. Your original files stayed untouched.".to_string()
            } else {
                "Nothing new to import. Your library is ready in place.".to_string()
            }
        } else {
            let joined = parts.join(", ");
            if self.stopped {
                format!("Stopped after importing {joined}. Originals stayed untouched.")
            } else {
                format!("Imported {joined}. Originals stayed untouched.")
            }
        }
    }
}

/// Returns true if `name` is an incompatible legacy emulator save state filename.
///
/// Crucially excludes Nintendo DS `.dsv` battery saves, standard battery saves
/// (`.srm`, `.sav`, `.rtc`, `.mcr`), and pocket-ui's own state files (`.pstate`, `.pstate.auto.z`).
pub fn is_legacy_state_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".pstate")
        || lower.ends_with(".pstate.auto.z")
        || lower.ends_with(".pstate.auto")
        || lower.ends_with(".dsv")
        || lower.ends_with(".srm")
        || lower.ends_with(".sav")
        || lower.ends_with(".rtc")
        || lower.ends_with(".mcr")
    {
        return false;
    }
    if lower.ends_with(".state")
        || lower.ends_with(".state.auto")
        || lower.ends_with(".sstate")
        || lower.ends_with(".savestate")
        || lower.ends_with(".ppst")
        || lower.ends_with(".dss")
    {
        return true;
    }
    if let Some((_, ext)) = lower.rsplit_once('.') {
        if let Some(rest) = ext.strip_prefix("state") {
            return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
        }
        if let Some(rest) = ext.strip_prefix("st") {
            return !rest.is_empty() && rest.len() <= 2 && rest.bytes().all(|b| b.is_ascii_digit());
        }
    }
    false
}

/// Counts incompatible legacy save states strictly read-only via `DirFd` (`O_NOFOLLOW`).
pub fn scan_legacy_states(roots: &[PathBuf], stop: &AtomicBool) -> LegacyStatesReport {
    let mut report = LegacyStatesReport::default();
    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();
    let mut visited_files: HashSet<(u64, u64)> = HashSet::new();
    let mut systems: BTreeSet<String> = BTreeSet::new();
    let mut budget = MAX_STATE_SCAN_ENTRIES;

    for root in roots {
        if stop.load(Ordering::Relaxed) || budget == 0 {
            break;
        }
        let Ok(fd) = DirFd::open_root_allow_mount(root) else { continue };
        walk_legacy_states(
            &fd,
            0,
            false,
            None,
            &mut visited_dirs,
            &mut visited_files,
            &mut systems,
            &mut report.count,
            &mut budget,
            stop,
        );
    }

    report.systems = systems.into_iter().collect();
    report.untouched = true;
    report
}

#[allow(clippy::too_many_arguments)]
fn walk_legacy_states(
    dir: &DirFd,
    depth: usize,
    in_state_dir: bool,
    system_hint: Option<&str>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    visited_files: &mut HashSet<(u64, u64)>,
    systems: &mut BTreeSet<String>,
    count: &mut usize,
    budget: &mut usize,
    stop: &AtomicBool,
) {
    if depth > MAX_SCAN_DEPTH || *budget == 0 || stop.load(Ordering::Relaxed) {
        return;
    }
    let Ok(id) = dir.identity() else { return };
    if !visited_dirs.insert((id.dev, id.ino)) {
        return;
    }
    let Ok(entries) = dir.read_entries() else { return };
    for entry in entries {
        if *budget == 0 || stop.load(Ordering::Relaxed) {
            break;
        }
        *budget -= 1;
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        match entry.kind {
            EntryKind::File => {
                if is_legacy_state_filename(name) {
                    if let Ok(st) = dir.stat_entry(&entry.name) {
                        if visited_files.insert((st.st_dev as u64, st.st_ino as u64)) {
                            *count += 1;
                            if let Some(sys) = system_hint {
                                systems.insert(sys.to_string());
                            }
                        }
                    }
                }
            }
            EntryKind::Dir => {
                if depth == MAX_SCAN_DEPTH {
                    continue;
                }
                let lower = name.to_ascii_lowercase();
                if matches!(lower.as_str(), ".git" | "backup" | "backups" | "sync-backups" | "pocket-ui" | "card-imports") {
                    continue;
                }
                let next_in_state = in_state_dir || STATE_DIR_NAMES.contains(&lower.as_str());
                let next_sys = infer_system_hint(name, system_hint);
                let should_enter = next_in_state
                    || lower == "retroarch"
                    || lower == "roms"
                    || lower == "psp"
                    || !crate::layouts::system_ids(name).is_empty()
                    || !card_save_import::systems_for_folder(name).is_empty()
                    || depth == 0;
                if !should_enter {
                    continue;
                }
                if let Ok(sub) = dir.open_subdir(&entry.name) {
                    walk_legacy_states(
                        &sub,
                        depth + 1,
                        next_in_state,
                        next_sys.as_deref(),
                        visited_dirs,
                        visited_files,
                        systems,
                        count,
                        budget,
                        stop,
                    );
                }
            }
            _ => {}
        }
    }
}

fn infer_system_hint(folder: &str, current: Option<&str>) -> Option<String> {
    if let Some(sys) = current {
        return Some(sys.to_string());
    }
    let ids = crate::layouts::system_ids(folder);
    if let Some(first) = ids.first() {
        return Some((*first).to_string());
    }
    let mapped = card_save_import::systems_for_folder(folder);
    if let Some(first) = mapped.first() {
        return Some(first.clone());
    }
    None
}

/// Opens a ROM directory safely anchored at the longest matching verified library root (or `/`
/// with full component-wise `O_NOFOLLOW` in the fallback case).
fn open_rom_subdir_safe(
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    rom_dir: &Path,
) -> Option<DirFd> {
    anchor_dst_dir(rom_dir, known_dst_roots).and_then(|a| a.dir_fd)
}

/// Counts shelf games that already have local in-place box art (either in pocket-ui's cover cache,
/// in `gamelist.xml` / `downloaded_media`, or in standard sibling picture folders via `DirFd`
/// `O_NOFOLLOW`, supporting `.png`, `.jpg`, and `.jpeg`). Strictly read-only, zero copies.
fn count_covers_in_place(
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    data_dir: &Path,
    gamelist_index: &GamelistIndex,
    games: &[ShelfGame],
    stop: &AtomicBool,
) -> (usize, usize) {
    let mut folder_art_cache: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut in_place = 0usize;
    let mut missing = 0usize;

    for g in games {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let own = crate::covers::active_cover_path(data_dir, &g.system, &g.path);
        if crate::background_io::exists(&own) || gamelist_index.has_box_art(&g.system, &g.path) {
            in_place += 1;
            continue;
        }
        let stem = g
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let has_sibling = if let Some(rom_dir) = g.path.parent() {
            let stems = folder_art_cache
                .entry(rom_dir.to_path_buf())
                .or_insert_with(|| collect_safe_art_stems(known_dst_roots, rom_dir));
            !stem.is_empty() && stems.contains(&stem)
        } else {
            false
        };
        if has_sibling {
            in_place += 1;
        } else {
            missing += 1;
        }
    }
    (in_place, missing)
}

/// Collects lowercase game stems with a valid non-symlink `.png`/`.jpg`/`.jpeg` cover inside a
/// ROM folder's picture subdirectories (`Imgs/`, `.media/`, `covers/`, `boxart/`, `media/covers/`, etc.).
fn collect_safe_art_stems(
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    rom_dir: &Path,
) -> HashSet<String> {
    let mut stems = HashSet::new();
    let Some(parent_fd) = open_rom_subdir_safe(known_dst_roots, rom_dir) else { return stems };
    let Ok(entries) = parent_fd.read_entries() else { return stems };
    for entry in entries {
        if entry.kind != EntryKind::Dir {
            continue;
        }
        let Some(folder_name) = entry.name.to_str() else { continue };
        let Ok(sub_fd) = parent_fd.open_subdir(&entry.name) else { continue };
        if folder_name.eq_ignore_ascii_case("media") {
            if let Ok(inner) = sub_fd.read_entries() {
                for ie in inner {
                    if ie.kind != EntryKind::Dir {
                        continue;
                    }
                    let Some(iname) = ie.name.to_str() else { continue };
                    let kind_folder = if iname.eq_ignore_ascii_case("images") { "covers" } else { iname };
                    if let Ok(leaf_fd) = sub_fd.open_subdir(&ie.name) {
                        scan_art_leaf_stems(&leaf_fd, kind_folder, &mut stems);
                    }
                }
            }
        } else {
            scan_art_leaf_stems(&sub_fd, folder_name, &mut stems);
        }
    }
    stems
}

fn scan_art_leaf_stems(leaf_fd: &DirFd, folder_name: &str, stems: &mut HashSet<String>) {
    let Ok(entries) = leaf_fd.read_entries() else { return };
    for entry in entries {
        if entry.kind != EntryKind::File || entry.size == 0 || entry.size > MAX_ARTWORK_BYTES {
            continue;
        }
        let Some(fname) = entry.name.to_str() else { continue };
        let lower = fname.to_ascii_lowercase();
        if !(lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")) {
            continue;
        }
        if let Some((game_key, kind)) = crate::layouts::listed_picture(folder_name, fname) {
            if kind <= crate::layouts::Kind::Likely {
                stems.insert(game_key);
            }
        }
    }
}

/// Counts battery saves already sitting right beside shelf ROMs (0 copies needed).
fn count_saves_in_place(
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    games: &[ShelfGame],
) -> usize {
    let mut dir_cache: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut count = 0usize;
    for g in games {
        let Some(parent) = g.path.parent() else { continue };
        let Some(stem) = g.path.file_stem().and_then(|s| s.to_str()) else { continue };
        let stem_low = stem.to_ascii_lowercase();
        let files = dir_cache.entry(parent.to_path_buf()).or_insert_with(|| {
            let mut set = HashSet::new();
            if let Some(fd) = open_rom_subdir_safe(known_dst_roots, parent) {
                if let Ok(entries) = fd.read_entries() {
                    for e in entries {
                        if e.kind == EntryKind::File && e.size > 0 {
                            if let Some(n) = e.name.to_str() {
                                set.insert(n.to_ascii_lowercase());
                            }
                        }
                    }
                }
            }
            set
        });
        if BATTERY_SAVE_EXTS
            .iter()
            .any(|ext| files.contains(&format!("{stem_low}.{ext}")))
        {
            count += 1;
        }
    }
    count
}

/// Parses neutral plain-text favourite lists (`favourites.txt`, `favorites.txt`,
/// `collections/favorites.txt`) and `miyoogamelist.xml` read-only via `DirFd` (`O_NOFOLLOW`),
/// returning new shelf matches not already in `seen`.
fn scan_neutral_favourite_lists(
    roots: &[PathBuf],
    games: &[ShelfGame],
    index: &GameIndex<'_>,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<ImportedFavorite>,
) {
    let mut by_name_any: HashMap<String, Vec<&ShelfGame>> = HashMap::new();
    let mut by_stem_any: HashMap<String, Vec<&ShelfGame>> = HashMap::new();
    for g in games {
        if let Some(n) = g.path.file_name().and_then(|s| s.to_str()) {
            by_name_any.entry(n.to_ascii_lowercase()).or_default().push(g);
        }
        if let Some(s) = g.path.file_stem().and_then(|s| s.to_str()) {
            by_stem_any.entry(s.to_ascii_lowercase()).or_default().push(g);
        }
    }

    let mut match_line = |raw_line: &str| {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return;
        }
        // Support `path`, `system/filename`, or JSON-ish / tab-separated lines.
        let path_part = trimmed.split('\t').next().unwrap_or(trimmed).trim();
        let norm = path_part.replace('\\', "/");
        let p = Path::new(&norm);
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else { return };
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(fname);

        // Try parent folder as system hint first.
        let parent_sys = p
            .parent()
            .and_then(|par| par.file_name())
            .and_then(|n| n.to_str())
            .map(card_save_import::systems_for_folder)
            .unwrap_or_default();

        let matched = if !parent_sys.is_empty() {
            match index.find_game(&parent_sys, fname) {
                MatchResult::Unique(g) => Some(g),
                MatchResult::None => match index.find_game(&parent_sys, stem) {
                    MatchResult::Unique(g) => Some(g),
                    _ => None,
                },
                MatchResult::Ambiguous => None,
            }
        } else {
            None
        }
        .or_else(|| {
            by_name_any
                .get(&fname.to_ascii_lowercase())
                .filter(|v| v.len() == 1)
                .map(|v| v[0])
        })
        .or_else(|| {
            by_stem_any
                .get(&stem.to_ascii_lowercase())
                .filter(|v| v.len() == 1)
                .map(|v| v[0])
        });

        if let Some(g) = matched {
            if seen.insert(g.path.clone()) {
                let name = g
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Game")
                    .to_string();
                out.push(ImportedFavorite {
                    system: g.system.clone(),
                    name,
                    path: g.path.clone(),
                });
            }
        }
    };

    let candidate_files: &[&[&str]] = &[
        &["favourites.txt"],
        &["favorites.txt"],
        &["collections", "favorites.txt"],
        &["collections", "favourites.txt"],
        &["miyoogamelist.xml"],
    ];

    let mut visited_files: HashSet<(u64, u64)> = HashSet::new();
    for root in roots {
        let Ok(root_fd) = DirFd::open_root_allow_mount(root) else { continue };
        for parts in candidate_files {
            if let Some(text) = read_rel_text_safe(&root_fd, parts, &mut visited_files) {
                if parts.last() == Some(&"miyoogamelist.xml") {
                    for p in parse_xml_paths(&text) {
                        match_line(&p);
                    }
                } else {
                    for line in text.lines() {
                        match_line(line);
                    }
                }
            }
        }
        // Also check per-system ROM folders for `miyoogamelist.xml` / `favourites.txt`.
        if let Ok(entries) = root_fd.read_entries() {
            for entry in entries {
                if entry.kind != EntryKind::Dir {
                    continue;
                }
                let Some(folder) = entry.name.to_str() else { continue };
                if let Ok(sub_fd) = root_fd.open_subdir(&entry.name) {
                    for fname in ["favourites.txt", "favorites.txt", "miyoogamelist.xml"] {
                        if let Some(text) = read_rel_text_safe(&sub_fd, &[fname], &mut visited_files) {
                            if fname == "miyoogamelist.xml" {
                                for p in parse_xml_paths(&text) {
                                    match_line(&format!("{folder}/{p}"));
                                }
                            } else {
                                for line in text.lines() {
                                    if line.contains('/') || line.contains('\\') {
                                        match_line(line);
                                    } else {
                                        match_line(&format!("{folder}/{line}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn read_rel_text_safe(
    root_fd: &DirFd,
    parts: &[&str],
    visited: &mut HashSet<(u64, u64)>,
) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let mut rel = PathBuf::new();
    for p in parts {
        rel.push(p);
    }
    let (mut f, id) = root_fd.open_rel_file_read(&rel).ok()?;
    if id.size == 0 || id.size > MAX_LIST_BYTES || !visited.insert((id.dev, id.ino)) {
        return None;
    }
    let mut buf = Vec::with_capacity(id.size as usize);
    io::Read::take(&mut f, MAX_LIST_BYTES).read_to_end(&mut buf).ok()?;
    Some(crate::gamelist::decode(&buf))
}

fn parse_xml_paths(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<path>") {
        let after = &rest[i + "<path>".len()..];
        let Some(end) = after.find("</path>") else { break };
        let val = after[..end].trim();
        if !val.is_empty() {
            out.push(val.to_string());
        }
        rest = &after[end + "</path>".len()..];
    }
    out
}

/// Scans `bios/`, `BIOS/`, `system/`, and `RetroArch/system/` under `roots` for BIOS files
/// missing from `bios_dir`, strictly via `DirFd` (`O_NOFOLLOW`).
fn scan_missing_bios(
    roots: &[PathBuf],
    bios_dir: &Path,
    stop: &AtomicBool,
) -> Vec<PlannedBios> {
    let mut out = Vec::new();
    let mut seen_dst: HashSet<String> = HashSet::new();
    let dst_id = DirFd::open_root_allow_mount(bios_dir).ok().and_then(|d| d.identity().ok());
    let dst_fd = DirFd::open_root_allow_mount(bios_dir).ok();

    let mut visited_dirs: HashSet<(u64, u64)> = HashSet::new();

    for root in roots {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(root_fd) = DirFd::open_root_allow_mount(root) else { continue };
        let Ok(root_dir_id) = dir_id(&root_fd) else { continue };
        let Ok(entries) = root_fd.read_entries() else { continue };
        for entry in entries {
            if entry.kind != EntryKind::Dir {
                continue;
            }
            let Some(name) = entry.name.to_str() else { continue };
            let lower = name.to_ascii_lowercase();
            let candidate: Option<(PathBuf, DirFd)> = if BIOS_DIR_NAMES.contains(&lower.as_str()) {
                root_fd
                    .open_subdir(&entry.name)
                    .ok()
                    .map(|fd| (PathBuf::from(&entry.name), fd))
            } else if lower == "roms" {
                root_fd.open_subdir(&entry.name).ok().and_then(|roms_fd| {
                    roms_fd.find_entry_ci(OsStr::new("bios")).ok().flatten().and_then(|be| {
                        if be.kind == EntryKind::Dir {
                            roms_fd
                                .open_subdir(&be.name)
                                .ok()
                                .map(|fd| (PathBuf::from(&entry.name).join(&be.name), fd))
                        } else {
                            None
                        }
                    })
                })
            } else if lower == "retroarch" {
                root_fd.open_subdir(&entry.name).ok().and_then(|ra_fd| {
                    ra_fd.find_entry_ci(OsStr::new("system")).ok().flatten().and_then(|se| {
                        if se.kind == EntryKind::Dir {
                            ra_fd
                                .open_subdir(&se.name)
                                .ok()
                                .map(|fd| (PathBuf::from(&entry.name).join(&se.name), fd))
                        } else {
                            None
                        }
                    })
                })
            } else {
                None
            };
            let Some((base_rel, src_fd)) = candidate else { continue };
            let Ok(src_id) = src_fd.identity() else { continue };
            if dst_id.as_ref().is_some_and(|d| d.same_root(&src_id)) {
                continue;
            }
            walk_bios_dir(
                root,
                root_dir_id,
                &base_rel,
                &src_fd,
                Path::new(""),
                0,
                dst_fd.as_ref(),
                &mut visited_dirs,
                &mut seen_dst,
                &mut out,
                stop,
            );
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn walk_bios_dir(
    src_root: &Path,
    src_root_id: DirId,
    base_rel: &Path,
    dir: &DirFd,
    rel: &Path,
    depth: usize,
    dst_fd: Option<&DirFd>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    seen_dst: &mut HashSet<String>,
    out: &mut Vec<PlannedBios>,
    stop: &AtomicBool,
) {
    if depth > 3 || stop.load(Ordering::Relaxed) {
        return;
    }
    let Ok(id) = dir.identity() else { return };
    if !visited_dirs.insert((id.dev, id.ino)) {
        return;
    }
    let Ok(cur_dir_id) = dir_id(dir) else { return };
    let Ok(entries) = dir.read_entries() else { return };
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let child_rel = if rel.as_os_str().is_empty() {
            PathBuf::from(name)
        } else {
            rel.join(name)
        };
        match entry.kind {
            EntryKind::Dir => {
                if let Ok(sub) = dir.open_subdir(&entry.name) {
                    walk_bios_dir(
                        src_root,
                        src_root_id,
                        base_rel,
                        &sub,
                        &child_rel,
                        depth + 1,
                        dst_fd,
                        visited_dirs,
                        seen_dst,
                        out,
                        stop,
                    );
                }
            }
            EntryKind::File => {
                if entry.size == 0 || entry.size > MAX_BIOS_BYTES {
                    continue;
                }
                let lower = name.to_ascii_lowercase();
                if matches!(lower.as_str(), "readme.txt" | "thumbs.db" | "desktop.ini") {
                    continue;
                }
                let dst_rel = sd_import::bios_place(&child_rel);
                if !is_plain_relative(&dst_rel) {
                    continue;
                }
                let key = dst_rel.to_string_lossy().to_ascii_lowercase();
                if seen_dst.contains(&key) {
                    continue;
                }
                if dst_fd.is_some_and(|dfd| rel_file_exists_ci(dfd, &dst_rel)) {
                    continue;
                }
                seen_dst.insert(key);
                out.push(PlannedBios {
                    src_root: src_root.to_path_buf(),
                    src_root_id: Some(src_root_id),
                    src_rel: base_rel.join(&child_rel),
                    src_dir_id: Some(cur_dir_id),
                    dst_rel,
                    bytes: entry.size,
                });
            }
            _ => {}
        }
    }
}

fn rel_file_exists_ci(root_fd: &DirFd, rel: &Path) -> bool {
    let mut cur: Option<DirFd> = None;
    let comps: Vec<&OsStr> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    if comps.is_empty() {
        return false;
    }
    for (idx, part) in comps.iter().enumerate() {
        let dir = cur.as_ref().unwrap_or(root_fd);
        let Ok(Some(entry)) = dir.find_entry_ci(part) else { return false };
        if idx + 1 == comps.len() {
            return true;
        }
        if entry.kind != EntryKind::Dir {
            return false;
        }
        let Ok(next) = dir.open_subdir(&entry.name) else { return false };
        cur = Some(next);
    }
    false
}

/// Detects an existing `pocket-ui` card (for example a previous ROCKNIX `STORAGE` card in slot 2
/// containing `.config/pocket-ui/`, or a removable card with `pocket-ui/`), strictly read-only.
///
/// A card may hold several data folders, each with a part: `.acc090/data` has the settings while the covers and an older
/// library lie in `.config/pocket-ui`. All of a card's folders are read, in the order of `candidates`: of a file, a field or
/// a game's entry that two of them have, the earlier folder's counts.
#[allow(clippy::too_many_arguments)]
fn detect_pocket_ui_card(
    roots: &[PathBuf],
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    own_data_dir: &Path,
    games: &[ShelfGame],
    index: &GameIndex<'_>,
    android_save_mode: bool,
    seen_favs: &mut HashSet<PathBuf>,
    seen_ratings: &mut HashMap<PathBuf, u8>,
    seen_recents: &mut HashMap<PathBuf, u64>,
    favs_out: &mut Vec<ImportedFavorite>,
    ratings_out: &mut Vec<ImportedRating>,
    play_log_out: &mut Vec<ImportedPlayLog>,
    stop: &AtomicBool,
) -> Option<(PocketUiCardFound, Foreign, play_log::Log)> {
    let own_id: Option<MountIdentity> = DirFd::open_root_allow_mount(own_data_dir)
        .ok()
        .and_then(|fd| fd.identity().ok());
    let own_fd = DirFd::open_root_allow_mount(own_data_dir).ok();
    let mut visited_data: HashSet<(u64, u64)> = HashSet::new();
    let own_library = LibraryMeta::load(own_data_dir);
    let own_log = play_log::read(own_data_dir);

    for root in roots {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(root_fd) = DirFd::open_root_allow_mount(root) else { continue };
        let Ok(card_root_id) = dir_id(&root_fd) else { continue };
        let candidates: &[&[&str]] = &[
            &[".acc090", "data"],
            &[".config", "pocket-ui"],
            &["pocket-ui"],
            &["pocket-ui-data"],
        ];
        // What this card's folders hold together. The first with something of pocket-ui's stands for the card.
        let mut primary: Option<(PathBuf, PathBuf, DirId)> = None;
        let favs_before = favs_out.len();
        let log_before = play_log_out.len();
        let mut settings_files = Vec::new();
        let mut settings_entries = Vec::new();
        let mut seen_settings: HashSet<String> = HashSet::new();
        let mut artwork = Vec::new();
        let mut seen_art_dst: HashSet<String> = HashSet::new();
        let mut library = LibraryMeta::default();
        let mut log = play_log::Log::default();
        // With Play history off here, nothing is added to it.
        let mut takes_history = crate::curator::prefs::shares_history(own_data_dir);
        for parts in candidates {
            let Some((data_path, data_rel, data_fd)) = open_candidate_subdir(root, &root_fd, parts) else {
                continue;
            };
            let Ok(cand_id) = data_fd.identity() else { continue };
            let Ok(data_dir_id) = dir_id(&data_fd) else { continue };
            if own_id.as_ref().is_some_and(|o| o.same_root(&cand_id)) {
                // This root already holds our own active data directory; do not fall through to
                // sibling directories (such as `.config/pocket-ui` beside `.acc090/data`) on it.
                break;
            }
            if !visited_data.insert((cand_id.dev, cand_id.ino)) {
                continue;
            }
            // Play history recorded before it was switched off stays private (`play_log::log_for`). A choice that is there and
            // can't be read counts as off. It holds for the card's older folders too, also when nothing else is in this one.
            takes_history &= match data_fd.find_entry_ci(OsStr::new(crate::curator::prefs::FILE)) {
                Ok(None) => true,
                Ok(Some(e)) => data_fd.read_file_bounded(&e.name, MAX_LIST_BYTES).is_ok_and(|b| crate::curator::prefs::history_in(&b)),
                Err(_) => false,
            };
            // Verify this directory actually holds pocket-ui data.
            let has_marker = [
                "settings.json",
                "favorites.json",
                "recents.json",
                "library.json",
                "mirror.json",
                "first-seen.tsv",
                crate::curator::prefs::FILE,
                store::FILE,
                play_log::FILE,
            ]
            .iter()
            .any(|f| data_fd.find_entry_ci(OsStr::new(f)).ok().flatten().is_some_and(|e| e.kind == EntryKind::File))
                || ["covers", "boxbacks", "boxsides", "game-settings", "core-options", "frames"]
                    .iter()
                    .any(|d| data_fd.find_entry_ci(OsStr::new(d)).ok().flatten().is_some_and(|e| e.kind == EntryKind::Dir));
            if !has_marker {
                continue;
            }
            primary.get_or_insert_with(|| (data_path, data_rel.clone(), data_dir_id));

            let mut read_seen = HashSet::new();

            // 1. Favourites from old pocket-ui favorites.json
            if let Some(text) = read_rel_text_safe(&data_fd, &["favorites.json"], &mut read_seen) {
                if let Ok(list) = serde_json::from_str::<Vec<crate::favorites::Favorite>>(&text) {
                    for fav in list {
                        if let Some(g) = map_old_path_to_shelf(&fav.system, &fav.path, games, index) {
                            if seen_favs.insert(g.path.clone()) {
                                favs_out.push(ImportedFavorite {
                                    system: g.system.clone(),
                                    name: fav.name,
                                    path: g.path.clone(),
                                });
                            }
                        }
                    }
                }
            }

            // 2. Play log from old pocket-ui recents.json
            let from_earlier: HashSet<PathBuf> = play_log_out[log_before..].iter().map(|p| p.path.clone()).collect();
            if let Some(text) = read_rel_text_safe(&data_fd, &["recents.json"], &mut read_seen) {
                if let Ok(list) = serde_json::from_str::<Vec<crate::recents::Recent>>(&text) {
                    for r in list {
                        if let Some(g) = map_old_path_to_shelf(&r.system, &r.path, games, index) {
                            if from_earlier.contains(&g.path) {
                                continue;
                            }
                            let existing_ts = seen_recents.get(&g.path).copied().unwrap_or(0);
                            if r.last_played > existing_ts || r.play_secs > 0 && existing_ts == 0 {
                                seen_recents.insert(g.path.clone(), r.last_played.max(existing_ts));
                                play_log_out.push(ImportedPlayLog {
                                    system: g.system.clone(),
                                    name: r.name,
                                    path: g.path.clone(),
                                    last_played: r.last_played,
                                    play_secs: r.play_secs,
                                });
                            }
                        }
                    }
                }
            }

            // 3. library.json: ratings, and everything else it knows of the games here.
            if let Some(theirs) = read_rel_text_safe(&data_fd, &["library.json"], &mut read_seen).and_then(|t| LibraryMeta::read_foreign(&t)) {
                let here = |old: &Path| {
                    let hint = old.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
                    map_old_path_to_shelf(hint, old, games, index).map(|g| g.path.clone())
                };
                let mut found = Foreign { stickers: theirs.stickers, ..Default::default() };
                for (old, mut meta) in theirs.games {
                    let Some(path) = here(&old) else { continue };
                    let stars = std::mem::take(&mut meta.rating);
                    if (1..=5).contains(&stars) && seen_ratings.get(&path).copied().unwrap_or(0) == 0 {
                        seen_ratings.insert(path.clone(), stars);
                        ratings_out.push(ImportedRating { path: path.clone(), stars });
                    }
                    found.games.push((path, meta));
                }
                found.preferred = theirs.preferred.into_iter().filter_map(|(work, old)| Some((work, here(Path::new(&old))?.to_str()?.to_string()))).collect();
                library.add_foreign(&found);
            }

            // 3b. The play log, unless Play history is off here or on the card.
            let theirs = data_fd
                .find_entry_ci(OsStr::new(play_log::FILE))
                .ok()
                .flatten()
                .filter(|e| takes_history && e.kind == EntryKind::File)
                .and_then(|e| data_fd.read_file_bounded(&e.name, play_log::MAX_BYTES).ok())
                .and_then(|bytes| play_log::decode(&bytes).ok());
            if let Some(theirs) = theirs {
                // A game that isn't here keeps its old path: what was played counts all the same.
                let here = |g: &play_log::Game| {
                    let path = map_old_path_to_shelf(&g.system, Path::new(&g.path), games, index).and_then(|g| g.path.to_str());
                    path.unwrap_or(&g.path).to_string()
                };
                let new = play_log::additions(&log, &theirs, &here);
                log.extend(&new);
            }

            // 4. Allowlisted settings and data files missing from current data_dir
            //    (the top-level files, game-settings/, core-options/, frames/), with nothing unknown in them.
            //    Never includes secrets, tokens, paired sessions, SSH keys, Wi-Fi passwords, logs, or caches.
            for name in migration_data::top_level_files().chain([store::FILE]) {
                // favorites.json, recents.json, library.json and the play log are merged additively above; only
                // copy the other files via RENAME_NOREPLACE.
                if matches!(name, "favorites.json" | "recents.json" | "library.json" | play_log::FILE) {
                    continue;
                }
                if let Ok(Some(e)) = data_fd.find_entry_ci(OsStr::new(name)) {
                    if e.kind == EntryKind::File && e.size > 0 && e.size <= MAX_LIST_BYTES {
                        let dst_rel = PathBuf::from(&e.name);
                        let key = dst_rel.to_string_lossy().to_ascii_lowercase();
                        let missing_locally = own_fd
                            .as_ref()
                            .is_none_or(|ofd| !rel_file_exists_ci(ofd, &dst_rel));
                        // A damaged file, or one with nothing of pocket-ui's in it, doesn't stand in the way of a sound one in
                        // the card's next folder.
                        let sound = || {
                            let bytes = data_fd.read_file_bounded(&e.name, MAX_LIST_BYTES);
                            bytes.is_ok_and(|b| clean_top_level(name, &b).is_some_and(|b| migration_data::says_something(&b)))
                        };
                        if missing_locally && !seen_settings.contains(&key) && sound() {
                            seen_settings.insert(key);
                            settings_files.push(dst_rel.clone());
                            settings_entries.push(PlannedDataFile {
                                src_root: root.clone(),
                                src_root_id: card_root_id,
                                src_rel: data_rel.join(&e.name),
                                src_dir_id: data_dir_id,
                                dst_rel,
                                bytes: e.size,
                            });
                        }
                    }
                }
            }
            for (subdir, max_bytes) in [
                ("game-settings", MAX_LIST_BYTES),
                ("core-options", MAX_LIST_BYTES),
                ("frames", MAX_ARTWORK_BYTES),
            ] {
                if let Ok(sub_fd) = data_fd.open_subdir(OsStr::new(subdir)) {
                    let mut visited_sub = HashSet::new();
                    collect_card_data_subdir(
                        root,
                        card_root_id,
                        &data_rel.join(subdir),
                        Path::new(subdir),
                        &sub_fd,
                        0,
                        subdir,
                        max_bytes,
                        own_fd.as_ref(),
                        &mut visited_sub,
                        &mut seen_settings,
                        &mut settings_files,
                        &mut settings_entries,
                        stop,
                    );
                }
            }

            // 5. Artwork under covers/, boxbacks/, boxsides/ missing locally.
            //    On ROCKNIX cards, `.acc090/data/{covers,boxbacks,boxsides}` are symlinks pointing to
            //    `/storage/.config/pocket-ui/{covers,boxbacks,boxsides}`. `open_subdir` uses `O_NOFOLLOW` so symlinks are
            //    never followed; those folders are read as `.config/pocket-ui`'s own, the next of the candidates.
            for art_kind in ["covers", "boxbacks", "boxsides"] {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(art_fd) = data_fd.open_subdir(OsStr::new(art_kind)) {
                    collect_card_artwork(
                        root,
                        card_root_id,
                        &data_rel.join(art_kind),
                        art_kind,
                        &art_fd,
                        own_fd.as_ref(),
                        &mut seen_art_dst,
                        &mut artwork,
                        stop,
                    );
                }
            }
        }
        let Some((data_dir, data_rel, data_dir_id)) = primary else { continue };

        // 6. Battery saves sitting beside ROMs under <old_card>/roms/<sys>/ (e.g. ROCKNIX STORAGE in slot 2).
        // Under Android save rules, battery saves go exclusively into app-private storage via `android_save_import`.
        let mut card_saves = Vec::new();
        let mut card_save_units = Vec::new();
        if !android_save_mode {
            if let Ok(Some(roms_entry)) = root_fd.find_entry_ci(OsStr::new("roms")) {
                if roms_entry.kind == EntryKind::Dir {
                    if let Ok(old_roms_fd) = root_fd.open_subdir(&roms_entry.name) {
                        collect_card_rom_saves(
                            root,
                            card_root_id,
                            &roms_entry.name,
                            &old_roms_fd,
                            known_dst_roots,
                            index,
                            &mut card_saves,
                            &mut card_save_units,
                            stop,
                        );
                    }
                }
            }
        }

        // Only what this device doesn't have yet counts: a card read a second time has nothing new.
        let library = library.as_foreign().new_to(&own_library);
        let log = play_log::additions(&own_log, &log, &|g| g.path.clone());
        let favorites_count = favs_out.len() - favs_before;
        let play_log_count = play_log_out.len() - log_before;
        if favorites_count > 0
            || play_log_count > 0
            || !library.is_empty()
            || !log.is_empty()
            || !settings_files.is_empty()
            || !artwork.is_empty()
            || !card_saves.is_empty()
        {
            let saves_count = card_saves.len();
            let card = PocketUiCardFound {
                card_root: root.clone(),
                card_root_id,
                data_dir,
                data_rel,
                data_dir_id,
                favorites_count,
                play_log_count,
                settings_files,
                settings_entries,
                artwork,
                saves: card_saves,
                save_units: card_save_units,
                saves_count,
            };
            return Some((card, library, log));
        }
    }
    None
}

fn open_candidate_subdir(root: &Path, root_fd: &DirFd, parts: &[&str]) -> Option<(PathBuf, PathBuf, DirFd)> {
    let mut cur: Option<DirFd> = None;
    let mut path = root.to_path_buf();
    let mut rel = PathBuf::new();
    for part in parts {
        let dir = cur.as_ref().unwrap_or(root_fd);
        let entry = dir.find_entry_ci(OsStr::new(part)).ok()??;
        if entry.kind != EntryKind::Dir {
            return None;
        }
        let next = dir.open_subdir(&entry.name).ok()?;
        path.push(&entry.name);
        rel.push(&entry.name);
        cur = Some(next);
    }
    cur.map(|fd| (path, rel, fd))
}

fn map_old_path_to_shelf<'a>(
    system_hint: &str,
    old_path: &Path,
    games: &'a [ShelfGame],
    index: &GameIndex<'a>,
) -> Option<&'a ShelfGame> {
    if let Some(exact) = games.iter().find(|g| g.path == old_path) {
        return Some(exact);
    }
    let fname = old_path.file_name()?.to_str()?;
    let stem = old_path.file_stem()?.to_str().unwrap_or(fname);
    let systems = if !system_hint.is_empty() {
        let mut s = card_save_import::systems_for_folder(system_hint);
        let low = system_hint.to_ascii_lowercase();
        if !s.contains(&low) {
            s.insert(0, low);
        }
        s
    } else {
        Vec::new()
    };
    if !systems.is_empty() {
        match index.find_game(&systems, fname) {
            MatchResult::Unique(g) => return Some(g),
            MatchResult::None => {
                if let MatchResult::Unique(g) = index.find_game(&systems, stem) {
                    return Some(g);
                }
            }
            MatchResult::Ambiguous => return None,
        }
    }
    None
}

struct CardSaveCand {
    prio: u8,
    save: PlannedCardSave,
}

struct CardSaveBucket {
    game: ShelfGame,
    dst_dir: PathBuf,
    stem: String,
    srams: Vec<CardSaveCand>,
    rtcs: Vec<CardSaveCand>,
}

fn resolve_card_role(mut cands: Vec<CardSaveCand>) -> Option<Option<PlannedCardSave>> {
    if cands.is_empty() {
        return Some(None);
    }
    if cands.len() == 1 {
        return Some(Some(cands.remove(0).save));
    }
    let first = &cands[0].save;
    for other in &cands[1..] {
        if !first.dst_name.eq_ignore_ascii_case(&other.save.dst_name) {
            return None;
        }
        let identical = (|| -> Option<bool> {
            let dir_a = open_verified_subdir(
                &first.src_root,
                first.src_root_id,
                first.src_rel.parent().unwrap_or_else(|| Path::new("")),
                first.src_dir_id,
            )
            .ok()?;
            let dir_b = open_verified_subdir(
                &other.save.src_root,
                other.save.src_root_id,
                other.save.src_rel.parent().unwrap_or_else(|| Path::new("")),
                other.save.src_dir_id,
            )
            .ok()?;
            let (fa, ida) = dir_a.open_file_read(first.src_rel.file_name()?).ok()?;
            let (fb, idb) = dir_b.open_file_read(other.save.src_rel.file_name()?).ok()?;
            Some(same_open_files(fa, ida, fb, idb))
        })()
        .unwrap_or(false);
        if !identical {
            return None;
        }
    }
    cands.sort_by(|a, b| b.prio.cmp(&a.prio).then_with(|| a.save.src_rel.cmp(&b.save.src_rel)));
    Some(Some(cands.remove(0).save))
}

#[allow(clippy::too_many_arguments)]
fn collect_card_rom_saves(
    card_root: &Path,
    card_root_id: DirId,
    roms_entry_name: &OsStr,
    old_roms_fd: &DirFd,
    known_dst_roots: &[(PathBuf, DirFd, DirId)],
    index: &GameIndex<'_>,
    saves_out: &mut Vec<PlannedCardSave>,
    units_out: &mut Vec<PlannedCardSaveUnit>,
    stop: &AtomicBool,
) {
    let Ok(sys_entries) = old_roms_fd.read_entries() else { return };
    let mut buckets: BTreeMap<(PathBuf, String), CardSaveBucket> = BTreeMap::new();

    for se in sys_entries {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if se.kind != EntryKind::Dir {
            continue;
        }
        let Some(sys_folder) = se.name.to_str() else { continue };
        let systems = card_save_import::systems_for_folder(sys_folder);
        if systems.is_empty() {
            continue;
        }
        let Ok(sys_fd) = old_roms_fd.open_subdir(&se.name) else { continue };
        let Ok(src_dir_id) = dir_id(&sys_fd) else { continue };
        let Ok(files) = sys_fd.read_entries() else { continue };
        for fe in files {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if fe.kind != EntryKind::File || fe.size == 0 || fe.size > card_save_import::MAX_SAVE_BYTES {
                continue;
            }
            let Some(fname) = fe.name.to_str() else { continue };
            let Some((base, ext_raw)) = fname.rsplit_once('.') else { continue };
            let ext = ext_raw.to_ascii_lowercase();
            if !BATTERY_SAVE_EXTS.contains(&ext.as_str()) {
                continue;
            }
            let MatchResult::Unique(game) = index.find_game(&systems, base) else { continue };
            let Some((dst_path, _alt)) = card_save_import::target_for_save(game, &ext) else { continue };
            let Some(dst_dir) = dst_path.parent() else { continue };
            let Some(dst_name) = dst_path.file_name().and_then(|n| n.to_str()) else { continue };
            let Some(stem) = game.path.file_stem().and_then(|s| s.to_str()) else { continue };

            let key = (dst_dir.to_path_buf(), stem.to_ascii_lowercase());
            let bucket = buckets.entry(key).or_insert_with(|| CardSaveBucket {
                game: game.clone(),
                dst_dir: dst_dir.to_path_buf(),
                stem: stem.to_string(),
                srams: Vec::new(),
                rtcs: Vec::new(),
            });
            let prio = card_save_import::source_priority(&ext, card_save_import::is_ds_system(&game.system));
            let planned = PlannedCardSave {
                system: game.system.clone(),
                src_root: card_root.to_path_buf(),
                src_root_id: card_root_id,
                src_rel: PathBuf::from(roms_entry_name).join(sys_folder).join(fname),
                src_dir_id,
                dst_dir: dst_dir.to_path_buf(),
                dst_name: dst_name.to_string(),
                siblings: card_save_import::sibling_save_names(game),
                bytes: fe.size,
            };
            let cand = CardSaveCand { prio, save: planned };
            if ext == "rtc" {
                bucket.rtcs.push(cand);
            } else {
                bucket.srams.push(cand);
            }
        }
    }

    for bucket in buckets.into_values() {
        let Some(resolved_sram) = resolve_card_role(bucket.srams) else { continue };
        let Some(resolved_rtc) = resolve_card_role(bucket.rtcs) else { continue };
        // Never copy an orphan `.rtc` without its SRAM save.
        if resolved_sram.is_none() {
            continue;
        }

        // Anchor destination at the longest matching verified library root (or `/` with full
        // component-wise `O_NOFOLLOW` in the fallback case).
        let Some(anchored) = anchor_dst_dir(&bucket.dst_dir, known_dst_roots) else {
            continue;
        };

        // Never self-match if the source directory IS the destination directory!
        if let Some(did) = anchored.dir_id {
            if resolved_sram.as_ref().is_some_and(|s| s.src_dir_id == did)
                || resolved_rtc.as_ref().is_some_and(|r| r.src_dir_id == did)
            {
                continue;
            }
        }

        // Strictly read-only inspection of any pending pair journal: never rename or delete during scan!
        let siblings = card_save_import::sibling_save_names(&bucket.game);
        if let Some(dst_fd) = anchored.dir_fd.as_ref() {
            let pending_half = match inspect_pair_journal_in_dir(dst_fd, &bucket.stem) {
                PairJournalPreview::WillRollBack(name)
                | PairJournalPreview::WillRecoverForward(name) => Some(name),
                PairJournalPreview::None | PairJournalPreview::Other => None,
            };
            let occupied_or_err = siblings.iter().any(|sib| match dst_fd.find_entry_ci(OsStr::new(sib)) {
                Ok(Some(found)) => !pending_half.as_deref().is_some_and(|half| {
                    found
                        .name
                        .to_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(half))
                }),
                Ok(None) => false,
                Err(_) => true,
            });
            if occupied_or_err {
                continue;
            }
        }

        match (resolved_sram, resolved_rtc) {
            (Some(sram), Some(rtc)) => {
                saves_out.push(sram.clone());
                saves_out.push(rtc.clone());
                units_out.push(PlannedCardSaveUnit::Pair {
                    sram,
                    rtc,
                    stem: bucket.stem,
                    dst_root: anchored.root,
                    dst_root_id: anchored.root_id,
                    dst_dir_rel: anchored.rel,
                    dst_dir_id: anchored.dir_id,
                    dst_existing_ancestor: anchored.existing_ancestor,
                    siblings,
                });
            }
            (Some(save), None) => {
                saves_out.push(save.clone());
                units_out.push(PlannedCardSaveUnit::Single {
                    save,
                    stem: bucket.stem,
                    dst_root: anchored.root,
                    dst_root_id: anchored.root_id,
                    dst_dir_rel: anchored.rel,
                    dst_dir_id: anchored.dir_id,
                    dst_existing_ancestor: anchored.existing_ancestor,
                    siblings,
                });
            }
            (None, _) => {}
        }
    }
}

fn open_card_save_verified(save: &PlannedCardSave) -> io::Result<(std::fs::File, crate::fsutil::dirfd::FileId)> {
    let parent = save.src_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = save
        .src_rel
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing card save filename"))?;
    let dir = open_verified_subdir(&save.src_root, save.src_root_id, parent, save.src_dir_id)?;
    dir.open_file_read(fname)
}

fn card_sram_matches_sep(sep_unit: &PlannedUnit, card_sram: &PlannedCardSave) -> bool {
    let Some(sep_name) = sep_unit.sram_dst_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !sep_name.eq_ignore_ascii_case(&card_sram.dst_name) {
        return false;
    }
    let Ok((fa, ida)) = sep_unit.open_sram_verified() else { return false };
    let Ok((fb, idb)) = open_card_save_verified(card_sram) else { return false };
    same_open_files(fa, ida, fb, idb)
}

fn card_rtc_matches_sep(sep_unit: &PlannedUnit, card_rtc: &PlannedCardSave) -> bool {
    let Some(Ok((fa, ida))) = sep_unit.open_rtc_verified() else { return false };
    let Ok((fb, idb)) = open_card_save_verified(card_rtc) else { return false };
    same_open_files(fa, ida, fb, idb)
}

/// Reconciles the separate-saves plan (`saves/`) and the existing `pocket-ui` card plan (`roms/`)
/// per target game `(dst_dir, stem)` before preview and before apply:
/// - When both plans carry the exact same SRAM and one also carries the matching `.rtc`, the
///   complete SRAM+RTC pair wins so the lone SRAM never blocks the pair or drops the RTC.
/// - Identical duplicate singles or identical duplicate pairs deduplicate to one copy.
/// - Conflicting (differing) saves for the same game are removed from both copy plans and
///   reported in `ambiguous` instead of silently letting one plan shadow the other.
fn reconcile_save_plans(saves_to_import: &mut ScanResult, card: &mut PocketUiCardFound) {
    let mut ambiguous_keys: HashSet<(PathBuf, String)> = HashSet::new();
    for c in &saves_to_import.ambiguous {
        if let (Some(dir), Some(stem)) = (
            c.dst.parent(),
            c.dst.file_stem().and_then(|s| s.to_str()),
        ) {
            if !dir.as_os_str().is_empty() && !stem.is_empty() {
                ambiguous_keys.insert((dir.to_path_buf(), stem.to_ascii_lowercase()));
            }
        }
    }

    let mut sep_by_key: HashMap<(PathBuf, String), usize> = HashMap::new();
    for (idx, u) in saves_to_import.units.iter().enumerate() {
        if let Some(key) = u.target_key() {
            sep_by_key.insert(key, idx);
        }
    }

    let mut drop_sep: HashSet<usize> = HashSet::new();
    let mut kept_card_units: Vec<PlannedCardSaveUnit> = Vec::new();

    for card_unit in std::mem::take(&mut card.save_units) {
        let key = card_unit.target_key();
        if ambiguous_keys.contains(&key) {
            saves_to_import.ambiguous.extend(card_unit.planned_copies());
            continue;
        }
        let Some(&sep_idx) = sep_by_key.get(&key) else {
            kept_card_units.push(card_unit);
            continue;
        };
        let sep_unit = &saves_to_import.units[sep_idx];
        match (sep_unit.is_pair(), &card_unit) {
            // Separate plan has lone SRAM, card plan has complete SRAM+RTC pair.
            (false, PlannedCardSaveUnit::Pair { sram, .. }) => {
                if card_sram_matches_sep(sep_unit, sram) {
                    drop_sep.insert(sep_idx);
                    kept_card_units.push(card_unit);
                } else {
                    drop_sep.insert(sep_idx);
                    saves_to_import.ambiguous.extend(sep_unit.planned_copies());
                    saves_to_import.ambiguous.extend(card_unit.planned_copies());
                }
            }
            // Separate plan has complete SRAM+RTC pair, card plan has lone SRAM.
            (true, PlannedCardSaveUnit::Single { save, .. }) => {
                if !card_sram_matches_sep(sep_unit, save) {
                    drop_sep.insert(sep_idx);
                    saves_to_import.ambiguous.extend(sep_unit.planned_copies());
                    saves_to_import.ambiguous.extend(card_unit.planned_copies());
                }
            }
            // Both plans have a single SRAM.
            (false, PlannedCardSaveUnit::Single { save, .. }) => {
                if !card_sram_matches_sep(sep_unit, save) {
                    drop_sep.insert(sep_idx);
                    saves_to_import.ambiguous.extend(sep_unit.planned_copies());
                    saves_to_import.ambiguous.extend(card_unit.planned_copies());
                }
            }
            // Both plans have complete SRAM+RTC pairs.
            (true, PlannedCardSaveUnit::Pair { sram, rtc, .. }) => {
                if !(card_sram_matches_sep(sep_unit, sram) && card_rtc_matches_sep(sep_unit, rtc)) {
                    drop_sep.insert(sep_idx);
                    saves_to_import.ambiguous.extend(sep_unit.planned_copies());
                    saves_to_import.ambiguous.extend(card_unit.planned_copies());
                }
            }
        }
    }

    if !drop_sep.is_empty() {
        let kept_sep_units: Vec<PlannedUnit> = std::mem::take(&mut saves_to_import.units)
            .into_iter()
            .enumerate()
            .filter_map(|(i, u)| (!drop_sep.contains(&i)).then_some(u))
            .collect();
        saves_to_import.to_copy = kept_sep_units
            .iter()
            .flat_map(PlannedUnit::planned_copies)
            .collect();
        saves_to_import.units = kept_sep_units;
    }

    card.saves = kept_card_units
        .iter()
        .flat_map(|u| match u {
            PlannedCardSaveUnit::Single { save, .. } => vec![save.clone()],
            PlannedCardSaveUnit::Pair { sram, rtc, .. } => vec![sram.clone(), rtc.clone()],
        })
        .collect();
    card.save_units = kept_card_units;
}

fn plans_overlap(saves_to_import: &ScanResult, card: &PocketUiCardFound) -> bool {
    let card_keys: HashSet<(PathBuf, String)> = card
        .save_units
        .iter()
        .map(PlannedCardSaveUnit::target_key)
        .collect();
    if card_keys.is_empty() {
        return false;
    }
    if saves_to_import
        .units
        .iter()
        .filter_map(PlannedUnit::target_key)
        .any(|k| card_keys.contains(&k))
    {
        return true;
    }
    saves_to_import.ambiguous.iter().any(|c| {
        c.dst
            .parent()
            .zip(c.dst.file_stem().and_then(|s| s.to_str()))
            .is_some_and(|(d, s)| card_keys.contains(&(d.to_path_buf(), s.to_ascii_lowercase())))
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_card_data_subdir(
    card_root: &Path,
    card_root_id: DirId,
    src_base_rel: &Path,
    dst_base_rel: &Path,
    dir: &DirFd,
    depth: usize,
    root_subdir: &str,
    max_bytes: u64,
    own_fd: Option<&DirFd>,
    visited_dirs: &mut HashSet<(u64, u64)>,
    seen_dst: &mut HashSet<String>,
    settings_files: &mut Vec<PathBuf>,
    settings_entries: &mut Vec<PlannedDataFile>,
    stop: &AtomicBool,
) {
    if depth > 1 || stop.load(Ordering::Relaxed) {
        return;
    }
    let Ok(id) = dir.identity() else { return };
    if !visited_dirs.insert((id.dev, id.ino)) {
        return;
    }
    let Ok(cur_dir_id) = dir_id(dir) else { return };
    let Ok(entries) = dir.read_entries() else { return };
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if entry.kind == EntryKind::Symlink {
            continue;
        }
        let Some(name) = entry.name.to_str() else { continue };
        // Which names may come is each folder's own rule to say: a file here is named after a game.
        if name.starts_with('.') {
            continue;
        }
        let next_src = src_base_rel.join(name);
        let next_dst = dst_base_rel.join(name);
        match entry.kind {
            EntryKind::Dir => {
                if depth >= 1 {
                    continue;
                }
                if root_subdir == "core-options" {
                    continue;
                }
                if root_subdir == "game-settings" && !is_known_settings_system(name) {
                    continue;
                }
                if let Ok(sub) = dir.open_subdir(&entry.name) {
                    collect_card_data_subdir(
                        card_root,
                        card_root_id,
                        &next_src,
                        &next_dst,
                        &sub,
                        depth + 1,
                        root_subdir,
                        max_bytes,
                        own_fd,
                        visited_dirs,
                        seen_dst,
                        settings_files,
                        settings_entries,
                        stop,
                    );
                }
            }
            EntryKind::File => {
                if entry.size == 0 || entry.size > max_bytes {
                    continue;
                }
                if !is_plain_relative(&next_dst) {
                    continue;
                }
                let rel_str = next_dst.to_string_lossy();
                let allowed = match root_subdir {
                    "game-settings" | "core-options" => {
                        is_allowed_settings_subdir_rel(&rel_str)
                            && dir
                                .read_file_bounded(&entry.name, max_bytes)
                                .ok()
                                .is_some_and(|bytes| {
                                    validate_settings_subdir_bytes(&rel_str, &bytes).is_ok() && migration_data::says_something(&bytes)
                                })
                    }
                    "frames" => {
                        is_allowed_frames_rel(&rel_str)
                            && (!migration_data::is_cleaned(&rel_str)
                                || dir.read_file_bounded(&entry.name, max_bytes).is_ok_and(|b| migration_data::clean(&rel_str, &b).is_ok()))
                    }
                    _ => false,
                };
                if !allowed {
                    continue;
                }
                let key = rel_str.to_ascii_lowercase();
                if seen_dst.contains(&key) {
                    continue;
                }
                if own_fd.is_some_and(|ofd| rel_file_exists_ci(ofd, &next_dst)) {
                    continue;
                }
                seen_dst.insert(key);
                settings_files.push(next_dst.clone());
                settings_entries.push(PlannedDataFile {
                    src_root: card_root.to_path_buf(),
                    src_root_id: card_root_id,
                    src_rel: next_src,
                    src_dir_id: cur_dir_id,
                    dst_rel: next_dst,
                    bytes: entry.size,
                });
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_card_artwork(
    card_root: &Path,
    card_root_id: DirId,
    art_base_rel: &Path,
    art_kind: &str,
    covers_fd: &DirFd,
    own_fd: Option<&DirFd>,
    seen_dst: &mut HashSet<String>,
    out: &mut Vec<PlannedArtwork>,
    stop: &AtomicBool,
) {
    let Ok(sys_entries) = covers_fd.read_entries() else { return };
    for se in sys_entries {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if se.kind != EntryKind::Dir {
            continue;
        }
        let Some(sys_name) = se.name.to_str() else { continue };
        if sys_name.starts_with('.') || sys_name.eq_ignore_ascii_case("custom") {
            continue;
        }
        let Ok(sys_fd) = covers_fd.open_subdir(&se.name) else { continue };
        let Ok(src_dir_id) = dir_id(&sys_fd) else { continue };
        let Ok(files) = sys_fd.read_entries() else { continue };
        for fe in files {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if fe.kind != EntryKind::File || fe.size == 0 || fe.size > MAX_ARTWORK_BYTES {
                continue;
            }
            let Some(fname) = fe.name.to_str() else { continue };
            let low = fname.to_ascii_lowercase();
            if !(low.ends_with(".png") || low.ends_with(".jpg") || low.ends_with(".jpeg")) {
                continue;
            }
            let Some(stem) = Path::new(fname).file_stem().and_then(|s| s.to_str()) else { continue };
            let src_rel = art_base_rel.join(sys_name).join(fname);
            let dst_rel = PathBuf::from(art_kind).join(sys_name).join(format!("{stem}.png"));
            let key = dst_rel.to_string_lossy().to_ascii_lowercase();
            if !seen_dst.insert(key) {
                continue;
            }
            if own_fd.is_some_and(|ofd| rel_file_exists_ci(ofd, &dst_rel)) {
                continue;
            }
            out.push(PlannedArtwork {
                src_root: card_root.to_path_buf(),
                src_root_id: Some(card_root_id),
                src_rel,
                src_dir_id: Some(src_dir_id),
                dst_rel,
                bytes: fe.size,
            });
        }
    }
}

fn normalize_abs_components(path: &Path) -> Option<Vec<&OsStr>> {
    let mut comps = path.components();
    if !matches!(comps.next(), Some(Component::RootDir)) {
        return None;
    }
    let mut normalized: Vec<&OsStr> = Vec::new();
    for comp in comps {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(s) => normalized.push(s),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(normalized)
}

fn canonicalize_or_normalized(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let normalized = normalize_abs_components(path)?;
    let mut norm_path = PathBuf::from("/");
    for comp in normalized {
        norm_path.push(comp);
    }
    if norm_path != path {
        std::fs::canonicalize(&norm_path).ok()
    } else {
        None
    }
}

fn is_shared_system_root_lexical(path: &Path) -> bool {
    let Some(normalized) = normalize_abs_components(path) else {
        return false;
    };
    match normalized.as_slice() {
        [first] => matches!(
            first.to_str(),
            Some("tmp" | "mnt" | "media" | "run" | "var" | "home" | "Users")
        ),
        [first, second] => matches!(
            (first.to_str(), second.to_str()),
            (Some("var"), Some("tmp" | "media"))
                | (Some("dev"), Some("shm"))
                | (Some("run"), Some("media"))
        ),
        _ => false,
    }
}

/// Returns `true` when `path` is a shared system, mount-container, or top-level user directory,
/// after normalizing `.` / `..` segments and resolving symlinks via `canonicalize`.
/// Matches `Path::components()` instead of leading-slash string literals so release binaries never
/// pack adjacent root-path literals into `.rodata` (checked by `scripts/check-binary-paths.sh`).
fn is_shared_system_root(path: &Path) -> bool {
    if is_shared_system_root_lexical(path) {
        return true;
    }
    canonicalize_or_normalized(path)
        .as_deref()
        .is_some_and(is_shared_system_root_lexical)
}

/// Runs a 100% read-only unified migration scan across the ROM root, games card, and any extra
/// roots (such as a second-slot ROCKNIX `STORAGE` card or Android game folders).
/// Returns `roms_root`'s parent card/storage directory only when `roms_root` is a standard ROMs
/// subfolder (such as `/storage/roms`, `<card>/Roms`, `<card>/Games`) and its parent is not a
/// shared system, mount-container, or temporary root. This prevents standalone card roots placed
/// directly under `/tmp` (for example headless tests) from escaping into sibling directories.
fn card_parent_of_roms_root(roms_root: &Path) -> Option<PathBuf> {
    let leaf = roms_root.file_name()?.to_str()?.to_ascii_lowercase();
    if !matches!(leaf.as_str(), "roms" | "rom" | "games") {
        return None;
    }
    let parent = roms_root.parent()?;
    if parent.as_os_str().is_empty()
        || normalize_abs_components(parent).is_some_and(|c| c.is_empty())
    {
        return None;
    }
    let canon_parent = canonicalize_or_normalized(parent);
    if canon_parent
        .as_deref()
        .is_some_and(|p| normalize_abs_components(p).is_some_and(|c| c.is_empty()))
    {
        return None;
    }
    let temp = std::env::temp_dir();
    if parent == temp.as_path()
        || canon_parent.as_deref().is_some_and(|p| {
            p == temp.as_path() || std::fs::canonicalize(&temp).ok().as_deref() == Some(p)
        })
        || is_shared_system_root(parent)
    {
        return None;
    }
    Some(parent.to_path_buf())
}

pub fn scan(ctx: &ScanContext, stop: &AtomicBool) -> MigrationSummary {
    let mut summary = MigrationSummary {
        games_in_place: ctx.games.len(),
        android_save_mode: ctx.android_save_mode,
        ..Default::default()
    };
    let distinct_systems: HashSet<&str> = ctx.games.iter().map(|g| g.system.as_str()).collect();
    summary.systems_in_place = distinct_systems.len();

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    let mut dst_root_paths = crate::library::library_roots(&ctx.roms_root);
    let mut extra_dst_roots: Vec<PathBuf> = Vec::new();
    if let Some(card) = &ctx.card_root {
        if !dst_root_paths.contains(card) {
            dst_root_paths.push(card.clone());
        }
        extra_dst_roots.push(card.clone());
    }
    let known_dst_roots = open_verified_roots(&dst_root_paths);

    // Build all candidate roots to inspect (deduplicated).
    let mut all_roots: Vec<PathBuf> = Vec::new();
    let mut push_root = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !all_roots.contains(&p) {
            all_roots.push(p);
        }
    };
    push_root(ctx.roms_root.clone());
    if let Some(parent) = card_parent_of_roms_root(&ctx.roms_root) {
        push_root(parent);
    }
    if let Some(card) = &ctx.card_root {
        push_root(card.clone());
    }
    for r in &ctx.extra_roots {
        push_root(r.clone());
    }
    if let Some(tf2) = rocknix_tf2_root() {
        push_root(tf2);
    }

    // 1. Read gamelists read-only from ROM dirs + configured locations.
    let mut sources: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_src: HashSet<(String, PathBuf)> = HashSet::new();
    for g in &ctx.games {
        if let Some(dir) = g.path.parent() {
            let key = (g.system.clone(), dir.to_path_buf());
            if seen_src.insert(key.clone()) {
                sources.push(key);
            }
        }
    }
    let gl_index = GamelistIndex::load_read_only(&ctx.gamelist_locations, &sources);

    // 2. Count covers in place (0 bytes copied).
    let (covers_in_place, covers_missing) = count_covers_in_place(
        &known_dst_roots,
        &ctx.data_dir,
        &gl_index,
        &ctx.games,
        stop,
    );
    summary.covers_in_place = covers_in_place;
    summary.covers_missing = covers_missing;

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    // 3. Count battery saves already in place beside ROMs.
    summary.saves_in_place = count_saves_in_place(&known_dst_roots, &ctx.games);

    // 4. Scan separate save folders (Linux only: on Android, battery saves go exclusively into
    // app-private storage + `pocket-ui/` mirror via `android_save_import`, never beside ROMs).
    if !ctx.android_save_mode {
        let mut save_bases: Vec<PathBuf> = Vec::new();
        for r in &all_roots {
            if !save_bases.contains(r) {
                save_bases.push(r.clone());
            }
            let roms_sub = r.join("roms");
            if roms_sub.is_dir() && !save_bases.contains(&roms_sub) {
                save_bases.push(roms_sub);
            }
        }
        summary.saves_to_import = card_save_import::scan_in_with_dst_roots(
            &save_bases,
            &extra_dst_roots,
            &ctx.roms_root,
            &ctx.games,
        );
    }

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    // 5. Collect favourites, ratings & play log from gamelist.xml + neutral text lists.
    let mut seen_favs = ctx.existing_favorites.clone();
    let mut seen_ratings = ctx.existing_ratings.clone();
    let mut seen_recents = ctx.existing_recents.clone();
    let game_index = GameIndex::build(&ctx.roms_root, &ctx.games);

    let shelf_pairs: Vec<(&str, &Path)> = ctx
        .games
        .iter()
        .map(|g| (g.system.as_str(), g.path.as_path()))
        .collect();
    for (sys, p) in gl_index.favorites(shelf_pairs.iter().copied()) {
        if seen_favs.insert(p.to_path_buf()) {
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Game")
                .to_string();
            summary.favorites_to_add.push(ImportedFavorite {
                system: sys.to_string(),
                name,
                path: p.to_path_buf(),
            });
        }
    }
    for (p, stars) in gl_index.ratings(shelf_pairs.iter().copied()) {
        if stars > 0 && seen_ratings.get(p).copied().unwrap_or(0) == 0 {
            seen_ratings.insert(p.to_path_buf(), stars);
            summary.ratings_to_add.push(ImportedRating {
                path: p.to_path_buf(),
                stars,
            });
        }
    }
    for g in &ctx.games {
        if let Some(entry) = gl_index.get(&g.system, &g.path) {
            if entry.last_played > 0 && seen_recents.get(&g.path).copied().unwrap_or(0) == 0 {
                seen_recents.insert(g.path.clone(), entry.last_played);
                let name = if !entry.name.is_empty() {
                    entry.name.clone()
                } else {
                    g.path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Game")
                        .to_string()
                };
                summary.play_log_to_add.push(ImportedPlayLog {
                    system: g.system.clone(),
                    name,
                    path: g.path.clone(),
                    last_played: entry.last_played,
                    play_secs: 0,
                });
            }
        }
    }

    scan_neutral_favourite_lists(
        &all_roots,
        &ctx.games,
        &game_index,
        &mut seen_favs,
        &mut summary.favorites_to_add,
    );

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    // 6. Detect an existing pocket-ui card (e.g. ROCKNIX STORAGE card in slot 2).
    if let Some((mut card, library, history)) = detect_pocket_ui_card(
        &all_roots,
        &known_dst_roots,
        &ctx.data_dir,
        &ctx.games,
        &game_index,
        ctx.android_save_mode,
        &mut seen_favs,
        &mut seen_ratings,
        &mut seen_recents,
        &mut summary.favorites_to_add,
        &mut summary.ratings_to_add,
        &mut summary.play_log_to_add,
        stop,
    ) {
        // Reconcile separate-saves plan and card-ROM-saves plan per target game before preview
        // and apply so a lone separate SRAM can never shadow or block a complete SRAM+RTC pair.
        if !ctx.android_save_mode {
            reconcile_save_plans(&mut summary.saves_to_import, &mut card);
        }
        // Count how many planned saves came from this existing pocket-ui card (both separate saves/ and roms/<sys>/).
        let extra_from_saves_dir = summary
            .saves_to_import
            .to_copy
            .iter()
            .filter(|c| c.src.starts_with(&card.card_root))
            .count();
        card.saves_count = card.saves.len() + extra_from_saves_dir;
        if card.favorites_count > 0
            || card.play_log_count > 0
            || !card.settings_files.is_empty()
            || !card.artwork.is_empty()
            || !card.saves.is_empty()
            || !library.is_empty()
            || !history.is_empty()
            || extra_from_saves_dir > 0
        {
            summary.pocket_ui_card = Some(card);
        }
        summary.library_to_add = library;
        summary.play_history = Arc::new(history);
    }

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    // 7. Missing BIOS files.
    summary.bios_to_import = scan_missing_bios(&all_roots, &ctx.bios_dir, stop);

    if stop.load(Ordering::Relaxed) {
        return summary;
    }

    // 8. Incompatible legacy save states (100% read-only count, never touched).
    summary.legacy_states = scan_legacy_states(&all_roots, stop);

    summary
}

/// Applies the selected non-destructive migration actions, never modifying or deleting originals.
/// Writes a durable receipt under `<data_dir>/card-imports/migration-<ts>.json`.
pub fn apply(
    summary: &MigrationSummary,
    sel: &MigrationSelection,
    data_dir: &Path,
    bios_dir: &Path,
    mut progress: impl FnMut(usize, usize),
    stop: &AtomicBool,
) -> MigrationReport {
    let mut report = MigrationReport {
        legacy_states_untouched: summary.legacy_states.count,
        ..Default::default()
    };
    let total = summary.selected_work_units(sel);
    let mut done = 0usize;
    progress(done, total);
    let skip_linux_saves = summary.android_save_mode || crate::device::android_profile();

    // Defense in depth: if a caller constructed or combined both save plans without reconciling,
    // reconcile per target game before writing a single byte.
    let mut reconciled_sep: Option<ScanResult> = None;
    let mut reconciled_card: Option<PocketUiCardFound> = None;
    if sel.saves && !skip_linux_saves {
        if let Some(card) = &summary.pocket_ui_card {
            if plans_overlap(&summary.saves_to_import, card) {
                let mut sep_clone = summary.saves_to_import.clone();
                let mut card_clone = card.clone();
                reconcile_save_plans(&mut sep_clone, &mut card_clone);
                reconciled_sep = Some(sep_clone);
                reconciled_card = Some(card_clone);
            }
        }
    }
    let sep_plan: &ScanResult = reconciled_sep.as_ref().unwrap_or(&summary.saves_to_import);
    let card_plan: Option<&PocketUiCardFound> = reconciled_card
        .as_ref()
        .or(summary.pocket_ui_card.as_ref());

    // 1. Battery saves from separate folders (Linux only; Android uses `android_save_import` exclusively).
    if sel.saves && !skip_linux_saves && !sep_plan.to_copy.is_empty() && !stop.load(Ordering::Relaxed) {
        let save_rep = card_save_import::apply(sep_plan);
        report.saves_copied = save_rep.copied;
        report.saves_kept = save_rep.already_present;
        report.saves_failed = save_rep.failed;
        done = (done + sep_plan.to_copy.len()).min(total);
        progress(done, total);
    }

    // 2. Missing BIOS files (verified, RENAME_NOREPLACE, root-anchored O_NOFOLLOW).
    if sel.bios && !summary.bios_to_import.is_empty() {
        let _ = std::fs::create_dir_all(bios_dir);
        if let Ok(dst_root_fd) = DirFd::open_root_allow_mount(bios_dir) {
            for b in &summary.bios_to_import {
                if stop.load(Ordering::Relaxed) {
                    report.stopped = true;
                    break;
                }
                let ok = copy_planned_file(
                    &b.src_root,
                    b.src_root_id,
                    &b.src_rel,
                    b.src_dir_id,
                    b.bytes,
                    &dst_root_fd,
                    &b.dst_rel,
                    true,
                    false,
                );
                match ok {
                    Ok(true) => report.bios_copied += 1,
                    Ok(false) => {}
                    Err(_) => report.bios_failed += 1,
                }
                done = (done + 1).min(total);
                progress(done, total);
            }
        }
    }

    // 3. Existing pocket-ui card saves (Linux only, grouped per game with journaled SRAM+RTC pairs and
    // root-anchored O_NOFOLLOW + identity verification), artwork and allowlisted settings.
    if let Some(card) = card_plan {
        if sel.saves && !skip_linux_saves && !card.save_units.is_empty() && !report.stopped {
            for unit in &card.save_units {
                if stop.load(Ordering::Relaxed) {
                    report.stopped = true;
                    break;
                }
                match unit {
                    PlannedCardSaveUnit::Single {
                        save,
                        stem,
                        dst_root,
                        dst_root_id,
                        dst_dir_rel,
                        dst_dir_id,
                        dst_existing_ancestor,
                        siblings,
                    } => {
                        let outcome = (|| -> io::Result<FileCopyOutcome> {
                            let src_parent_rel = save.src_rel.parent().unwrap_or_else(|| Path::new(""));
                            let src_fname = save.src_rel.file_name().ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidInput, "missing source filename")
                            })?;
                            let src_dir_fd = open_verified_subdir(
                                &save.src_root,
                                save.src_root_id,
                                src_parent_rel,
                                save.src_dir_id,
                            )?;
                            let (dst_dir_fd, created) = open_or_ensure_verified_dst(
                                dst_root,
                                *dst_root_id,
                                dst_dir_rel,
                                *dst_dir_id,
                                dst_existing_ancestor.as_ref(),
                            )?;
                            if dir_id(&dst_dir_fd)? == save.src_dir_id {
                                return Ok(FileCopyOutcome::Same);
                            }
                            // Journal recovery runs only during confirmed apply, never during scan.
                            let _ = recover_pair_journal_in_dir(&dst_dir_fd, stem);
                            Ok(copy_single_file_in_dir(
                                &src_dir_fd,
                                Path::new(src_fname),
                                save.bytes,
                                &dst_dir_fd,
                                &created,
                                OsStr::new(&save.dst_name),
                                ".pocket-migrate",
                                true,
                                siblings,
                            ))
                        })();
                        match outcome {
                            Ok(FileCopyOutcome::Copied(p)) if p.durable => report.saves_copied += 1,
                            Ok(FileCopyOutcome::Copied(_)) => report.saves_failed += 1,
                            Ok(FileCopyOutcome::Same | FileCopyOutcome::Kept) => report.saves_kept += 1,
                            Ok(FileCopyOutcome::Failed(_)) | Err(_) => report.saves_failed += 1,
                        }
                        done = (done + 1).min(total);
                        progress(done, total);
                    }
                    PlannedCardSaveUnit::Pair {
                        sram,
                        rtc,
                        stem,
                        dst_root,
                        dst_root_id,
                        dst_dir_rel,
                        dst_dir_id,
                        dst_existing_ancestor,
                        siblings,
                    } => {
                        let outcome = (|| -> io::Result<PairCopyOutcome> {
                            let sram_parent_rel = sram.src_rel.parent().unwrap_or_else(|| Path::new(""));
                            let sram_fname = sram.src_rel.file_name().ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidInput, "missing SRAM filename")
                            })?;
                            let rtc_parent_rel = rtc.src_rel.parent().unwrap_or_else(|| Path::new(""));
                            let rtc_fname = rtc.src_rel.file_name().ok_or_else(|| {
                                io::Error::new(io::ErrorKind::InvalidInput, "missing RTC filename")
                            })?;
                            let sram_dir_fd = open_verified_subdir(
                                &sram.src_root,
                                sram.src_root_id,
                                sram_parent_rel,
                                sram.src_dir_id,
                            )?;
                            let rtc_dir_fd = open_verified_subdir(
                                &rtc.src_root,
                                rtc.src_root_id,
                                rtc_parent_rel,
                                rtc.src_dir_id,
                            )?;
                            let (dst_dir_fd, created) = open_or_ensure_verified_dst(
                                dst_root,
                                *dst_root_id,
                                dst_dir_rel,
                                *dst_dir_id,
                                dst_existing_ancestor.as_ref(),
                            )?;
                            let actual_dst_id = dir_id(&dst_dir_fd)?;
                            if actual_dst_id == sram.src_dir_id || actual_dst_id == rtc.src_dir_id {
                                return Ok(PairCopyOutcome::Same);
                            }
                            Ok(copy_save_pair_in_dir(
                                &sram_dir_fd,
                                Path::new(sram_fname),
                                sram.bytes,
                                &rtc_dir_fd,
                                Path::new(rtc_fname),
                                rtc.bytes,
                                &dst_dir_fd,
                                &created,
                                OsStr::new(&sram.dst_name),
                                OsStr::new(&rtc.dst_name),
                                stem,
                                siblings,
                                ".pocket-migrate",
                            ))
                        })();
                        match outcome {
                            Ok(PairCopyOutcome::Copied { sram, rtc }) if sram.durable && rtc.durable => {
                                report.saves_copied += 2;
                            }
                            Ok(PairCopyOutcome::Copied { .. }) => report.saves_failed += 2,
                            Ok(PairCopyOutcome::Same | PairCopyOutcome::Kept) => report.saves_kept += 2,
                            Ok(PairCopyOutcome::Failed(_)) | Err(_) => report.saves_failed += 2,
                        }
                        done = (done + 2).min(total);
                        progress(done, total);
                    }
                }
            }
        }
        let _ = std::fs::create_dir_all(data_dir);
        if let Ok(dst_root_fd) = DirFd::open_root_allow_mount(data_dir) {
            if sel.pocket_ui_artwork {
                for art in &card.artwork {
                    if stop.load(Ordering::Relaxed) {
                        report.stopped = true;
                        break;
                    }
                    let convert_jpeg = sd_import::is_jpeg_path(&art.src_rel);
                    match copy_planned_file(
                        &art.src_root,
                        art.src_root_id,
                        &art.src_rel,
                        art.src_dir_id,
                        art.bytes,
                        &dst_root_fd,
                        &art.dst_rel,
                        false,
                        convert_jpeg,
                    ) {
                        Ok(true) => report.artwork_copied += 1,
                        Ok(false) => {}
                        Err(_) => report.artwork_failed += 1,
                    }
                    done = (done + 1).min(total);
                    progress(done, total);
                }
            }
            if sel.pocket_ui_settings && !report.stopped {
                if !card.settings_entries.is_empty() {
                    for entry in &card.settings_entries {
                        if stop.load(Ordering::Relaxed) {
                            report.stopped = true;
                            break;
                        }
                        if entry.bytes > 0
                            && copy_planned_file(
                                &entry.src_root,
                                Some(entry.src_root_id),
                                &entry.src_rel,
                                Some(entry.src_dir_id),
                                entry.bytes,
                                &dst_root_fd,
                                &entry.dst_rel,
                                true,
                                false,
                            )
                            .unwrap_or(false)
                        {
                            report.settings_copied += 1;
                        }
                        done = (done + 1).min(total);
                        progress(done, total);
                    }
                } else {
                    for rel in &card.settings_files {
                        if stop.load(Ordering::Relaxed) {
                            report.stopped = true;
                            break;
                        }
                        let src_rel = card.data_rel.join(rel);
                        let bytes = open_verified_subdir(
                            &card.card_root,
                            card.card_root_id,
                            &card.data_rel,
                            card.data_dir_id,
                        )
                        .ok()
                        .and_then(|fd| fd.open_rel_file_read(rel).ok())
                        .map(|(_, id)| id.size)
                        .unwrap_or(0);
                        if bytes > 0
                            && copy_planned_file(
                                &card.card_root,
                                Some(card.card_root_id),
                                &src_rel,
                                Some(card.data_dir_id),
                                bytes,
                                &dst_root_fd,
                                rel,
                                true,
                                false,
                            )
                            .unwrap_or(false)
                        {
                            report.settings_copied += 1;
                        }
                        done = (done + 1).min(total);
                        progress(done, total);
                    }
                }
            }
        }
    }

    // 4. Additive favourites, ratings, and play log (written to data_dir JSON files if present).
    if sel.favorites_and_ratings && !stop.load(Ordering::Relaxed) {
        if !summary.favorites_to_add.is_empty() {
            let mut favs = crate::favorites::Favorites::load(data_dir);
            let mut added = 0usize;
            for f in &summary.favorites_to_add {
                if favs.set(&f.system, &f.name, &f.path, true) {
                    added += 1;
                }
            }
            if added > 0 && favs.save_now().is_ok() {
                report.favorites_added = added;
            }
            done = (done + summary.favorites_to_add.len()).min(total);
            progress(done, total);
        }
        if !summary.ratings_to_add.is_empty() {
            let mut meta = crate::library_meta::LibraryMeta::load(data_dir);
            let pairs: Vec<(PathBuf, u8)> = summary
                .ratings_to_add
                .iter()
                .map(|r| (r.path.clone(), r.stars))
                .collect();
            if let Ok(given) = meta.set_ratings_if_none(&pairs) {
                report.ratings_added = given;
            }
            done = (done + summary.ratings_to_add.len()).min(total);
            progress(done, total);
        }
        if !summary.library_to_add.is_empty() {
            let mut meta = LibraryMeta::load(data_dir);
            let added = meta.add_foreign(&summary.library_to_add);
            if added > 0 && meta.save_now().is_ok() {
                report.library_added = added;
            }
            done = (done + summary.library_to_add.len()).min(total);
            progress(done, total);
        }
    }

    if sel.pocket_ui_play_log && !summary.play_log_to_add.is_empty() && !stop.load(Ordering::Relaxed) {
        let mut recents = crate::recents::Recents::load(data_dir);
        let before = recents.list.len();
        let mut touched = 0usize;
        for entry in &summary.play_log_to_add {
            if !recents.list.iter().any(|r| r.path == entry.path) {
                recents.take_over(
                    &entry.system,
                    &entry.name,
                    &entry.path,
                    entry.last_played,
                    entry.play_secs,
                );
                touched += 1;
            }
        }
        if touched > 0 || recents.list.len() != before {
            recents.save();
            report.play_log_added = touched;
        }
        done = (done + summary.play_log_to_add.len()).min(total);
        progress(done, total);
    }

    if sel.pocket_ui_play_log && !summary.play_history.is_empty() && !stop.load(Ordering::Relaxed) {
        match play_log::merge_into(data_dir, (*summary.play_history).clone()) {
            Ok(added) => report.history_added = added,
            Err(e) => {
                eprintln!("migration: the play log could not be added: {e}");
                report.history_failed = true;
            }
        }
        done = (done + 1).min(total);
        progress(done, total);
    }

    if stop.load(Ordering::Relaxed) {
        report.stopped = true;
    }

    report.receipt_path = write_receipt(data_dir, &report);
    report
}

#[cfg(test)]
thread_local! {
    static AFTER_SETTINGS_VALIDATE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[allow(clippy::too_many_arguments)]
fn copy_planned_file(
    src_root: &Path,
    src_root_id: Option<DirId>,
    src_rel: &Path,
    src_dir_id: Option<DirId>,
    expected_bytes: u64,
    dst_root_fd: &DirFd,
    dst_rel: &Path,
    verified: bool,
    convert_jpeg: bool,
) -> io::Result<bool> {
    let src_parent_rel = src_rel.parent().unwrap_or_else(|| Path::new(""));
    let src_fname = src_rel
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing source filename"))?;
    let src_dir_fd = match (src_root_id, src_dir_id) {
        (Some(rid), Some(did)) => open_verified_subdir(src_root, rid, src_parent_rel, did)?,
        (Some(rid), None) => {
            let root_fd = open_verified_root(src_root, rid)?;
            if src_parent_rel.as_os_str().is_empty() {
                root_fd
            } else {
                root_fd.open_rel_dir(src_parent_rel)?
            }
        }
        (None, _) => {
            let root_fd = DirFd::open_root_allow_mount(src_root)?;
            if src_parent_rel.as_os_str().is_empty() {
                root_fd
            } else {
                root_fd.open_rel_dir(src_parent_rel)?
            }
        }
    };
    let dst_rel_str = dst_rel.to_string_lossy();
    let validated_settings_bytes = if dst_rel_str.starts_with("game-settings/")
        || dst_rel_str.starts_with("core-options/")
    {
        let bytes = src_dir_fd.read_file_bounded(src_fname, MAX_LIST_BYTES)?;
        if validate_settings_subdir_bytes(&dst_rel_str, &bytes).is_err() {
            return Ok(false);
        }
        if bytes.len() as u64 != expected_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source file length changed",
            ));
        }
        #[cfg(test)]
        if let Some(hook) = AFTER_SETTINGS_VALIDATE.with(|h| h.borrow_mut().take()) {
            hook();
        }
        Some(bytes)
    } else if migration_data::is_cleaned(&dst_rel_str) || dst_rel_str.eq_ignore_ascii_case(store::FILE) {
        let bytes = src_dir_fd.read_file_bounded(src_fname, MAX_LIST_BYTES)?;
        if bytes.len() as u64 != expected_bytes {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "source file length changed"));
        }
        // Only what pocket-ui knows is written: a file from the card may hold anything beside it.
        match clean_top_level(&dst_rel_str, &bytes) {
            Some(cleaned) => Some(cleaned),
            None => return Ok(false),
        }
    } else {
        None
    };
    let parent_rel = dst_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = dst_rel
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing destination filename"))?;
    let sub_holder: Option<(DirFd, Vec<DirFd>)> = if parent_rel.as_os_str().is_empty() {
        None
    } else {
        Some(dst_root_fd.ensure_rel_dir(parent_rel)?)
    };
    let (dst_dir, created): (&DirFd, &[DirFd]) = match &sub_holder {
        Some((d, c)) => (d, c.as_slice()),
        None => (dst_root_fd, &[]),
    };
    if let Some(bytes) = validated_settings_bytes {
        return dst_dir.write_atomic_checked(fname, &bytes, 0o644, true, verified, created);
    }
    let outcome = if convert_jpeg {
        sd_import::copy_jpeg_cover_as_png_in_dir(
            &src_dir_fd,
            Path::new(src_fname),
            expected_bytes,
            dst_dir,
            created,
            fname,
            ".pocket-migrate",
        )
    } else {
        copy_single_file_in_dir(
            &src_dir_fd,
            Path::new(src_fname),
            expected_bytes,
            dst_dir,
            created,
            fname,
            ".pocket-migrate",
            verified,
            &[],
        )
    };
    match outcome {
        FileCopyOutcome::Copied(_) => Ok(true),
        FileCopyOutcome::Same | FileCopyOutcome::Kept => Ok(false),
        FileCopyOutcome::Failed(e) => Err(e),
    }
}

fn write_receipt(data_dir: &Path, report: &MigrationReport) -> Option<PathBuf> {
    let _ = std::fs::create_dir_all(data_dir);
    let data_fd = DirFd::open_root_allow_mount(data_dir).ok()?;
    let (dir, _) = data_fd.ensure_rel_dir(Path::new("card-imports")).ok()?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let fname = format!("migration-{ts}.json");
    let body = serde_json::json!({
        "what": "pocket-ui library migration",
        "version": 1,
        "at": ts,
        "saves_copied": report.saves_copied,
        "saves_kept": report.saves_kept,
        "saves_failed": report.saves_failed,
        "favorites_added": report.favorites_added,
        "ratings_added": report.ratings_added,
        "play_log_added": report.play_log_added,
        "library_added": report.library_added,
        "history_added": report.history_added,
        "bios_copied": report.bios_copied,
        "artwork_copied": report.artwork_copied,
        "settings_copied": report.settings_copied,
        "legacy_states_untouched": report.legacy_states_untouched,
        "stopped": report.stopped,
    });
    let bytes = serde_json::to_vec_pretty(&body).ok()?;
    let (tmp, mut f, _) = dir.create_temp_file(".pocket-migration-receipt", 0o644).ok()?;
    let ok = (|| -> io::Result<()> {
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        dir.rename_replace_within(OsStr::new(&tmp), OsStr::new(&fname))?;
        Ok(())
    })();
    if ok.is_err() {
        let _ = dir.unlink_file(OsStr::new(&tmp));
        return None;
    }
    Some(data_dir.join("card-imports").join(fname))
}

// ---- Permanent Public Copy Guard -----------------------------------------------------------------------------

/// Forbidden foreign frontend/CFW tokens that must never appear in visible migration/gamelist UI copy.
const FORBIDDEN_FRONTENDS: &[&str] = &[
    "emulationstation",
    "es-de",
    "nextui",
    "minui",
    "daijish",
    "knulli",
    "batocera",
    "muos",
    "garlicos",
    "jelos",
    "amberelec",
    "spruceos",
    "launchbox",
    "retrodeck",
    "pegasusfrontend",
    "arkos",
];

/// Validates visible public UI strings against pocket-ui's public copy rules:
/// 1. Zero foreign frontend or CFW names.
/// 2. `ScreenScraper` is never abbreviated to two capital S letters.
/// 3. Zero em/en dashes (`—`, `–`) in UI prose (numeric ranges like `1–5` allowed).
/// 4. Never mentions unsupported console names (`nintendo switch`).
pub fn public_copy_violations(samples: &[(&str, &str)]) -> Vec<String> {
    let mut hits = Vec::new();
    for (label, text) in samples {
        let lower = text.to_ascii_lowercase();
        let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
        for &word in FORBIDDEN_FRONTENDS {
            let matched = if matches!(word, "garlicos" | "pegasusfrontend") {
                compact.contains(word)
            } else {
                contains_word_token(&lower, word)
            };
            if matched {
                hits.push(format!("{label}: forbidden foreign frontend/CFW name '{word}' in {text:?}"));
            }
        }
        if contains_standalone_ss(text) {
            hits.push(format!("{label}: abbreviated ScreenScraper in {text:?}"));
        }
        if contains_forbidden_dash(text) {
            hits.push(format!("{label}: em/en dash in public copy {text:?}"));
        }
        if compact.contains("nintendoswitch") {
            hits.push(format!("{label}: forbidden console reference in {text:?}"));
        }
    }
    hits
}

fn contains_word_token(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let before = haystack[..abs].chars().next_back();
        let after = haystack[abs + needle.len()..].chars().next();
        let boundary_before = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let boundary_after = after.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if boundary_before && boundary_after {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn contains_standalone_ss(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'S' && bytes[i + 1] == b'S' {
            let before = i.checked_sub(1).and_then(|j| text[..=j].chars().next_back());
            let after = text[i + 2..].chars().next();
            let ok_before = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-' || c == ':'));
            let ok_after = after.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-' || c == ':'));
            if ok_before && ok_after {
                return true;
            }
        }
    }
    false
}

fn contains_forbidden_dash(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if ch == '—' {
            return true;
        }
        if ch == '–' {
            let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
            let next_digit = i + 1 < chars.len() && chars[i + 1].is_ascii_digit();
            if !(prev_digit && next_digit) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_line_of_what_is_in_place_counts_one_as_one_in_every_language() {
        let line = |games, systems, covers| {
            super::MigrationSummary { games_in_place: games, systems_in_place: systems, covers_in_place: covers, ..Default::default() }.in_place_line()
        };
        assert_eq!(line(12, 3, 0), "12 games across 3 systems ready in place.");
        assert_eq!(line(12, 3, 1), "12 games across 3 systems, 1 cover ready in place.");
        assert_eq!(line(12, 3, 2), "12 games across 3 systems, 2 covers ready in place.");
        assert_eq!(line(1, 1, 0), "1 game across 1 system ready in place.");
        assert_eq!(line(1, 1, 1), "1 game across 1 system, 1 cover ready in place.");
        assert_eq!(line(12, 1, 0), "12 games across 1 system ready in place.");
        assert_eq!(line(12, 1, 1), "12 games across 1 system, 1 cover ready in place.");
        assert_eq!(line(12, 1, 2), "12 games across 1 system, 2 covers ready in place.");
        {
            let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::De);
            assert_eq!(crate::i18n::tr(&line(1, 1, 0)), "1 Spiel in 1 System direkt bereit.");
        }
        for lang in crate::i18n::Lang::ALL.into_iter().filter(|l| *l != crate::i18n::Lang::En) {
            let _lang = crate::i18n::for_this_thread(lang);
            for (games, systems, covers) in [(12, 3, 0), (12, 3, 1), (12, 3, 2), (1, 1, 0), (1, 1, 1), (12, 1, 0), (12, 1, 1), (12, 1, 2)] {
                let english = line(games, systems, covers);
                let said = crate::i18n::tr(&english);
                assert_ne!(said, english, "{lang:?}: translated");
                assert!(said.contains(&games.to_string()) && said.contains(&systems.to_string()) && !said.contains('{'), "{lang:?}: {said}");
                assert!(covers == 0 || said.contains(&covers.to_string()), "{lang:?}: {said}");
            }
        }
    }

    /// Settings and pictures of a game are named after it: Don*key* Kong, Pro*log*ue and *Pass*word Quest are games.
    #[test]
    fn a_games_name_is_no_secret_and_a_secrets_name_no_game() {
        for name in [
            "Donkey Kong Country (USA)", "Donkey Kong 64", "Monkey Island", "Password Quest", "Prologue", "Mickey Mania", "Key of Heaven",
            "Keyboardmania", "Secret of Mana (USA)", "The Secret of Monkey Island", "Token Tales", "Compass", "pass", "Trespasser",
            "Sacred 2", "Logical", "Blog", "Backup Hero", "Session 9", "Cookie's Bustle", "Webby", "Hydlide", "妖怪ウォッチ",
        ] {
            for sys in ["snes", "scummvm", "gba", "arcade", "psp"] {
                assert!(super::is_allowed_settings_subdir_rel(&format!("game-settings/{sys}/{name}.json")), "{sys}/{name}");
                assert!(super::is_allowed_frames_rel(&format!("frames/{sys}/{name}.png")), "{sys}/{name}");
            }
        }
        for name in [
            "wifi", "screenscraper", "retroachievements", "romm", "web", "sessions", "session", "token", "api_token", "api_key", "API-Key", "ssh_key",
            "wifi_pass", "secrets", "client_secret", "credentials", "password", "auth", "cookies", "id_rsa", "id_ed25519", "cache", "backup", "log",
        ] {
            assert!(!super::is_allowed_settings_subdir_rel(&format!("game-settings/snes/{name}.json")), "{name}");
            assert!(!super::is_allowed_settings_subdir_rel(&format!("game-settings/{name}.json")), "{name}");
            assert!(!super::is_allowed_settings_subdir_rel(&format!("core-options/{name}.json")), "{name}");
            assert!(!super::is_allowed_settings_subdir_rel(&format!("{name}.json")), "{name}");
            assert!(!super::is_allowed_frames_rel(&format!("frames/snes/{name}.png")), "{name}");
        }
        for rel in ["game-settings/snes/x.key", "game-settings/snes/x.p12", "game-settings/snes/x.pem", "game-settings/backup/Donkey Kong.json", "frames/snes/api_keys.json"] {
            assert!(!super::is_allowed_settings_subdir_rel(rel) && !super::is_allowed_frames_rel(rel), "{rel}");
        }
    }

    use super::*;
    use std::fs;

    #[test]
    fn slot2_apply_writes_validated_settings_bytes_without_reopening_source() {
        struct ClearHook;
        impl Drop for ClearHook {
            fn drop(&mut self) {
                AFTER_SETTINGS_VALIDATE.with(|h| *h.borrow_mut() = None);
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let card = tmp.path().join("card");
        let acc_data = card.join(".acc090/data");
        fs::create_dir_all(acc_data.join("game-settings")).unwrap();
        fs::create_dir_all(acc_data.join("core-options")).unwrap();

        let valid_gs = br#"{"scaling":"native"}"#;
        let swapped_gs = br#"{"secret":"1234567"}"#;
        assert_eq!(valid_gs.len(), swapped_gs.len());

        let valid_co = br#"{"core":"mgba","rom":"/roms/gba/A.gba","options":[]}"#;
        let swapped_co = br#"{"bearer":"SUPER-SECRET-TOKEN-DO-NOT-COPY-01234567"}"#;
        assert_eq!(valid_co.len(), swapped_co.len());

        let gs_src = acc_data.join("game-settings/gba.json");
        let co_src = acc_data.join("core-options/gba.json");
        fs::write(&gs_src, valid_gs).unwrap();
        fs::write(&co_src, valid_co).unwrap();

        let dst_roms = tmp.path().join("new/roms");
        let dst_data = tmp.path().join("new/data");
        let dst_bios = dst_roms.join("bios");
        fs::create_dir_all(dst_roms.join("gba")).unwrap();
        fs::create_dir_all(&dst_data).unwrap();
        fs::create_dir_all(&dst_bios).unwrap();
        let gba_rom = dst_roms.join("gba/A.gba");
        fs::write(&gba_rom, b"rom").unwrap();

        let mut ctx = ScanContext::new(
            dst_roms,
            None,
            dst_data.clone(),
            dst_bios.clone(),
            vec![ShelfGame { system: "gba".into(), path: gba_rom }],
        );
        ctx.extra_roots.push(card);

        let stop = AtomicBool::new(false);
        let summary = scan(&ctx, &stop);
        let found = summary.pocket_ui_card.as_ref().expect("slot-2 card detected");
        assert_eq!(found.settings_entries.len(), 2);

        // Swap the source file to an equal-length secret payload immediately after validation.
        // Because apply writes the already-validated buffer directly without reopening the source,
        // the swapped payload must never reach the destination.
        let gs_src_for_hook = gs_src.clone();
        let co_src_for_hook = co_src.clone();
        let _clear = ClearHook;
        AFTER_SETTINGS_VALIDATE.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                fs::write(&gs_src_for_hook, swapped_gs).unwrap();
                fs::write(&co_src_for_hook, swapped_co).unwrap();
            }));
        });

        let rep = apply(
            &summary,
            &MigrationSelection::default(),
            &dst_data,
            &dst_bios,
            |_, _| {},
            &stop,
        );

        // The first validated file (core-options/gba.json or game-settings/gba.json, sorted) had
        // its source swapped right after validation; it must still copy its validated bytes cleanly,
        // and the second file (already swapped before reading) must be rejected by validation.
        assert_eq!(rep.settings_copied, 1);
        let copied_gs = dst_data.join("game-settings/gba.json");
        let copied_co = dst_data.join("core-options/gba.json");
        assert!(copied_gs.is_file() ^ copied_co.is_file());
        if copied_co.is_file() {
            assert_eq!(fs::read(&copied_co).unwrap(), valid_co);
            assert!(!copied_gs.exists());
        } else {
            assert_eq!(fs::read(&copied_gs).unwrap(), valid_gs);
            assert!(!copied_co.exists());
        }

        // Direct test of the second file as well: restore valid bytes, trigger swap right after
        // validation on `game-settings/gba.json`, and verify exact validated bytes land on disk
        // and existing destination files are never overwritten (`RENAME_NOREPLACE`).
        fs::write(&gs_src, valid_gs).unwrap();
        let dst_data_2 = tmp.path().join("new/data-2");
        fs::create_dir_all(&dst_data_2).unwrap();
        let gs_src_for_hook2 = gs_src.clone();
        AFTER_SETTINGS_VALIDATE.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                fs::write(&gs_src_for_hook2, swapped_gs).unwrap();
            }));
        });
        let dst_root_fd = DirFd::open_root_allow_mount(&dst_data_2).unwrap();
        let gs_entry = found
            .settings_entries
            .iter()
            .find(|e| e.dst_rel == Path::new("game-settings/gba.json"))
            .expect("game-settings/gba.json planned");
        let copied = copy_planned_file(
            &gs_entry.src_root,
            Some(gs_entry.src_root_id),
            &gs_entry.src_rel,
            Some(gs_entry.src_dir_id),
            gs_entry.bytes,
            &dst_root_fd,
            &gs_entry.dst_rel,
            true,
            false,
        )
        .unwrap();
        assert!(copied);
        assert_eq!(fs::read(&gs_src).unwrap(), swapped_gs);
        assert_eq!(fs::read(dst_data_2.join("game-settings/gba.json")).unwrap(), valid_gs);

        // Existing destination must never be overwritten.
        fs::write(&gs_src, valid_gs).unwrap();
        fs::write(dst_data_2.join("game-settings/gba.json"), br#"{"scaling":"aspect"}"#).unwrap();
        let copied_again = copy_planned_file(
            &gs_entry.src_root,
            Some(gs_entry.src_root_id),
            &gs_entry.src_rel,
            Some(gs_entry.src_dir_id),
            gs_entry.bytes,
            &dst_root_fd,
            &gs_entry.dst_rel,
            true,
            false,
        )
        .unwrap();
        assert!(!copied_again);
        assert_eq!(
            fs::read(dst_data_2.join("game-settings/gba.json")).unwrap(),
            br#"{"scaling":"aspect"}"#
        );
    }

    #[test]
    fn scan_never_escapes_temp_root_into_sibling_directories() {
        let empty_card = tempfile::tempdir().unwrap();
        let sibling = tempfile::tempdir().unwrap();
        fs::create_dir_all(sibling.path().join("states")).unwrap();
        fs::write(sibling.path().join("states/OtherGame.state"), b"STATE").unwrap();
        fs::create_dir_all(empty_card.path().join("gb")).unwrap();
        let data_dir = empty_card.path().join("data");
        let bios_dir = empty_card.path().join("bios");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&bios_dir).unwrap();

        assert_eq!(card_parent_of_roms_root(empty_card.path()), None);
        assert_eq!(
            card_parent_of_roms_root(&empty_card.path().join("roms")),
            Some(empty_card.path().to_path_buf())
        );

        let ctx = ScanContext::new(
            empty_card.path().to_path_buf(),
            None,
            data_dir,
            bios_dir,
            Vec::new(),
        );
        let stop = AtomicBool::new(false);
        let summary = scan(&ctx, &stop);
        assert_eq!(
            summary.legacy_states.count, 0,
            "empty card rooted directly under temp_dir must never scan sibling temp dirs"
        );
        assert!(
            !summary.has_migration_items(),
            "empty card must have zero migration items so first-start skips Step::Migrate"
        );
    }

    #[test]
    fn card_parent_blocks_shared_system_roots_and_preserves_subpaths() {
        let abs = |parts: &[&str]| -> PathBuf {
            let mut p = PathBuf::from("/");
            for part in parts {
                p.push(part);
            }
            p
        };

        let blocked: &[&[&str]] = &[
            &["tmp"],
            &["var", "tmp"],
            &["dev", "shm"],
            &["mnt"],
            &["media"],
            &["run"],
            &["run", "media"],
            &["var"],
            &["var", "media"],
            &["home"],
            &["Users"],
        ];
        for parts in blocked {
            let root = abs(parts);
            let with_slash = PathBuf::from(format!("{}/", root.display()));
            assert!(is_shared_system_root(&root), "expected blocked: {}", root.display());
            assert!(
                is_shared_system_root(&with_slash),
                "expected blocked with trailing slash: {}",
                with_slash.display()
            );
            assert_eq!(card_parent_of_roms_root(&root.join("roms")), None);
            assert_eq!(
                card_parent_of_roms_root(Path::new(&format!("{}/roms/", root.display()))),
                None
            );
            assert_eq!(
                card_parent_of_roms_root(Path::new(&format!("{}//roms", root.display()))),
                None
            );
            assert_eq!(
                card_parent_of_roms_root(Path::new(&format!("{}/./Roms", root.display()))),
                None
            );
        }

        // User subpaths and mounted SD cards must still resolve to their parent card/user root.
        let allowed_parents: &[&[&str]] = &[
            &["storage"],
            &["home", "player"],
            &["Users", "player"],
            &["mnt", "SDCARD"],
            &["var", "media", "SDCARD"],
            &["run", "media", "player", "SDCARD"],
        ];
        for parts in allowed_parents {
            let parent = abs(parts);
            assert!(!is_shared_system_root(&parent), "expected allowed: {}", parent.display());
            assert_eq!(
                card_parent_of_roms_root(&parent.join("roms")),
                Some(parent.clone())
            );
            assert_eq!(
                card_parent_of_roms_root(Path::new(&format!("{}/Roms/", parent.display()))),
                Some(parent.clone())
            );
            assert_eq!(
                card_parent_of_roms_root(&parent.join("Games")),
                Some(parent.clone())
            );
            assert_eq!(card_parent_of_roms_root(&parent.join("saves")), None);
        }

        // Relative paths, root `/`, and bare leaves keep exact semantics.
        assert!(!is_shared_system_root(Path::new("/")));
        assert!(!is_shared_system_root(Path::new("home")));
        assert!(!is_shared_system_root(Path::new("Users")));
        assert_eq!(card_parent_of_roms_root(Path::new("/roms")), None);
        assert_eq!(card_parent_of_roms_root(Path::new("roms")), None);
        assert_eq!(
            card_parent_of_roms_root(Path::new("home/roms")),
            Some(PathBuf::from("home"))
        );

        // ParentDir (`..`) and CurDir (`.`) traversals back onto shared system roots or `/`
        // must never bypass the guard.
        let home_dotdot_roms = abs(&["home", "player", "..", "roms"]);
        assert!(is_shared_system_root(&abs(&["home", "player", ".."])));
        assert_eq!(card_parent_of_roms_root(&home_dotdot_roms), None);
        assert_eq!(
            card_parent_of_roms_root(&abs(&["home", ".", "player", "..", "roms"])),
            None
        );
        assert_eq!(card_parent_of_roms_root(&abs(&["..", "home", "roms"])), None);
        assert_eq!(card_parent_of_roms_root(&abs(&["foo", "..", "roms"])), None);
        for parts in blocked {
            let traversed_parent = abs(parts).join("sub").join("..");
            assert!(
                is_shared_system_root(&traversed_parent),
                "expected blocked after '..': {}",
                traversed_parent.display()
            );
            assert_eq!(
                card_parent_of_roms_root(&traversed_parent.join("roms")),
                None
            );
        }
        let valid_dotdot_parent = abs(&["home", "player", "sub", ".."]);
        assert!(!is_shared_system_root(&valid_dotdot_parent));
        assert_eq!(
            card_parent_of_roms_root(&valid_dotdot_parent.join("roms")),
            Some(valid_dotdot_parent)
        );
    }

    #[cfg(unix)]
    #[test]
    fn card_parent_blocks_symlinks_to_shared_system_roots() {
        let abs = |parts: &[&str]| -> PathBuf {
            let mut p = PathBuf::from("/");
            for part in parts {
                p.push(part);
            }
            p
        };

        let td = tempfile::tempdir().unwrap();

        let home_target = abs(&["home"]);
        assert!(home_target.is_dir(), "expected system home parent dir to exist");
        let home_alias = td.path().join("alias_home");
        std::os::unix::fs::symlink(&home_target, &home_alias).unwrap();
        assert!(is_shared_system_root(&home_alias));
        assert_eq!(card_parent_of_roms_root(&home_alias.join("roms")), None);
        assert_eq!(
            card_parent_of_roms_root(&home_alias.join("nonexistent").join("..").join("roms")),
            None
        );

        let tmp_target = abs(&["tmp"]);
        assert!(tmp_target.is_dir(), "expected system tmp dir to exist");
        let tmp_alias = td.path().join("alias_tmp");
        std::os::unix::fs::symlink(&tmp_target, &tmp_alias).unwrap();
        assert!(is_shared_system_root(&tmp_alias));
        assert_eq!(card_parent_of_roms_root(&tmp_alias.join("roms")), None);

        let root_alias = td.path().join("alias_root");
        std::os::unix::fs::symlink(Path::new("/"), &root_alias).unwrap();
        assert_eq!(card_parent_of_roms_root(&root_alias.join("roms")), None);

        // Symlink to a real isolated card folder must still resolve to its parent.
        let card_dir = td.path().join("card");
        fs::create_dir_all(&card_dir).unwrap();
        let card_alias = td.path().join("alias_card");
        std::os::unix::fs::symlink(&card_dir, &card_alias).unwrap();
        assert!(!is_shared_system_root(&card_alias));
        assert_eq!(
            card_parent_of_roms_root(&card_alias.join("roms")),
            Some(card_alias)
        );
    }

    /// An option is named after its core and holds one of the core's values: never a login of anything, whatever it is called.
    #[test]
    fn no_login_hides_among_the_options() {
        let game = |k: &str, v: &str| super::validate_game_settings_json(serde_json::json!({ k: v }).to_string().as_bytes());
        for (k, v) in [("opt.mgba_frameskip", "0"), ("opt.mupen64plus-BilinearMode", "3point"), ("opt.snes9x_overclock_superfx", "150%"), ("scaling", "native")] {
            assert!(game(k, v).is_ok(), "{k}: {:?}", game(k, v));
        }
        for k in ["romm_api_key", "account_email", "mgba_api_key", "mgba_api-key", "mgba_accessToken", "mgba_mysecretkey", "mgba_authkey", "mgba_sessionid", "mgba_user", "mgba_login", "screenscraper_id", "retroachievements_name", "notes", "server_url"] {
            assert!(game(&format!("opt.{k}"), "CANARY").is_err(), "{k}");
        }
        for v in ["https://example.com/?t=CANARY", "me@example.com", "ftp://CANARY"] {
            assert!(game("opt.mgba_frameskip", v).is_err() && game("scaling", v).is_err(), "{v}");
        }

        let core = |key: &str, current: &str, info: &str| {
            let option = serde_json::json!({"key": key, "label": "Frameskip", "info": info, "values": [{"value": "0", "label": "Off"}, {"value": "1", "label": "On"}], "default": "0", "current": current});
            super::validate_core_options_json(serde_json::json!({"core": "mgba", "rom": "/roms/gba/A @ B.gba", "options": [option]}).to_string().as_bytes())
        };
        assert!(core("mgba_frameskip", "1", "See https://docs.example.com/mgba").is_ok(), "{:?}", core("mgba_frameskip", "1", "See https://docs.example.com/mgba"));
        assert!(core("romm_api_key", "1", "").is_err());
        assert!(core("mgba_frameskip", "CANARY", "").is_err(), "no value the core offers");
        assert!(core("mgba_frameskip", "1", "https://CANARY@example.com/").is_err());
    }

    /// A card's smart shelves with exclusions come along with the others, with nothing unknown from the file, and never over the
    /// ones here. A damaged file brings nothing.
    #[test]
    fn a_cards_shelves_that_exclude_something_come_along() {
        use crate::curator::prefs::Prefs;
        let exclusion = |system: &str| serde_json::from_value(serde_json::json!({"picks": {"system": [system]}, "exclude": {"family": ["sports"]}})).unwrap();
        for case in ["new", "own", "damaged"] {
            let tmp = tempfile::tempdir().unwrap();
            let card = tmp.path().join("card");
            let theirs = card.join(".acc090/data");
            let (roms, data) = (tmp.path().join("new/roms"), tmp.path().join("new/data"));
            for d in [&theirs, &roms.join("gba"), &roms.join("bios"), &data] {
                fs::create_dir_all(d).unwrap();
            }
            let mut there = Prefs::default();
            there.edit(&theirs, |p| (p.add_shelf("Mine", Default::default()), p.add_shelf("No sports", exclusion("gba")))).unwrap();
            let file = theirs.join(store::FILE);
            let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            json["token"] = "CANARY".into();
            fs::write(&file, if case == "damaged" { "{cut".into() } else { json.to_string() }).unwrap();
            if case == "own" {
                Prefs::default().edit(&data, |p| p.add_shelf("Here", exclusion("snes"))).unwrap();
            }
            let own = fs::read(data.join(store::FILE)).ok();
            let mut ctx = ScanContext::new(roms.clone(), None, data.clone(), roms.join("bios"), Vec::new());
            ctx.extra_roots.push(card);
            let stop = AtomicBool::new(false);
            let summary = scan(&ctx, &stop);
            apply(&summary, &MigrationSelection::default(), &data, &roms.join("bios"), |_, _| {}, &stop);
            if case == "new" {
                let here = Prefs::load(&data);
                assert_eq!(here.shelves, there.shelves, "same filters, place and mark: with Library data on both they stay one");
                assert!(!fs::read_to_string(data.join(store::FILE)).unwrap().contains("CANARY"));
            } else {
                assert_eq!(fs::read(data.join(store::FILE)).ok(), own, "{case}");
            }
        }
    }

    /// The newer folder of a card says Play history is off and holds nothing else: the older folder's log stays there, and so
    /// does its choice. The same for a choice that can't be read.
    #[test]
    fn a_folder_with_nothing_but_the_history_switch_counts() {
        use std::os::unix::fs::symlink;
        for (what, private) in [("on", false), ("off", true), ("damaged", true), ("link", true)] {
            let tmp = tempfile::tempdir().unwrap();
            let card = tmp.path().join("card");
            let (newer, older) = (card.join(".acc090/data"), card.join(".config/pocket-ui"));
            let (roms, data) = (tmp.path().join("new/roms"), tmp.path().join("new/data"));
            for d in [&newer, &older, &roms.join("gba"), &roms.join("bios"), &data] {
                fs::create_dir_all(d).unwrap();
            }
            let game = play_log::Game { path: "/storage/roms/gba/A.gba".into(), name: "A".into(), system: "gba".into() };
            let played = play_log::Session { start: 1_760_000_000, secs: 600, ended: true, ..Default::default() };
            fs::write(older.join(play_log::FILE), play_log::encode(&play_log::build(vec![game], vec![played], Vec::new(), Vec::new()))).unwrap();
            fs::write(older.join("curator.json"), r#"{"history":true}"#).unwrap();
            let switch = newer.join("curator.json");
            match what {
                "on" => fs::write(&switch, r#"{"history":true}"#).unwrap(),
                "off" => fs::write(&switch, r#"{"history":false}"#).unwrap(),
                "damaged" => fs::write(&switch, "{").unwrap(),
                _ => symlink(tmp.path().join("gone"), &switch).unwrap(),
            }
            let mut ctx = ScanContext::new(roms.clone(), None, data.clone(), roms.join("bios"), Vec::new());
            ctx.extra_roots.push(card);
            let stop = AtomicBool::new(false);
            let summary = scan(&ctx, &stop);
            apply(&summary, &MigrationSelection::default(), &data, &roms.join("bios"), |_, _| {}, &stop);
            assert_eq!(play_log::read(&data).sessions.is_empty(), private, "{what}");
            if what == "off" {
                assert!(!crate::curator::prefs::shares_history(&data), "the newer choice is the one that comes along");
            }
        }
    }
}
