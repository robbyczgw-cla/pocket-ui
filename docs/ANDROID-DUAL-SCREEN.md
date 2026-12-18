# Two screens on Android

pocket-ui for Android shows the **console deck** ([DUAL-SCREEN.md](DUAL-SCREEN.md)) on the second display of a
dual-screen handheld: the shelf stays where Android puts pocket-ui, the deck goes on the other panel. Everything the deck
paints is the RG DS Plus's code; only the window it paints into is Android's own.

## Which display, and where it sits

Android puts an app and the Home press on its main display (`Display.DEFAULT_DISPLAY`). Devices don't agree on which
panel that is, so `src/second_display.rs` decides from the display list and the device's name, with plain functions the
host tests cover:

| Device | Android's main display | The other display | What pocket-ui does |
|---|---|---|---|
| AYN Thor, Retroid Pocket Duo, Anbernic RG DDS | the upper panel (16:9 or 5:3) | built in, below (4:3 or squarer) | deck below, on by default (`Place::Below`) |
| Two panels of the same shape (Anbernic RG DS) | taken as the upper one | built in, below | deck below, on by default |
| Retroid Dual Screen Add-on on a Mini V2, RP5 or RP6 | the handheld's own panel, below | external USB-C panel, above | no deck yet; when switched on, one-screen games open above (`Place::Above`) |
| Two built-in panels with the main one below (some Pocket DS firmware) | the 4:3 panel, below | built in, above | as the add-on, on by default |
| A TV or monitor on USB-C or HDMI | the handheld | external, at no known place | nothing unless switched on; then the deck on the TV (`Place::Beside`). A 1920x1080 TV on a single-screen Retroid counts as one too when Android measures it larger than a handheld's panel (`second_display::add_on_panel`); Android names the add-on and a TV alike, so a TV whose size Android doesn't report still reads as the add-on |
| One display (phones, the Mini V2 on its own, TV boxes) | | | nothing is made |

- **Built in** means Android lists the panel as `TYPE_INTERNAL`, or names it "Built-in Screen" when it hides the type, or
  the device is a known dual-screen handheld (`second_display::known_dual`).
- **Where** comes from the shapes: on every dual-screen handheld the wider panel is the upper one. Equal shapes: the main
  display is the upper one.
- Private displays (a recorder's, a cast's), switched-off panels and apps' virtual displays are never used.
- Settings → Screen & sound → **Lower screen** shows only while a second display is there. For a built-in panel it is on
  unless switched off (`second_screen_off`); for an external one it is off unless switched on (`second_screen_external`),
  so a handheld docked to a TV keeps the shelf where it is.
- **Lower screen Off hides the console deck, not a game's second screen.** A DS, 3DS or GBA DS game in our player still
  splits onto a built-in second panel (`ds_dual::lower_screen_settings`); on an external panel (Retroid's add-on) the
  split follows the same switch as the deck, because it is off unless switched on there.

The deck on the main display with the shelf above (the add-on's way round) needs the shelf painted into the second
display's window; this build doesn't do that yet.

## The window

`SecondDisplay.java` listens to `DisplayManager` while the view is in front and sends the display list to Rust
(`nativeDisplays`, one line per display: id, name, size, flags, type, state, and `xdpi`, `ydpi`, `densityDpi` from
`getRealMetrics`). `android/handheld/app_android_second.rs`
decides and asks Java for the deck (`secondShow`, `secondHide`).

- The deck is a `Presentation` with one `SurfaceView`. Its surface becomes a `NativeSurface`
  (`NativeSurface::from_window`), and `app_second_screen` paints the deck into it exactly as into the RG DS Plus's second
  window: 180 ms after the selection rests, the start, the pause, the eject.
- The Presentation has `FLAG_NOT_FOCUSABLE`: the pad's keys always stay with the shelf. Touches still come
  (`nativeTouch`) and act as on the RG DS Plus's lower screen (`App::second_touch`): a tap opens the card, never a game.
- Frames go into the surface on the event loop's thread, under a lock that `surfaceDestroyed` waits for, so no frame is
  posted after Android takes the surface back.
- Android ends a Presentation when its display's size changes; it is shown again (at most three times in a row).
- The deck's type follows the lower panel's own density (`second_display::Panel::ppi`, `type_scale::on_second_display`),
  by the same rule as the shelf's type on its panel: the Brick's millimetres, never under the design's sizes. The
  pictures fill the panel, the words don't grow with its pixels: on the Retroid Pocket Duo's 4.5" 1280x960 (about 356
  ppi, coarser than the Brick) they are the design's sizes, a quarter smaller than when they grew with the screen; a
  finer panel paints them larger.

## The pad's focus

The Presentation never takes the pad's keys, but other windows on the second display can: a launcher Android starts on a
display that was just plugged in, or a maker's own lower-screen app while the deck is not up yet. The shelf would then
no longer hear the pad.

- `HandheldActivity.onTopResumedActivityChanged(false)` while the view stays resumed means another display's window took
  the keys. 300 ms later (a game starting is in front by then) `SecondDisplay` reports it (`nativeFocusLost`); the same
  check runs 400 ms after the deck opens.
- `second_display::reclaim` decides: only while the view is resumed, no game is starting or running, the deck covers the
  second display (with Lower screen Off, what is there may be used on purpose), and at most 3 times in 20 s (a device that
  moves the focus on purpose is left alone).
- Taking it back is `ActivityManager.moveTaskToFront` of the view's own task (`REORDER_TASKS`, granted at install), which
  makes its display the focused one again.

## A game

- A on a game plays the start on the deck. On Android the game's Activity waits for it (the same hold as the shelf's own
  start, `App::second_screen_hold`), because the game takes both displays.
