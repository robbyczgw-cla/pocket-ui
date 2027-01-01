//! Shared pocket-ui library with target-owned composition.
pub mod trace;
pub mod background_io;

/// The public contact address, the only place in the code that spells it (report.rs, report_phone.rs and the Android help use it). A macro, so `concat!` can put it into the
/// constants below and into `android`'s help text. Changing it also means the translated lines in `assets/i18n/*.tsv`
/// and the docs/site pages that name it (`contact_address_is_the_same_everywhere` lists what is left).
#[macro_export]
macro_rules! contact_address { () => { "robby@robbyczesany.com" }; }
pub const CONTACT: &str = contact_address!();

pub mod core_pacing;
pub mod perf_hint;
pub mod ds_pad;
/// A DS game in Android's own player over two displays: the crop, the touch, the layout options (`ds_dual`).
pub mod ds_dual;
pub mod ds;
pub mod fps_line;
/// Options → Picture → Resolution, the same on Linux and in Android's player (`render_scale`).
pub mod render_scale;
/// Four-tier device classification (`Low` / `Mid` / `High` / `Ultra`) shared across Linux and Android (`device_tier`).
pub mod device_tier;
/// Nintendo 64 64-byte ROM header parser and cache (`n64_header`).
pub mod n64_header;
/// Generated per-device tier defaults and per-game compatibility profile tables (`scripts/game-profiles-gen.py`).
pub mod game_profiles_data;
/// Automatic per-device and per-game compatibility profile resolution (`game_profiles`).
pub mod game_profiles;
/// Mystery Box 5-minute discovery mode state machine (`mystery_box`).
pub mod mystery_box;
/// Capability-based handheld profiles shared by Android and Linux (`handheld_profile`).
pub mod handheld_profile;
/// Screen scaling's start value per console and screen: Integer, or Aspect where Integer leaves much black (`smart_scale`).
pub mod smart_scale;
/// Options → Picture → Mode 7 for the Super Nintendo, the same on Linux and in Android's player (`mode7_hd`).
pub mod mode7_hd;
/// Options → Picture → Widescreen for the Dreamcast (Flycast), the same on Linux and in Android's player (`dc_widescreen`).
pub mod dc_widescreen;
/// Earlier's on/off and its starting value per console, the same on Linux and in Android's player (`timeline` uses it).
pub mod timeline_policy;
pub mod romm_moment;
pub mod frame_clock;
pub mod frame_dump;
pub mod frame_pace;
pub mod video_basics;
pub mod state_policy;
/// Pocket-to-Pocket sync, the core: version vectors, matching saves across devices, the plan (docs/SYNC-OWN.md).
pub mod pocket_sync;
/// Fallback helpers for `RENAME_NOREPLACE` and `RENAME_EXCHANGE` on filesystems that lack them (such as Linux 4.9 exFAT).
pub(crate) mod exfat_rename;
/// `syncfs` and `memfd_create` as system calls: Android 8 has both, its C library neither function.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) mod syscalls;
/// Automatic battery-save history (Option A, 0.8.1): isolated versioned copies of in-game saves with crash-safe restore.
pub mod save_history;
/// Hosts where pocket-ui is the card's only frontend (`card_host::here`); false outside the `brick` build.
pub mod card_host;
pub mod signed_data;
#[path = "update/channel.rs"]
pub mod update_channel;

pub mod update_page;
/// Android's media volume steps: the handheld view's row and the player's volume keys (`android_controls`, android/player/src/player.rs).
pub mod volume_steps;
/// The screenshots' folder and names: Linux's HOME + A, Android's player and the gallery (`screenshot`, `gallery`).
pub mod screenshot_name;
/// Waking an Android handheld in a game: the game goes on, as on Linux (android/player/src/player.rs).
pub mod android_wake;
/// Configurable fast-forward and rewind hotkeys for the Android player (`game_settings`).
pub mod android_hotkeys;
/// Android player PSP memory stick bridge: mirrors external `PSP/PLUGINS` and `PSP/TEXTURES` and syncs `PSP/SAVEDATA`.
pub mod android_psp_memstick;
/// A dual-screen Android handheld's lower display during a game of our player: black, or the paused deck (docs/ANDROID-DUAL-SCREEN.md).
pub mod lower_deck;
/// The companion deck on a dual-screen handheld's lower display while a one-screen game of our player runs: save slots, quick actions and live achievements.
pub mod companion_deck;
/// Shared schema-v2 reading bookmark persistence for Linux and Android dual-screen guide readers.
pub mod guide_bookmark;
/// A game's start view (its cover, title and "Starting…" on black): Android's player and the Handheld view's hand-over to it.
pub mod launch_start;
#[cfg(any(target_os = "android", test))]
#[path = "platform/android_pcm.rs"]
mod android_pcm;
#[cfg(any(target_os = "android", test))]
#[path = "platform/android_audio_timing.rs"]
mod android_audio_timing;
pub mod audio_diagnostics;
pub mod audio_pw_stats;
#[cfg(feature = "brick")]
pub mod audio_target;
// and the browser demo over its stand-ins (docs/WEB-DEMO.md), and Android's handheld view (android/handheld/Cargo.toml)
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
include!("linux_modules.rs");
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub mod romm_pairing;
#[cfg(all(target_os = "android", not(feature = "handheld")))]
include!("android_modules.rs");

#[cfg(all(test, target_os = "linux"))]
extern crate self as pocket_ui;
#[cfg(all(test, target_os = "linux"))]
mod android_player_tests;
#[cfg(all(test, target_os = "linux"))]
mod android_network_rule_tests;
#[cfg(all(test, target_os = "linux"))]
mod android_orientation_tests;
#[cfg(all(test, target_os = "linux"))]
mod android_resolution_tests;

#[cfg(all(test, target_os = "linux"))]
mod case_knows_fuzz_tests;

#[cfg(test)]
mod case_knows_rpg_tests;

#[cfg(test)]
mod case_knows_more_tests;

#[cfg(test)]
mod case_knows_card_tests;

#[cfg(test)]
mod case_knows_portable_tests;

#[cfg(test)]
mod case_knows_retro_tests;

#[cfg(all(test, target_os = "linux"))]
mod pad_axes_tests;

/// Android's render module, once for both Android test suites: they share its process-wide state and its lock.
#[cfg(all(test, target_os = "linux"))]
#[allow(dead_code)]
#[path = "platform/android_hw_render.rs"]
mod android_test_hw;

#[cfg(all(test, target_os = "linux"))]
mod android_gles_tests;

#[cfg(all(test, target_os = "linux"))]
mod android_video_tests;
#[cfg(all(test, target_os = "linux"))]
mod android_speed_tests;
#[cfg(all(test, target_os = "linux"))]
mod android_pocket_media_tests;

/// Shared play evidence for film, labels and discovery.
pub mod play_evidence;

#[cfg(any(target_os = "linux", target_os = "android", target_os = "emscripten"))]
pub mod storage_space;
/// Where downloaded artwork is kept: the data folder, or a removable card on Android (`media_place`).
pub mod media_place;
/// Android's removable cards: what `/storage` lists and what Android reports, one list (`android_volumes`).
pub mod android_volumes;
#[cfg(unix)]
pub mod stdio_log;

#[cfg(test)]
#[path = "../tests/common/data_faults.rs"]
pub(crate) mod file_faults;
