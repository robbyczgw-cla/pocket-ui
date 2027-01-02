// Linux library composition, retaining the existing ROCKNIX module API.
/// OS adapters used at I/O boundaries; UI and matching logic stay shared.
pub mod platform;
pub mod control;
/// Shared i3/Sway IPC server framing, criteria matching and output-event push (`pocket-fb`, `pocket-kwin`).
#[cfg(target_os = "linux")]
pub mod sway_ipc_server;
/// Window-manager-agnostic dual-screen and window-control contract (`sway_ipc_server`).
#[cfg(target_os = "linux")]
pub mod wm_contract;
pub mod proc;
pub mod frame;
/// The rows a frame changed, for the Brick's partial upload (`pocket-fb`).
pub mod damage;
/// The canvas as the bytes of an Android window (R, G, B, X), one vector pass.
pub mod rgbx;
/// The handheld view's window on Android: a canvas kept between frames, painted before the buffer is locked (`rgbx`).
#[cfg(target_os = "android")]
pub mod native_surface;
pub mod scaled_layout;
/// Save slots drawn on the save medium of their era: memory card, cartridge, a plain row (`save_media`).
pub mod save_media;
/// Save made visible in the pause menu: the saved picture flies from the preview into its slot, Cozy and Motion Full (`save_fill`).
pub mod save_fill;
pub mod crash;
/// The "Last restart" code: cause, version and day in six characters (Settings › Help & tools, Report a problem).
pub mod restart_code;
pub mod logs;
pub mod net_log;
pub mod shutdown_log;
pub mod idle;
pub mod gfx;
pub mod image;
pub mod gamelist;
pub mod layouts;
pub mod gamelist_page;
pub mod gallery;
pub mod library;
pub mod library_cache;
pub mod pad;
/// Couch co-op: which controller is player 1 to 4 in pocket-core games, and each player's input.
pub mod players;
pub mod android_pads;
pub mod players_page;
pub mod zoom;
pub mod touch;
pub mod frozen;
pub mod kids;
pub mod big_shelf;
// Android's files for Frozen games. On Linux pocket-core uses its set-aside (a moment that isn't loaded goes into a free
// slot, never under a name the next quit removes), and the gate tests its rules.
pub mod frozen_phone;
pub mod save_transfer;
pub mod save_import;
pub mod save_copy;
/// Visible Android save mirror (`pocket-ui/`) with read-safe standalone emulator snapshots.
pub mod android_save_mirror;
pub mod recents;
pub mod text;
pub mod this_game_page;
/// The boot screen pocket-splash draws until sway takes over (docs/BOOT-SPLASH.md).
pub mod splash;
/// What a long start is doing, for the boot screen and pocket-ui's own wait for its games (docs/BOOT-SPLASH.md).
pub mod start_stage;
/// Settings → Playing → Console boot screen: a fresh start runs the console's own boot screen (the player's BIOS file).
pub mod boot_screen;
pub mod crt_on;
pub mod lcd_on;
pub mod eject;
/// A start that failed: the medium comes back out, the case goes back on the shelf, one friendly sentence (`start_failed`).
pub mod start_failed;
pub mod cozy_extras;
pub mod case_patina;
pub mod shelf_tabs;
pub mod insert_rig;
pub mod insert_scene;
pub mod playful;
pub mod lived_in;
pub mod shelf_space;
pub mod crate_scene;
pub mod scene_check;
pub mod sticker_press;
pub mod text_fallback;
pub mod latinise;
pub mod type_scale;
/// The interface in German: the table the text painter looks every string up in (Settings → Language).
pub mod i18n;
pub mod keyboard;
pub mod wifi;
mod wifi_activation;
/// One shared picture of the Wi-Fi (radio, connection, last scan) and the one worker that changes it: quick settings and
/// Settings → Wi-Fi read the same snapshot.
pub mod net_state;
pub mod secret;
pub mod sockets;
pub mod remote;
pub mod report_redact;
pub mod report_phone;
pub mod report;
pub mod palette;
pub mod custom_theme;
pub mod kit;
/// Where a page's main pictures stand, for tests/brick_proportions.rs (off unless POCKETUI_SHARES is set).
pub mod shares;
/// What a frame offers the D-pad, for tests/nav_explorer.rs (off unless POCKETUI_NAV_PROBE is set).
pub mod nav_probe;
/// Where the UI is, one line in /tmp/pocket-ui.status for test helpers (docs/DEVICE-TESTS.md).
pub mod ui_status;
pub mod appearance;
pub mod setup;
// The feature registry, its cards and their previews (first start, Settings → Tour, "New in this version").
pub mod features;
pub mod feature_previews;
/// The update tour: what is new since the version last seen, at most three pages (`features` registry).
pub mod update_tour;
pub mod covers;
pub mod dir_index;
/// RomM as a source of games: pairing, the server's list on the shelf, a game's download at its first start (docs/ROMM.md).
pub mod romm;
pub mod romm_net;
pub mod romm_page;
/// Settings → Games → RomM: Show games and Box art for (all, or downloaded games only), and deleting the art of games not on the card.
pub mod romm_shelf;
/// RomM save sync: a RomM game's in-game save to RomM after playing and back on every Pocket paired with it.
pub mod romm_saves;
/// RomM Continue sync: a RomM game's Continue moment to RomM after playing, and back on every Pocket that plays it with the same core.
pub mod romm_states;
/// Install from RomM's web page: RomM sends a game to this Pocket, which downloads it and says how it went.
pub mod romm_installs;
/// BIOS files from the player's RomM server into the BIOS folder: after a game's first download and from Settings.
pub mod romm_bios;
/// Background RomM downloads without launching (single game and shelf batch).
pub mod romm_download;
/// MD5, only to compare a save with RomM's copy (RomM names saves by it).
pub mod md5;
/// ScreenScraper.fr: box art and the box's other faces by checksum, only in builds with pocket-ui's developer id (docs/SCREENSCRAPER.md).
pub mod screenscraper;
/// What ScreenScraper says of a game besides its pictures: its description in the player's language, genre, players, dates.
pub mod screenscraper_facts;
/// A game's manual PDF from ScreenScraper as the page pictures it is made of (scans: one JPEG per page).
pub mod manual_pdf;
/// The game's real manual on screen: a page at a time, L1/R1 to turn, A to zoom (`app_manual`).
pub mod manual_view;
/// Game table: per-game manual, local guides, game note and reading bookmarks.
pub mod game_table;
/// Shared dual-screen live map and strategy guide engine (viewport, walkthrough parser, 2-image LRU cache).
pub mod live_guide;
/// Lower-screen live map and strategy guide reader UI for dual-screen Linux handhelds (`app_live_guide`).
pub mod live_guide_view;
/// What a game hands the lower screen for While playing (`lower_deck`): manual, box back, note, map, controls, text.
pub mod lower_reading;
/// In-game table reader UI for the pause menu (`app_game_table`).
pub mod game_table_view;
/// The game's own label from ScreenScraper on the drawn cartridge or disc, cut out and kept in its own colours (`real_label`).
pub mod real_label;
pub mod auto_covers;
pub mod game_pictures;
pub mod picture_cycle;
pub mod picture_loader;
pub mod ports;
pub mod ports_card;
pub mod port_files;
pub mod port_perf;
pub mod port_perf_page;
pub mod audio;
pub mod audio_route;
pub mod h700_volume;
pub mod resample;
pub mod clock_check;
pub mod rtc;
pub mod manual_time;
pub mod libretro;
#[cfg_attr(any(target_os = "emscripten", target_os = "android"), path = "platform/android_hw_render.rs")] pub mod hw_render;
pub mod options;
pub mod look;
pub mod j2me_java;
pub mod j2me_keys;
pub mod dpad_stick_rocknix;
pub mod j2me_size;
pub mod starter;
pub mod store;
pub mod update;
/// The quiet "a newer pocket-ui is ready" notice, once for each version (`app_update_hint.rs`).
pub mod update_hint;
/// Whether a new ROCKNIX system still has what pocket-ui needs (OS updates, docs/UPDATES.md).
pub mod os_compat;
pub mod untar;
pub mod video;
/// GLES/OpenGL framebuffer invalidation helpers for TBDR GPUs (`gl_util`).
pub mod gl_util;
/// The picture's shader, shared with Android's player (`video_program`).
pub mod video_program;
/// Picture settings as values, shared with Android's player (`video_settings`).
pub mod video_settings;
/// A game's settings files, shared with Android's player (`game_settings`).
pub mod game_settings;
/// The game settings' table, shared with Android's player (`option_table`).
pub mod option_table;
pub mod picture_fx;
#[cfg(target_os = "linux")]
pub mod headless_gl;
pub mod hakux;
/// PS2 starts without ARMSX2's own menus: ROCKNIX's start_armsx2.sh with `-batch -nogui`, for this game only.
#[cfg(target_os = "linux")]
pub mod armsx2_launch;
/// A GameCube/Wii Continue starts Dolphin on the moment (`-s`): ROCKNIX's script with that added, for this game only.
#[cfg(target_os = "linux")]
pub mod dolphin_launch;
pub mod heap_trim;
pub mod hostsys;
pub mod notice;
pub mod archive;
/// The game inside a .7z (`archive` hands it over). The browser demo has no 7z games and no 7z reader.
#[cfg_attr(target_os = "emscripten", path = "platform/seven_zip_none.rs")] pub mod seven_zip;
pub mod fan_edition;
pub mod softpatch;
pub mod dsv;
pub mod vfs;
pub mod bezel;
pub mod ambient;
mod frames;
mod frames_more;
mod frames_tv;
pub mod frames_v2;
pub mod frame_led;
pub mod frame_cache;
pub mod preview;
pub mod core_options;
pub mod controls;
pub mod button_layout_model;
pub mod controls_card;
pub mod emu_menu;
/// Core options only a new start applies: the pause menu's reload of the running game.
pub mod core_reload;
pub mod slots;
/// How far a core's boot is, before it is handed or asked for a moment.
pub mod resume_gate;
/// The one owner of a game's Continue and everything that was one: claiming, saving, setting aside.
pub mod moments;
pub mod state_file;
// The pause menu: the Disc row of multi-disc games, and Save and Load only where they do something.
pub mod disc;
/// Non-destructive 1-click multi-disc `.m3u` organizer (Settings › Help & tools).
pub mod multidisc;
pub mod multidisc_page;
pub mod pause_saves;
pub mod states;
/// Continue's freeze guard: a stuck game's Quit keeps the Continue it had (`freeze_guard`).
pub mod freeze_guard;
pub mod save_trouble;
pub mod save_writer;
// Slot saves, written off pocket-core's game thread (`state_writer`).
pub mod state_writer;
pub mod rewind;
/// When rewind takes a state (`rewind_pace`), and who takes it on which thread (`rewind_recorder`): both players'.
pub mod rewind_pace;
pub mod rewind_recorder;
pub mod play_speed;
pub mod hotkeys;
/// RetroArch's HOME shortcuts on ROCKNIX: pocket-core's keys and switches, written before each RetroArch start.
pub mod ra_hotkeys;
pub mod ra_state;
/// The pause menu's list of a RetroArch game's HOME shortcuts.
pub mod shortcut_list;
pub mod power;
pub mod extras;
pub mod run_ahead;
/// Pixel Path: the graded chain of a frame and its sound (pause menu, docs/CURATOR.md).
pub mod pixel_path;
pub mod pixel_path_page;
pub mod pixel_standalone;
/// Pixel Path over the running game: the strip pocket-core's HUD draws beside the picture.
pub mod pixel_live;
/// Over the game: Off, FPS, FPS + sensors or Pixel Path, one setting for what pocket-core draws over a game.
pub mod over_game;
pub mod overlay;
/// The same over-the-game pieces put into the picture by the CPU, where no GPU draws them (dArkOS, a Brick without GL).
pub mod soft_hud;
/// The achievement unlock card, painted alike by pocket-core's HUD and the Android player.
pub mod unlock_card;
pub mod standalone;
pub mod emu_settings;
/// The RG556's switchable defaults for ARMSX2, Dolphin and the GPU while they play (`rg556_tuning`).
pub mod rg556_tuning;
/// Non-destructive `fill_only` per-game profile applicator for standalone ARMSX2 (`standalone_profiles`).
pub mod standalone_profiles;
pub mod fallback;
/// The start's word when a game plays with something else than chosen or usual (`swap_note`).
pub mod swap_note;
/// Saved controls of a standalone emulator for another controller: set aside before the start (`stale_controls`).
pub mod stale_controls;
pub mod first_game;
pub mod h700_gba;
/// armGBA, pocket-core's Game Boy Advance default on the Brick and a choice for Game Boy and Game Boy Color (Runs on), with its own moments.
pub mod armgba;
pub mod core_prewarm;
pub mod emu_choice;
pub mod emu_choice_page;
pub mod cheats;
pub mod cheat_pack;
pub mod cheat_download;
pub mod cheat_data;
pub mod extras_page;
pub mod optional_data;
pub mod rumble;
pub mod ui_sound;
pub mod favorites;
pub mod marquee;
pub mod motion;
pub mod button_layout;
/// Settings → Controls → Test buttons: what each connected controller does, with the remaps shown (`app_test_buttons.rs` paints it).
pub mod button_test;
pub mod button_prompts;
pub mod font_style;
pub mod retro;
pub mod switcher;
/// The status corner at the top right: the time, a Wi-Fi symbol while connected, the battery.
pub mod status_corner;
pub mod battery;
pub mod battery_curve;
pub mod battery_estimate;
pub mod battery_history;
pub mod battery_games;
pub mod manual;
pub mod sleep;
/// Settings → System → Sleep & power: the times of sleep and what the power button does.
pub mod sleep_settings;
/// Switch off after sleeping (L3 of sleep).
pub mod auto_off;
/// Low-battery warning and power-off.
pub mod low_battery;
/// Settings → System → Battery's "Reset battery reading" on RK817 devices (R36S, RK3326/RK3566).
pub mod fuel_gauge;
/// The heat guard (the TrimUI Brick's own card): over the CPU zone's limit the game is saved and the device switched off.
#[cfg(feature = "brick")]
pub mod heat;
pub mod powerkey;
pub mod power_menu;
pub mod timezone;
pub mod system_ctl;
/// ROCKNIX's system.cfg: every write under its lock (`/tmp/.system.cfg.lock`), atomically.
pub mod system_cfg;
/// The way back when pocket-ui won't start: launcher exit codes, safe mode's rescue page, the dialog before EmulationStation.
pub mod rescue;
/// The charge screen: what pocket-ui shows when the bootloader started the device only for the charger (RG556).
pub mod charge_screen;
pub mod display;
pub mod display_out;
/// TV mode: the handheld view on Android TV (safe area, remote keys, held OK's sheet; docs/ANDROID-TV.md).
pub mod tv_mode;
/// Two screens: the shelf on top, the selected game's box below (the RG DS Plus, Retroid's add-on; docs/DUAL-SCREEN.md).
pub mod second_screen;
/// Android's second display: which one, where it sits, the deck on it or not (docs/ANDROID-DUAL-SCREEN.md).
pub mod second_display;
/// The console deck on the lower screen: layout and the start's clock (`app_console_deck`, docs/DUAL-SCREEN.md).
pub mod console_deck;
/// Which handheld this is: the Mini V2 (tested) or one of its experimental SM8250 siblings (docs/DEVICES.md).
pub mod device;
#[cfg(target_os = "linux")]
pub mod gamma;
pub mod night_light;
pub mod room_light;
pub mod era_room;
pub mod tv_glow;
pub mod room_deco;
pub mod room_props;
/// The player's own PNG props on the Shelf and the Cabinet (Cozy extras → Shelf props), from `shelf-props` folders.
pub mod shelf_props;
/// Cups for RetroAchievements progress (bronze, silver, gold) from the kept tallies (Cozy extras → Trophies).
pub mod trophies;
pub mod seasons;
pub mod season_art;
pub mod osd;
pub mod fn_keys;
pub mod mako_osd;
/// pocket-ui OS leaves ROCKNIX's stats report, rpcbind and wsdd2 off (masked in /storage/.config/system.d).
#[cfg(target_os = "linux")]
pub mod rocknix_quiet;
pub mod quick;
pub mod quick_paint;
pub mod quick_profiles;
pub mod fsutil;
pub mod settings;
pub mod settings_values;
pub mod shelf;
pub mod cabinet;
pub mod cabinet_art;
pub mod share_shelf;
// Stickers on a game's case (Completed, 100 %, Favourite, Playing now, Game of the year): kept, painted on fronts and spines.
pub mod case_stickers;
pub mod shrink_wrap;
pub mod shelf_bake;
// The CRT TV on the Cabinet showing the selected game's screenshot (its own thread, cached, crossfaded).
pub mod cabinet_tv;
// The Cabinet's TV plays the real game, and A goes on with it (`showcase`).
pub mod showcase;
pub mod media;
pub mod tape_label;
pub mod title_block;
pub mod pause_head;
/// The pause menu's pages as painted on Linux and in Android's player: one painter for both (`pause_page`).
pub mod pause_page;
/// The handhelds' pause menu for Android's player when the game came from the Handheld view (`pause_list`).
pub mod pause_list;
/// The Options page of that menu, laid out as Linux's (`pause_options`).
pub mod pause_options;
pub mod quit;
pub mod exit_guard;
/// The exit save's receipt from pocket-core to pocket-ui's power off (`exit_receipt`).
pub mod exit_receipt;
pub mod fast_switch;
pub mod system_art;
pub mod ui_art;
pub mod systems_grid;
pub mod system_notes;
pub mod look_sample;
pub mod lastframe;
pub mod screenshot;
pub mod gamedb;
// Curator data (docs/CURATOR.md, layers B and C): feel tags and ROM file-name facts.
pub mod curatordb;
pub mod romfacts;
/// Games recognised by their checksum: the No-Intro name for covers, pictures and the game facts (`rom_id`).
pub mod rom_id;
/// "The case knows where you are": one line read from a game's own battery save, checked by the game's checksum
/// (`case_knows`), and the files, cache and thread behind it (`case_knows_read`).
pub mod case_knows;
pub mod case_knows_card;
pub mod case_knows_card_paint;
mod case_knows_portable;
mod case_knows_retro;
pub mod case_knows_ps1;
pub mod case_knows_read;
/// Photos of big moments in the game's case, taken when its save shows a step (`album`).
pub mod album;
/// Painting it in the open case (`album_paint`).
pub mod album_paint;
/// The moment a photo is taken, over the running game: flash, the photo out of the screen's edge (`album_eject`).
pub mod album_eject;
/// Pictures for it from the player's own ROM (`case_knows_art`): the team's icons and the badges.
pub mod case_knows_art;
/// PlayStation discs recognised by the serial on the disc: the Redump name for covers, pictures and the game facts
/// (`disc_serial`, the disc half of `rom_id`).
pub mod arcade_names;
pub mod disc_serial;
/// A few sectors out of a CHD disc image (`chd`): the serial `disc_serial` reads.
pub mod chd;
/// Opening a disc image of any format far enough to read its header (`disc_image`).
pub mod disc_image;
pub mod library_meta;
pub mod library_sync;
/// `library.json`, `favorites.json` and `curator.json` after a start that could not read them (`list_guard`).
pub mod list_guard;
pub mod game_box;
/// The game's box turned by a finger on a two-screen handheld's lower touch screen (Lower screen: Game box).
pub mod box_spin;
/// The touch keyboard on a two-screen handheld's lower touch screen while the search is typed above.
pub mod touch_keys;
pub mod game_info;
pub mod game_card;
pub mod consoles;
pub mod console_page;
// Credits & links on the console pages (X there): the data and its page.
pub mod console_credits;
/// Connections: a game's developer, publisher, series and genre lead to the player's other games (docs/CURATOR.md).
pub mod civil_date;
pub mod connections;
/// The shelf by series and what the series card says of the biggest series (docs/SERIES-SHELF.md).
pub mod series_facts;
pub mod series_page;
pub mod series_shelf;
/// A series' cover (its games' cases stacked) and its spine's logo (`series_look`, docs/SERIES-SHELF.md).
pub mod series_look;
pub mod credits_page;
pub mod wiki_text;
pub mod sync;
pub mod moonlight;
pub mod sync_page;
/// Settings > Connections > Pockets: the page of Pocket-to-Pocket sync (docs/SYNC-OWN.md).
pub mod pocket_sync_page;
/// Save conflicts from Syncthing: found, tied to their games, one version kept and the others moved aside.
pub mod sync_conflicts;
pub mod sync_conflict_page;
pub mod save_history_page;
pub mod auto_texts;
pub mod leds;
pub mod led_ambient;
pub mod tailscale;
pub mod tailscale_page;
/// The web companion: the library, edits and uploads from a browser on the tailnet (docs/user/web-companion.md).
pub mod web;
pub mod web_page;
/// "Send from your phone": a small upload server that exists only while its page is open (Settings → Games → Add games).
pub mod phone_upload;
pub mod phone_upload_page;
/// "Download on phone": the report just saved, offered to a phone on the same Wi-Fi for two minutes (Report a problem).
pub mod report_share;
pub mod bluetooth;
pub mod bluetooth_page;
/// Bluetooth headphones: Low latency per device, the quickest A2DP codec (Settings > Bluetooth).
pub mod bt_latency;
pub mod perf_fan;
/// Gentle "getting warm" notice on fanless handhelds (`perf_fan::hottest_zone`).
pub mod warm_notice;
pub mod osd_sensors;
pub mod fan_curve;
pub mod perf_fan_page;
pub mod curator;
pub mod curator_page;
// The picture side of Home's Curator, Favorites and pinned rows (docs/DESIGN.md "Home panels").
pub mod home_panel;
// Play history (docs/HISTORY.md): the log, its read API (also for the web companion) and the History pages.
pub mod play_log;
pub mod play_history;
pub mod history_page;
/// "Your year on pocket-ui": the Year (and Month) in review as cards on a shelf, and its posters (docs/HISTORY.md).
pub mod year_shelf;
/// PICO-8 Splore favourites (`favourites.txt` + cached `bbs/carts/*.p8.png`), read-only (`pico8_splore`).
pub mod pico8_splore;
/// Desk stand and nightstand charging clock when idle on USB-C (`desk_dock`).
pub mod desk_dock;
/// Pocket TV muted gameplay screensaver state machine, capped sleep budget, and game picker (`pocket_tv`).
pub mod pocket_tv;
// The day each game first appeared on the shelf, for a later year's review (docs/HISTORY.md "First seen").
pub mod first_seen;
pub mod startup;
pub mod on_start;
// Settings > System > Cartridge mode: a games card with one game starts it at power on; Quit powers off.
pub mod cartridge;
pub mod launch_picture;
/// Android's handheld view: where the games are and the Mobile view's key of each (android/handheld/app_android.rs).
pub mod android_handheld;
pub mod android_licences;
/// The Android games: apps the player calls games, one list for both views (`launcher.json` `android_games`).
pub mod android_games;
/// All apps: the handheld view's drawer of every Android app (`app_android_apps.rs`).
pub mod android_apps;
/// Settings → System → Android extras: the ADB grant, Shizuku, root and the pause menu over other emulators (docs/ANDROID-EXTRAS.md).
pub mod android_extras;
// "Where was I?": the card over a moment continued after a long break.
pub mod where_was_i;
/// RetroAchievements: rcheevos (vendor/rcheevos) for pocket-core games, the account, the files pocket-ui reads.
pub mod achievements;
pub mod achievements_page;
pub mod trophy_browser;
/// The RetroAchievements badge on the selected case while browsing ("12/40", gold once mastered; `ra_badge`).
pub mod ra_badge;
/// The keepsake card for a game set to Completed: cover, name and what is known of the play (`completed_card`).
pub mod completed_card;
/// Find games fast: the search over the whole library and the letter jump of the lists.
pub mod search;
pub mod search_page;
/// SELECT on the shelf: tap for the search, hold for Recent games.
pub mod select_key;
/// X held or R3 on a game on the shelf: its 3D box at once; a short X its details.
pub mod box_key;
pub mod letters;
// Latency trace for scripts/latency.sh (POCKETUI_TRACE, off by default).
// Settings → Tools (ROCKNIX's tools and the Store's, without EmulationStation) and its page state.
pub mod timeline;
pub mod tools;
pub mod game_check;
pub mod game_check_page;
pub mod tools_page;
// Settings → PC streaming: pairing Moonlight on the device, the paired PCs, their games.
pub mod moonlight_page;
// Settings → Backup & reset: pocket-ui's settings and library notes, and the saves and states, to a dated folder and back; reset.
pub mod backup;
pub mod backup_page;
pub mod backup_saves;
/// One-button safe save importer from separate SD-card saves folders (`Settings > Games > Import saves`).
pub mod card_save_import;
/// Zero-risk Android battery-save importer (All-Files & SAF -> app-private + `pocket-ui/` mirror).
pub mod android_save_import;
/// Unified, zero-risk library migration scanner and non-destructive importer (`B-022`).
pub mod migration;
pub mod migration_data;
/// Moving from another card: games, saves, BIOS files and box art copied in without replacing anything (`Settings > Games >
/// Move from another card`).
pub mod sd_import;
// Settings → System → Storage: what takes the room on the card, the clean-ups, the low-space warning.
pub mod storage;
// Storage's Card check: read-only mount, the file system's error count and the kernel's log say something is wrong.
pub mod card_health;
// A games card in the second slot: it came or went (the shelf reads again, or says so). Sleeps in poll, no wake-ups.
pub mod games_card;
// The saves another system left on that card (muOS, Knulli, NextUI, MinUI): found, so a game doesn't start as new unsaid.
pub mod foreign_save;
// A Wi-Fi network that wants a sign-in in a browser (a hotel, a train): found by one plain request, said instead of "Check Wi-Fi".
pub mod net_check;
// A network with a sign-in page: the Wi-Fi page's sheet (other ways online, the sign-in helper).
pub mod portal_page;
// The sign-in helper: the sign-in page's form in pocket-ui's style, its requests, and the small HTML reader they use.
pub mod portal_form;
pub mod portal;
pub mod html_form;
// The Storage page: its rows, lists and what a press asks for (`app_storage.rs` paints it).
pub mod storage_page;
// The files of one game, its saves and states: what "Delete from the card" on the game card takes away.
pub mod game_files;
pub mod kept;
// Helpers for the unit tests (fake programs the code under test runs).
#[cfg(test)]
pub(crate) mod testutil;