- When the desk shows the console, the Cabinet keeps the TV for a home console's game and leaves the hardware below.
  A handheld game's handheld stands only on the desk, the game's picture in its own display: the board above stays
  free, with no TV and no second handheld. The Shelf keeps the game's cover. Both looks restore the console (or the
  handheld on the board) when the desk goes away.
- The built-in player reserves the lower display before the insert ends. The launcher keeps its Presentation until
  the player takes over. On a cold start, the start view (the game's cover, its title and "Starting…" on black,
  `launch_start`) and the calm desk cover the core's first blank pictures; the view fades into the same start view while
  the player's window opens.
  A visible picture, opening the pause menu or a timeout ends the wait. Later fades belong to the game.
- Right before an external emulator app's Activity starts, the deck is dismissed: a DS or 3DS emulator
  (melonDS, DraStic, Azahar) then has both displays to itself.
- `Place::Above`: a one-screen game opens on the upper display (`ActivityOptions.setLaunchDisplayId`) when its Intent
  starts a new task and Android allows the display (`isActivityStartAllowedOnDisplay`). DS and 3DS games always open
  where Android puts them. Should Android refuse the upper display, a game of our player opens on the main display and
  the built-in panel above gets the player's black or paused deck (`LaunchTargets::fallback_player_lower`), as with
  **Lower screen**.
- **Play on (Top screen / Lower screen):** on dual-screen Android handhelds (such as the Retroid Pocket Duo, AYN Thor
  and Anbernic RG DS), single-screen consoles and games offer **Play on** (`play_on`, default **Top screen**) under
  `Options › Picture` in the pause menu, `This game › Picture`, and the console or game `Runs on` page
  (`Settings › Games › Emulators`). Choosing **Lower screen** launches the game directly onto the lower panel via
  `ActivityOptions.setLaunchDisplayId` (`second_display::launch_targets`), both for pocket-ui's built-in
  `PlayerActivity` (in its own task so it gets native display refresh rate, `scaled_layout::set_step`, pause menu,
  shaders, touch and gamepad focus on the lower panel) and, as a start preference only, for external emulator apps
  (such as Dolphin, DuckStation, PPSSPP and RetroArch). Before launch, `SecondDisplay.handOff` dismisses the shelf's
  console deck Presentation so it never overlaps the game. While our player plays below, the upper display
  (`HandheldActivity`) stays calm pure black and never steals gamepad focus. When the player quits, `PlayerActivity`
  returns focus to `HandheldActivity` on the main display and the console deck reopens below.
- **What pocket-ui controls for an external emulator app:** only where Android starts it. The app's own window may move
  itself, open a second window, or end without telling pocket-ui, so there is no session to follow: the shelf does not
  stay dark for it, and the shelf on the other panel stays usable while it plays. The dark upper display and the
  return of focus belong to pocket-ui's own player only. If the lower display is disconnected or Android refuses the launch display,
  the game falls back safely to the main display. Dual-screen split systems (`nds`, `ndsiware`, `3ds` and GBA running on
  `gba_ds`) always keep split-screen mode and hide **Play on**; the option is also hidden on single-screen Android
  devices, TVs and Linux.
