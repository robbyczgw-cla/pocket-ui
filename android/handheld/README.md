# Handheld view on Android

The Linux app (`src/main.rs` with the Linux module set) as a native library in the APK, `libpocket_handheld.so`, shown by
`HandheldActivity` in a process of its own (`:handheld`: the app ends its process when it ends, as on Linux). It is the
app's one view; the player (`PlayerActivity`, `libpocket_core_android.so`) is the other library. The touch-first Mobile
view (`PocketActivity`, `libpocket_android.so`) was removed after 0.9.

- **Launcher entry**: the manifest's `.PocketActivity` is an alias of `HandheldActivity` with the LAUNCHER,
  LEANBACK_LAUNCHER and HOME filters, so an icon, a chosen Home app and a TV's row from before keep working.
  `Views.java` always answers Handheld (an old stored "mobile" too).
- **Games**: the handheld view reads them where they are, `/storage/emulated/0/ROMs/<system>` (an `es_systems.cfg` made at
  its start). It asks for All files access (before Android 11: storage read) at its start, explained.
- `Cargo.toml`: its own manifest and lock, like `web/Cargo.toml`; feature `handheld` puts `src/linux_modules.rs` in the
  library on Android (`src/lib.rs`). `main.rs` is an example built as a cdylib.
- `app_android.rs`: `android_main` (folders, then `main`), the pad's keys, a game in the APK's player by its real path
  (`launchPath`), its end when the Activity comes back, the way back from the player's `last-picture.json`.
- `launch_attempt.rs`: a start's number and its one end. Java gets the number with every launch call and names it in every
  answer (`PocketBase.LaunchAttempts`), so a late answer changes nothing of a newer start. A start in another app that isn't
  ready 30 s after its scene is cancelled, and the shelf says so; a big game's first copy may take as long as it needs. A call
  to Java that fails is a start that failed. Tested on the host (`pad_once.rs` names it there).
- `brief_settle.rs`: as the view goes behind, Android's main thread waits for the native loop, so the loop waits for the card
  writer 1.2 s at most; the rest is written behind it and nothing queued is dropped.
- Java: `PocketBase` (`PocketBase.java`) has the Activity's Android I/O and loads no library; `HandheldActivity` loads
  its own and names its own native methods (JNI binds by class name).
- **What the player is handed** (`android_handheld.rs`, plain functions the Linux tests check): the game's moments are the
  player's `states/<key>/<stem>` (`slots::set_resolver`, `StateKeys`: the open case, Continue and the card's slots read
  what the player wrote); its `settings` are the Mobile view's `launcher.json` with this view's own language and look over
  it (`launch_settings`), the game's Options → Picture rows as the player's three (`picture_choice`: scaling, frame, effect;
  a frame the player doesn't draw is none), a same-name `.cht` as its cheats, and whether the shelf showed the case open.
  What the player's pause menu changes in those rows is this view's Options → Picture when the game ends, for the game or
  its console as the menu kept it (`keep_pause_menu_picture`; only the changed rows), as pocket-core's pause menu on Linux.
  RetroAchievements: the sign-in file and the tallies folder are the app's (`account::share_in`, `share_account`), the pages
  reach the server through Android's HTTPS (`achievements::http::system`). QA builds only: `--features ra-replay` answers
  RetroAchievements from the device (`android/player/src/ra_replay.rs`), as in the player.
- Android Back goes through the Activity. The native input queue passes the key back to Android without emitting
  a second pad press. On the top shelf Back opens Quick settings. Inside a menu it closes one level.
- A dual-screen handheld's second display shows the console deck in a Presentation (`app_android_second.rs`,
  `SecondDisplay.java`, docs/ANDROID-DUAL-SCREEN.md).
- Linux-only settings pages and quick settings rows are hidden (`device::ANDROID_HIDES`); a category left empty is not
  listed. On Linux, `POCKETUI_ANDROID_PROFILE=1` shows the same profile (tests/nav_explorer.rs walks it).
- Android owns sleep: the Linux idle timers are off (`sleep::Sleep::build`).
- Type at the Brick's millimetres, as pocket-ui OS: from the display Android describes (`PocketBase.displayDensity`, read at the
  start and on every configuration change; `type_scale::set_android_display`, docs/DESIGN.md "Android's handheld view").
- Pocket Sync (Settings → System → Pocket Sync, Pocket-to-Pocket sync): the saves are the player's `saves/<key>/`
  (`pocket_sync_layout`, `pocket_sync::Layout::android`); its service listens only while this view is in front
  (`pocket_sync_background` in `android_suspended`). docs/SYNC-OWN.md "Where the saves are".

Build: `scripts/android/build-apk.sh` builds it with the others. By hand (NDK 27, from the repository root):

    CC_aarch64_linux_android=$NDK/bin/aarch64-linux-android26-clang AR_aarch64_linux_android=$NDK/bin/llvm-ar \
    CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDK/bin/aarch64-linux-android26-clang \
    RUSTFLAGS='-C link-arg=-Wl,-z,max-page-size=16384' \
    cargo build --release --target aarch64-linux-android --manifest-path android/handheld/Cargo.toml --example pocket_handheld

Start it by hand: `adb shell am start -n <package>/xyz.pocketui.app.HandheldActivity` (All files access for a test:
`adb shell appops set --uid <package> MANAGE_EXTERNAL_STORAGE allow`).

Ways to start a game (`src/play_route.rs`): our player, a core to download (the Download row on the
game's "Runs on" page), or another emulator app (`launchApp`, `RomProvider`). See docs/ANDROID-MVP.md "Handheld view: Runs on".
The manifest has `RomProvider` with the authority `<package>.roms` (a QA package renames it with its package).
