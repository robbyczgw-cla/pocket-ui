# pocket-ui on Android TV and Google TV (TV mode)

Status (2026-12-03, branch `android-tv-mode`): **v1, tested in the Android TV 14 emulator at 1920x1080** (Air, AVD
`PocketTV1080`, `system-images;android-34;android-tv;arm64-v8a`). No real TV box yet. The spec this follows is the design review's
(`notes/android-idea2-tv-mode-neon.md` in the review folder); what v1 leaves for later is at the end.

The APK is the same one: a TV lists it, opens it in the Handheld view, and the view runs in **TV mode** while Android says
it is on a television. Nothing changes on a handheld or a phone.

## What a TV gets

| Piece | Where | What |
|---|---|---|
| Listed on the TV | `android/AndroidManifest.xml` | A `LEANBACK_LAUNCHER` entry on `PocketActivity`, `android:banner="@drawable/tv_banner"` (320x180 at xhdpi), and `touchscreen`, `leanback`, `gamepad` as `required="false"`, so one APK installs everywhere. Guard: `tests/android_resources.rs` `a_tv_lists_the_app_with_its_banner_and_asks_for_no_touch_screen` |
| Opens the Handheld view | `PocketActivity.fromLauncher` | Android TV's apps row starts it with `CATEGORY_LEANBACK_LAUNCHER`; it routes like the phone's launcher (the Handheld view on the first start) |
| TV mode on | `Tv.isTelevision` (Java), `HandheldActivity.isTelevision` → `pocket_ui::tv_mode::set` in `android_main` | `UiModeManager` says television, or the device has the leanback or television feature. Logged as `tv: Android says television …` |
| Safe area | `tv_mode::safe_size`, `main.rs` `page_size`, `native_surface.rs`, `rgbx::canvas_to_rgbx_at` | Every page is laid out on the inner 90 % (5 % margin on each edge, Android TV's design guide): 1728x972 on a 1080p TV, still 16:9 and still a wide page (`type_scale::WIDE_FROM`). The surface's buffers stay the window's size; the canvas goes in the middle and its edge pixels are drawn out to the screen's edge, so a page's background reaches the edge and a TV that cuts its picture's edge (overscan) cuts nothing of a page. No page changed for it. `POCKETUI_TV_SAFE=0` (0 to 10) for a TV that shows its whole picture |
| Larger small type | `type_scale::sized_px` | The Brick's floor (`brick_base`) on a TV too: a note's 18 to 21 px are 4 px larger, 22 to 28 3 px, 29 to 31 up to 32. Android TV's own smallest size is 12 sp (24 px at 1080p); from three metres the 18 px notes were under it. Every page was already fitted to this floor on the Brick |
| Remote keys | `app_android.rs` `android_window_event`, `tv_mode::remote_button` | D-pad as before; OK (`DPAD_CENTER` 23, Enter 66) is A; Back is B (the Activity's `nativeBack`); Menu and Info are X; Play/Pause is START; channel and track keys are L1/R1; Guide is HOME. A pad's buttons stay a pad's |
| Held OK | `tv_mode::Hold`, `app_tv.rs` | OK held (Android's long press: its first key repeat, or a release after 500 ms) opens **More actions**, a sheet of every key the hint bar on screen names that a remote lacks (X Details, START Settings, Y, the shoulders …) plus Quick settings; Up/Down choose, OK presses that button for the page under it, Back closes. A short OK is A on release; OK always confirms, whatever Settings → Buttons → Button layout makes of a pad's A |
| Hint bar | `kit::paint_bar`, `tv_mode::bar_for_remote` | Every bar is noted for the sheet (`note_bar`, TV mode only). While a remote is in use (its last key was OK, Enter or a media key, not a pad button 96 to 110) a bar that names a key the remote lacks shows **Hold OK More** in HOME's place (or first), ranked like HOME; what it pushes out is in the sheet |
| What a TV doesn't need | `tv_mode::TV_HIDES`, `system_ctl::brightness_available`, `main.rs` `home_app_row` | No Brightness (quick settings, Screen & sound), no Settings → System → Home app (Google TV keeps its own Home screen), no Run in background and no View (the Mobile view is for touch); the first start skips "Your handheld" |
| Volume | `app_android.rs` `attach` | Vol± stay Android TV's (the TV or sound bar over HDMI-CEC) instead of the app's level bar |
| The player | `PlayerActivity` (`hasGamepad`, the controllers' callback, the window insets, `dispatchKeyEvent`) | Never the touch controls on a TV, also after its last pad is gone; the game and the pause menu keep the same 5 % from the edges (the safe insets and, for the menu, the cut-out insets `player.rs` `menu_view` reads); Vol± stay Android TV's |
| All files access | `HandheldActivity.askFilesAccess` | Android TV builds without either All files page no longer close the app; the view stays on its "Read your games" sheet (grant it with `adb shell appops set --uid <package> MANAGE_EXTERNAL_STORAGE allow`) |

**4K:** Android TV boxes give apps a 1920x1080 window and scale it themselves. A 3840x2160 window is laid out on 1920x1080
and scaled by whole pixels already (`scaled_layout::logical_size_for`); the safe area then takes 192x108.

**Snapshots:** `POCKETUI_TV=1 POCKETUI_SNAPSHOT_SIZE=1920x1080 pocket-ui --snapshot <state> out.png` paints a state as a
TV lays it out (the safe area's 1728x972); `--snapshot tv-sheet` shows the sheet over the shelf.

**The banner** (`android/res/drawable-xhdpi/tv_banner.png`) is the boot screen's mark: `pocket-splash --snapshot s.png
--size 960x540 --motion off --at 3`, the middle 400x225 cut out, scaled to 320x180 (Lanczos) and its black made the warm charcoal #26211D (`convert -fuzz 6% -fill "#26211D" -opaque black`), so the tile stands out on a black TV screen.

## Testing in the emulator

The v1 run used the Android TV 14 image (`system-images;android-34;android-tv;arm64-v8a`, removed from the Air after the run to keep its disk free: fetch it again from Google's `sys-img/android-tv/arm64-v8a-34_r03.zip` into `~/Library/Android/sdk/system-images/android-34/android-tv/arm64-v8a`; its
`system.img` unpacks to 8 GB of mostly zeros: rewritten sparse it takes 1.3 GB) and an AVD `PocketTV1080` made by hand (1920x1080,
320 dpi, D-pad, no touch). Start it headless on its own port (`emulator -avd PocketTV1080 -port 5596 -no-window -no-audio
-no-snapshot`), install a QA copy beside nothing else, and press the remote with `adb shell input keyevent 19 20 21 22 23 4`
(`input keyevent --longpress 23` holds OK). The handheld view needs All files access: grant it with `appops` (above).

## Next

In order of what a player notices most:

1. **A handheld on a TV (HDMI or USB-C out):** a `DisplayManager` listener (and the HDMI audio output as a second sign)
   turns TV mode on while a picture goes to a TV, shows the Cabinet look there without changing the handheld's own
   choice, and seats a Bluetooth or USB pad as player 1 before the built-in one.
2. **Playing with the remote alone:** OK as the game's A in the player, and a calm "Connect a controller to play" line
   when no pad is there.
3. **Remote-only hints:** hide the L1/R1/L2 badges while a remote is in use (Settings' category strip, the first start's
   "L2 Aa"; Up then Left/Right already switches categories), and show held OK's Quick settings row without the HOME key
   cap, which a remote user may take for the remote's own Home key.
4. **A setting for the safe area** (Off, 3 %, 5 %) if TVs that show their whole picture ask for it.
5. **Looks from three metres (design review, 03.12.):** a lighter dark sheet surface (#1A1816) with a clearer edge, a deeper
   scrim behind the player's pause menu, the faint grey subtitles about 15 % brighter, 16 px more between the game box
   and the hint bar on the game's details.
6. Android TV's home screen rows (Continue, recent games) and voice search.
7. 32-bit TV sticks (`armeabi-v7a`): the APK is arm64 only.