- The view going to the background dismisses the deck; coming back lists the displays again and the deck returns.

### In our player

A game in pocket-ui's own player (`PlayerActivity`, the `:player` process) owns the second display through one single
`Presentation` (`PlayerSecond.java`, never two competing windows), combining one-screen lower-deck mode
(`src/lower_deck.rs`, `android/player/src/player_lower.rs`) and split DS rendering (`src/ds_dual.rs`,
`android/player/src/player_dual.rs`):

| The game | Playing | Pause menu (main page) | Pause menu (other pages) |
|---|---|---|---|
| One-screen game (built-in lower panel) | black (OLED pixels off: no light, no wear, no Android launcher) | paused deck: the game in its console, a large Continue card (tap resumes) and the first four save slots with their saved pictures (tap: load a slot that holds a save, save into an empty one) | the calm deck (the game in its console, its name), no controls |
| DS or GBA DS game (built-in lower panel) | lower screen (DS touch screen at 60 Hz with stylus, or GBA DS map/HUD screen at 60 Hz) | the lower screen dimmed, the deck's controls over it: Continue, the four slots and **Swap screens** (tap swaps the two screens' displays) | the lower screen dimmed, no controls |
| DS or GBA DS game (panel above, add-on) | upper screen on the add-on; lower screen on handheld (stylus touch on DS only) | upper screen stays on the add-on | upper screen stays on the add-on |
| One-screen game, While playing Console desk (built-in lower panel) | the companion deck (`Shows::PlayDeck`, `companion_deck`): the first four save slots, Fast-forward, Screenshot, Mute, Pause menu and Screen off (black; a tap on black brings the deck back), with tabs for the game's reading and its live achievements | paused deck as above | the calm deck |
| One-screen game, While playing Manual & notes (built-in lower panel) | the game's page (`Shows::PlayManual`): its manual, map, box back or note, else the desk; the tiles under it | paused deck as above; Continue goes back to the page that was open | the calm deck |
| One-screen game, Lower screen Off (built-in lower panel) | black | black | black |
| DS, 3DS or GBA DS game, Lower screen Off (built-in panel) | the game's second screen as with Lower screen on (Off hides the console deck only) | as with Lower screen on | as with Lower screen on |
| One-screen game on the main display, built-in panel above (`Place::Above`, Play on Lower screen) | the panel above black, as a panel below is (`second_display::other_panel_mode`) | paused deck on the panel above | the calm deck |

- **While playing** (Settings › Screen & sound › While playing, `lower_deck::LowerPlayMode`, Android with a built-in
  panel and Lower screen on: `second_display::lower_play_available`): Off keeps the panel black while playing (`deck`);
  Console desk is `play_deck`, Manual & notes `play_manual` (`lower_deck::Mode`). Lower screen Off overrides it
  (`dark`), and a DS, 3DS or GBA DS split never gets it (`launch_targets` hands the split While playing Off). Under the
  pause every mode shows the paused deck alike (`lower_deck::shows`); taps on the desk, its tiles, a page or black are
  the lower screen's own (`LowerManualView`) and never reach `nativeLowerTap` (no pause, Continue or slot), which acts only under the pause
  menu's main page anyway. The view hands over the game's reading with the start (`lower_reading::gather`, all from the
  card, nothing fetched; `HandheldActivity.secondPlayerReading`, then the launch's extras `lowerManual` (a folder of
  page pictures `001.jpg`… or a PDF), `lowerBoxBack`, `lowerNote`, `lowerTitle`, `lowerInfo`, `lowerControls`,
  `lowerAchievements`, `lowerMap`, the theme's `lowerBg`/`lowerFg`/`lowerAccent` and the translated `lowerLabels`). A
  map is `maps/<system>/<stem>.{png,jpg,jpeg,webp}`: the player's own picture, or ScreenScraper's `maps` medium fetched
  on a thread of its own at the start when the index lists one (`screenscraper::manual::fetch_map`, never waited for:
  it shows from the next start). While playing, the lower screen is `LowerManualView` (made by `PlayerSecond` once
  the paused deck's file is read): the calm desk with a tile for each thing to read and Screen off, the manual (page
  pictures or a PDF through `PdfRenderer`, turned and zoomed by touch), the map, the box back, the Guide and the
  achievements, in the translated words. It hides under the pause and comes back on Continue with the same tab, page
  and zoom; the window's end closes its PDF, worker thread and pictures. Its rules run on the JVM in
  `scripts/android/test/lower-manual-pager.sh`.