/// The row above or below `sel` in a short menu of `n` rows, wrapping at the ends (Up from the top is the last row).
pub fn wrap_step(sel: usize, n: usize, up: bool) -> usize {
    match (n, up) {
        (0, _) => 0,
        (_, true) => (sel + n - 1) % n,
        (_, false) => (sel + 1) % n,
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::wrap_step;

    /// The pause menu clamped while every other menu wrapped: Quit took 8 presses from Continue, now Up once.
    #[test]
    fn short_menus_wrap_at_both_ends() {
        assert_eq!(wrap_step(0, 7, true), 6, "Up from Continue reaches Quit");
        assert_eq!(wrap_step(6, 7, false), 0);
        assert_eq!((wrap_step(3, 7, true), wrap_step(3, 7, false)), (2, 4));
        assert_eq!(wrap_step(0, 1, true), 0);
        assert_eq!(wrap_step(0, 0, false), 0, "an empty menu doesn't divide by zero");
    }
}


mod library_names;
pub mod look_settings;
mod text_size;


pub mod game_card_model;
pub mod rating;
pub mod play_time;

pub mod touch_ui;

pub mod document_library;
pub mod document_check;
pub mod system_names;
/// Every system by id, generated from assets/data/systems.toml (scripts/systems-gen.py).
pub mod systems;
/// Consoles sold under regional names are one shelf, named as the player chooses (`region_pairs`).
pub mod region_pairs;

/// The board tables and usage slugs, generated from assets/data/devices.toml (scripts/devices-gen.py).
pub mod devices;
pub mod device_model;
/// pocket-core without a GPU: the Brick, and a handheld whose GPU has no driver yet (the RG556, `soft_screen::wanted`).
#[cfg(target_os = "linux")]
pub mod soft_screen;
#[cfg(feature = "brick")]
pub mod brick_profile;
#[cfg(feature = "brick")]
pub mod darkos;
#[cfg(feature = "brick")]
pub mod baseos;
#[cfg(feature = "brick")]
pub mod paperplane;
#[cfg(not(feature = "brick"))]
#[path = "paperplane_elsewhere.rs"]
pub mod paperplane;
#[cfg(feature = "brick")]
pub mod brick_gl;
#[cfg(feature = "brick")]
pub mod brick_gbm;
#[cfg(feature = "brick")]
pub mod brick_gpu;
#[cfg(feature = "brick")]
pub mod brick_dmabuf;
#[cfg(feature = "brick")]
pub mod brick_gles;
#[cfg(feature = "brick")]
pub mod brick_picture;
#[cfg(feature = "brick")]
pub mod brick_hw;

/// Backward-compatible pocket-core FIFO decoding.
pub mod core_command;

/// Read-only pocket-core play state, using the shared v1 status writer.
pub mod core_status;
pub mod document_art;

pub mod android_cores;
/// Which way a game starts on Android (our player, a core to download, another app), for the Mobile and the handheld view.
pub mod play_route;
/// Android's first start, shared by both views: games folders of other apps, emulator apps, missing BIOS.
pub mod android_first_start;
/// "How cozy should it be?": the first start's cozy levels (Plain, Cozy, Everything) and their page.
pub mod cozy_level;
#[cfg(target_os = "android")]
pub mod android_core_run;
pub mod play_route_cfg;
pub mod phone_corner;
/// Android's handheld view: the volume and brightness rows act on Android's media volume and this app's window.
pub mod android_controls;
/// Auto-Dock mode (Handheld <-> TV): non-destructive TV profile overlay and display detection.
pub mod dock_mode;
/// A write that must survive a power cut: syncs that say what they prove, and the writer for two places (`durable`).
pub mod durable;
/// Optional add-ons: the signed list, the signed manifest of an installed one, and the way both reach the card.
/// Linux only: Android plays media with its own player and has no add-ons.
#[cfg(any(target_os = "linux", test))]
pub mod addons;
/// Pocket Media: which file is playing, where it stopped, the formats, playlists and subtitles around it, and what the app
/// and its engine agreed on (`pocket_media`). On Android too: a backup holds the saved places on every system.
pub mod pocket_media;
#[cfg(any(target_os = "linux", test))] pub mod pocket_media_worker;
#[cfg(any(target_os = "linux", test))] pub mod pocket_media_host;