- **The companion deck** (`src/companion_deck.rs`, `android/player/src/player_lower.rs`): the home of the companion
  while a one-screen game plays (Console desk starts on it; Manual & notes starts on the reading and comes back to it).
  The player paints it on its GL thread at the lower panel's own size and type (`type_scale::on_second_display` with the
  panel's `xdpi`/`ydpi`/`densityDpi`, handed over by `nativeCompanionOpen`), only when what it shows changed: Fast
  forward or Mute turned, the slots' files changed (looked at every 500 ms, `lower_deck::slot_fingerprint`), the
  session's achievements file changed, a button lit or its answer timed out. `nativeLowerState` then sets `0x20`
  (`PlayerSecond.COMPANION`), and `PlayerSecond` reads the pixels (`nativeCompanionPixels`) on a thread of its own and
  hands them to `LowerManualView`, which shows them 1:1 where its desk would be.
  - **Places:** the tabs (Deck, the game's first reading tab, Achievements while the game has RetroAchievements) and
    Screen off on top; four slot cards (the save's own picture, `slots::own_preview`, and when it was saved) with Save
    and Load; Fast forward, Screenshot, Mute and Pause menu below; one line for what the last tap did. Every place is at
    least 9 mm and 48 dp in both directions (`companion_deck::touch_px`; 126 px on the Retroid Pocket Duo's 1280x960
    panel), and a tap finds the nearest place within a quarter of that (`Layout::hit_at`).
  - **Taps** go to the GL thread (`nativeCompanionTap`) and act through the player's own functions:
    `companion_deck::decide`, then `Player::companion_save` / `companion_load` (the pause menu's Save and Load on that
    slot, refused while `slot_policy` forbids slots: Hardcore, a core without states, Kids mode, a recovery), the
    hotkey's Fast-forward toggle (`Speed::toggle_fast_forward`, its badge above included), the pause menu's Screenshot,
    Mute (the game's samples replaced by silence of the same length, so the sound keeps its pace) and the pause.
    Save into an empty slot acts at once. Load, and Save over a save, light first and act only on a second tap within
    `ARM_FOR` (4 s) on the slots as they were when it lit (their fingerprint); a slot that changed in between lights
    again. The tab for the reading and Screen off answer Java (`LowerManualView.companionAnswer`).
  - **Achievements** come from the session's own list file (`achievements/running.json`, which it rewrites on unlocks,
    progress and when asked: opening the tab asks once, `menu_opened`), read again only when the file changed. No
    request is made for the deck. Without an account signed in there is no session and no tab; while the session looks
    the game up, the page says so (`Snapshot::state_text`). The list shows what is still to earn first, a page at a
    time, with Up and Down beside it.
  - DS, 3DS and GBA DS games never get it: `nativeCompanionOpen` refuses them, and `PlayerSecond.show` keeps their play
    codes at 0, so the panel stays the game's second screen.
- **Which display:** `second_display::player_lower` gives our player the paused deck (or black when Lower screen is Off)
  for a built-in panel below the shelf (`Place::Below`), and `launch_targets` the same for a built-in panel above when the
  one-screen game stays on the main display below: one rule (`other_panel_mode`) for the panel without the game in every
  layout. Where the game opens on the other panel, the shelf's own display stays dark while it plays. The view names the display, the mode (`dark`, `deck`, `play_deck` or `play_manual`) and the
  picture's file in the launch's extras (`lowerDisplay`, `lowerMode`, `lowerPicture`, set by `SecondDisplay.handOff`).
  For DS games, `PlayerSecond` also listens to `DisplayManager` and asks `ds_dual::second_display` (supporting both
  `Place::Below` and `Place::Above` add-ons, and returning cleanly to one screen on unplug).
- **The paused deck (Variant B's calm pause with Variant C's slots):** the player is another library in another process
  and cannot paint the deck. When A starts a game of ours, the view paints the paused deck once more at the lower
  display's size (`console_deck::pause_layout`): the game's console with the game in its slot under a soft light, its
  name and play line, and the controls' window at the foot: the Continue card (9 mm high at least where the panel's
  density is known, `console_deck::TOUCH_MM`), "Save slots" over a row of the first four slot cards (each painted empty,
  "Slot 1" to "Slot 4" under it), and for a DS game Swap screens beside the caption. Retro paints every card as its pixel
  window (`retro::frame`), Continue as its selection bar with its pixel icon. It goes calm, with the controls, and (DS)
  with Swap screens too, into `lower-pause.deck` in the app's files (`App::second_pause_picture`, `lower_deck::Picture`,
  "PUILOW04": a header with the size and seventeen rectangles (Continue, the controls' patch, Swap screens, its patch, the
  four slots, their pictures' places, their filled-slot label patches, the playing desk), the calm picture, then only the
  pixels the controls change, those Swap screens changes and each filled label's, then the playing desk whole; little
  endian, 0xAARRGGBB). The playing desk (`Scene::Desk`, `lower_deck::desk_size`: the display's width, 72 % of its
  height) is what the companion shows over its tiles while the game runs: the warm table at rest with the console large
  on it (`console_deck::layout_desk`), no info card and no play line. Java reads the pixels on a thread of its own; Rust reads only the header,
  through the one reader that takes exactly the format's header (`LowerDeck::open`, `Picture::read_header`; the
  snapshots read it the same way). A missing or broken file keeps the display black (or keeps the DS surface visible
  under pause).
- **The slots' pictures:** the deck was painted when the game started; the slots change while it runs. When the controls
  come up, and again whenever a slot changed (`LowerDeck::state` compares `lower_deck::slot_fingerprint`, which slot
  holds a save and when it was written, and sets `SLOTS_CHANGED`), Java asks `nativeLowerSlots` for the first four
  slots (`slot_snapshot`: their fingerprint, then `slot_lines`: each save's own picture, `slots::own_preview`, as the
  pause menu shows it, "-" for a save without one or with only an older save's picture left, empty for an empty slot),
  reads the pictures on a thread of its own and shows the four as one snapshot on the UI thread (an older answer that
  finishes later is dropped). Each is drawn whole and centred, black around it, into its slot's place. An empty slot
  keeps the "Empty" it was painted with. A tap hands the snapshot's fingerprint back: on slots that changed since, a
  slot tap does nothing and the new slots show (`lower_deck::slot_tap`). `Picture::composed` is the same rule in Rust, for the
  snapshots and the tests.
- **One Presentation, clean layering:** inside `PlayerSecond.Window`, a `FrameLayout` holds the DS `SurfaceView` (only
  when a DS split is active) underneath the `Deck` view. While a DS game plays (`shows == 0`), `Deck` is `View.GONE` so
  the 60 Hz EGL surface and stylus touches pass straight through. Opening the pause menu sets `Deck` to `View.VISIBLE`
  (fading in over 140 ms): its background is clear over the DS surface, which shows through dimmed (`lower_deck::DIM`),
  with only the controls' patch and Swap screens over it, so where the game stands stays in sight; taps go to
  `nativeLowerTap`. Resuming immediately sets `Deck` back to `View.GONE` without tearing down the EGL surface. For
  one-screen games, no `SurfaceView` is created and `Deck` paints solid black while playing.
- **What shows when:** after each frame on the GL thread `nativeLowerState` asks `lower_deck::LowerDeck::state` (paused,
  the menu's main page in front, the slots' fingerprint) and Java is told only when that changed. A tap goes to
  `nativeLowerTap` (`LowerDeck::tap_at`: the control under the finger, with a thumb's slack around each, the nearer one
  where two are near), only while the main page is in front, and does exactly what the menu does (`lower_deck::tapped`):
  Continue resumes (`Player::pause(false)`); a slot that holds a save loads it and an empty one saves there
  (`lower_deck::slot_action`, `Player::lower_slot`: the menu's own Load and Save on that slot, Hardcore's refusal, the
  messages and the game going on after it worked included; a tap never writes over a save); Swap screens turns a split
  DS game's two screens round as its layout button does (`Player::swap_screens`), and is only painted and only answers
  while the game is split.
- **Focus:** the Presentation has `FLAG_NOT_FOCUSABLE`, so a tap or stylus stroke never takes the pad's keys from the
  game. Should another display's window take them while the game stays resumed, `PlayerSecond.topResumed` brings the
  game's task to the front 300 ms later, at most 3 times in 20 s, by the same rule as the shelf's.
- **No flash between the two:** when A starts a game of ours, the deck (faded to black by then) stays up until the view
  stops, instead of going before the player's Activity is there (`keepForPlayer`; at most 5 s when the player never
  comes). The player shows its Presentation in `onStart` and dismisses it in `onStop`; coming back, the view's deck opens
  in its `onStart`, before the player's stops, black at first, and plays the eject up from black.

## DS and GBA DS games in pocket-ui's own player

A DS game (DSperate, melonDS DS) or a Game Boy Advance game running on **GBA DS** (`gba_ds`, chosen under Settings › Games › Emulators › Game Boy Advance › Runs on or per game under Options › Runs on) uses both displays: the upper screen on the upper display, and the lower screen (DS touch screen or GBA DS maps, inventory, Pokédex and status) on the lower display. The rules are plain functions in `src/ds_dual.rs` (`ds_dual::supports`, `ds_dual::stacked_for`); the Android side is the unified `PlayerSecond.java` and `android/player/src/player_dual.rs`.

- **Which display:** `PlayerSecond` reads the display list itself (the same table as `SecondDisplay`) and decides with
  `second_display::pick` (`ds_dual::second_display`). A built-in panel below or above the main one splits the game while
  Settings → Screen & sound → Lower screen is on for it (handed to the player with the start). A TV or monitor at no
  known place never does. With a panel above (Retroid's add-on) the handheld's own touch panel keeps the lower screen.
  With Lower screen Off on a built-in lower panel, both screens stay on the upper display and `PlayerSecond` keeps the
  lower panel black.
- **Layout:** while split, the core stacks its screens with no gap (`dsperate_screen_layout=top-bottom`; melonDS DS
  `melonds_screen_layout1=top-bottom`, `melonds_screen_gap=0`, one layout to cycle through; GBA DS
  `gbads_screens=game_top`, `gbads_views=disabled`). Only the running core is told: the player's saved options never
  change, and the player's own values come back when the second display goes. A state that brings its own layout, or a
  change on the Options page, is turned back at the next frame (`ds_dual::Override`).
- **Frame shapes:** DS cores emit 2:3 stacked frames (`256x384` or integer multiples, two 4:3 halves). GBA DS emits
  3:4 stacked frames (`480x640`, two 3:2 halves at 2x GBA resolution, with no gap). Any non-stacked frame (such as a
  plain `240x160` single-screen GBA frame or a side-by-side layout) stays on the main display with the lower display
  black (`ds_dual::stacked_for`).
- **Layout button:** on DS, a tap swaps what the two displays show (the core keeps its layout); held, it does nothing
  while split. On both DS and GBA DS, tapping **Swap screens** on the paused deck swaps the two displays.
- **Picture:** the main display places one screen with the Picture page's choices. The whole frame is drawn twice
  the picture's height and a scissor cuts off the other half, so every Look (including LCD grid and GBA colours) stays
  on the game's pixels. The lower display shows its half as large as it fits, centred, black around it: on the Retroid
  Pocket Duo's 1280x960 panel, DS fills it (5x) and GBA DS fits 1280x853 with 53 px black bands above and below; on the
  AYN Thor's 1240x1080 panel, DS keeps bands of 75 px above and below. When a Screen frame is enabled in Options › Picture,
  the main display draws the console's Top-Lid frame (`bezel::Style::TopLid`) in the borders around the active screen with
  no centre hinge, matching both live play and the Options › Picture preview. A frame
  that isn't the two screens stacked shows whole above and black below. `Options › Picture` (live preview and 1:1 loupe)
  and `Options › Zoom` use the same `ds_dual::main_screen_geometry` crop, so they always preview the single active screen
  rather than both stacked screens or the seam between them, and update when Swap screens flips displays.
- **Rendering:** `PlayerSecond`'s `Presentation` holds the `SurfaceView` underneath the pause-deck view; its surface
  becomes an EGL window surface of the player's own GL context (same config). Each frame, after the main display's
  picture and before the core may write its next one (`hw_render::after_sampling`), the player makes the lower surface
  current, draws, swaps it and makes the main surface current again for GLSurfaceView's swap. The lower surface swaps
  with interval 0: only the main display's swap paces the game, so a 120 Hz panel above a 60 Hz one never halves the
  frame rate. The lower surface votes 60 Hz (`Surface.setFrameRate`, API 30+). `surfaceDestroyed` returns once a frame
  being drawn into it has ended.
- **Losing the lower surface:** the main display leaves the other screen to the lower one only while that surface
  can be drawn into (`ds_dual::shown_split_for`, `player_dual::ready`: there, made by EGL, its last frame drawn). While
  it is gone (sleep, the Presentation made anew) or EGL refuses it, the main display shows the whole stacked frame, both
  screens, and goes back to its half once the surface is drawn again. EGL tries a refused surface again after 2 s, or at
  once when Java reports it changed. Every surface has a generation: Java hands it back with its touches and when it
  goes, so a late callback of an old surface never frees the new one. When the surface goes, a stylus it held lets go
  (`ds_dual::lower_touch`, an UP that comes afterwards too) and a frame is drawn, also under the pause. Should the main
  surface not become current again after the lower one was drawn, the player ends as for any lost context.
- **Touch:** stylus touch is active for Nintendo DS games only (`self.system == "nds"`). A finger on the display that
  shows the DS's lower screen is the stylus while playing. It goes to the centre of the DS pixel under it, in the lower
  half of the pointer's range, which both DS cores read the same way. A finger that comes down on the black around the
  picture presses nothing; a stroke that slides off stays on the nearest edge. Fingers on the display that shows the
  DS's upper screen are never the stylus there (they still reveal the touch pad and open the pause pill). GBA DS games
  ignore gameplay touch on the lower panel. Under the pause menu on a built-in lower panel, the paused deck receives
  taps for both DS and GBA DS: Continue resumes straight back into the game, a slot loads or saves, Swap screens swaps.
- **Lifecycle:** the Presentation follows the player (shown at `onStart`, dismissed at `onStop`), and the display
  listener re-decides on every change: a display that goes, or Lower screen Off, puts the game back on one screen with
  the player's own layout.
- The log says what happened: `adb logcat -s PocketMvp | grep 'ds split'`.

## Testing without a dual-screen device

- `adb shell setprop debug.pocketui.second builtin-below` makes the second display count as a built-in panel below the
  shelf, `builtin-above` above it (an emulator's extra display or a developer-options overlay display standing in for a
  real panel). `adb shell setprop debug.pocketui.second ""` clears it; the view reads it each time the display list changes.
- `adb logcat -s PocketHandheld | grep 'second display'` shows the list (with each display's ppi), what was found and
  what was done, and when the pad's focus was taken back.
- `adb shell input -d <display> tap <x> <y>` taps a display; `adb shell dumpsys window | grep mTopFocusedDisplayId` shows
  which display has the pad's keys.
- `adb logcat -s PocketMvp | grep 'lower display'` shows the player's lower display: which display, the mode, a tap on
  Continue, a slot or Swap screens, the pad's focus taken back.
- Snapshots: `--snapshot second:companion:<system>:<name>[:achievements|:achievements-loading|:lit|:on|:hardcore|:off|:bare]`
  is the companion deck as the player paints it for that game (its slots as they are, `POCKETUI_STATES`), at the
  snapshot's size with the lower panel's density (`POCKETUI_ANDROID_SECOND_DISPLAY`).
  `--snapshot second:lower:<system>:<name>[:continue[:swap]]` is the player's paused deck read back from the
  file the view writes, drawn as the player draws it (`Picture::composed`): the game's slots as they are
  (`POCKETUI_STATES`), and with `swap` over the split DS game's lower screen (`POCKETUI_SNAPSHOT_DS_LOWER=<png>`). `--snapshot second:game:<system>:<name>` with `POCKETUI_ANDROID_PROFILE=1`,
  `POCKETUI_ANDROID_SECOND_DISPLAY=355.6,355.6,360` (the Duo's lower panel) and `POCKETUI_SNAPSHOT_SIZE=1280x960`
  (`tests/second_screen.rs`).
