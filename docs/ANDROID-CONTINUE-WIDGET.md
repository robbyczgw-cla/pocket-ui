# Continue on Android's home screen

pocket-ui for Android (the handheld view) puts the games Continue would start on the home screen, three ways (user side:
[docs/user/continue.md](user/continue.md#from-your-android-launcher)):

- **The widget** `ContinueWidget` (an `AppWidgetProvider` in the app's main process): the first game in its case, its name,
  its console and what a tap does. Small (`res/layout/continue_widget_small.xml`, 2×2) or wide
  (`continue_widget_wide.xml`, from 220 dp); Android 12+ gets both in one `RemoteViews(Map<SizeF, RemoteViews>)` and the
  launcher picks, before it the width in the widget's options decides. No game: `continue_widget_empty.xml`, pocket-ui's
  mark and "Nothing to continue yet"; a tap opens pocket-ui as its icon
  does. `widgetCategory` is `home_screen` only: never on the lock screen.
- **App shortcuts** (a long press on the icon): up to four, newest first, each with its case as an adaptive icon
  (`ShortcutManager.setDynamicShortcuts`). A pinned shortcut whose game left the list is disabled with a line saying so.
- **The Quick Settings tile** `ContinueTile`: starts the first game; its subtitle (Android 10+) names the game, except
  while the device is locked ("Unlock to continue", and a tap unlocks first); the name is cleared when the shade closes, so
  it never waits there for the lock screen. A tap starts the game the tile showed; gone from the list since, pocket-ui opens. Android 14+ gets a `PendingIntent`.

## The list

The handheld view writes it, the Java side only reads it.

- `App::continue_feed_write` (`android/handheld/app_android.rs`) runs in `android_suspended`, as the view goes behind
  Home or a game: that is when the home screen comes next, and the window is gone, so painting the cases costs no frame.
  The player writes `android-playing.json` after the core loads. For an external app, the view writes it after Android
  accepts the handoff. A pending launch cannot become Continue on a cold start.
  The games are `continue_feed::games`: the confirmed running game first, then the recent games
  the shelf shows (`recent_visible`: hidden systems and games, missing files out), with Kids Mode on only `kids.cfg.games` (see Kids Mode below), at
  most four.
- Each game's case is the shelf's (`media::front` through `continue_feed::case_pic`): its box art (the switcher's, own
  cover else the EmulationStation gamelist's picture) in its console's case, or the home-made case with its name written
  on. 280 px high (`CASE_H`), and the shortcut icon 192×192 with the whole case (corners too) inside a 96 px circle, clear of what a round mask keeps, box-filtered, on the
  widget's dark (`icon_pic`). A picture's name hashes the game, its title, its cover file and date and the shelf scale,
  so an unchanged case is not painted again and the widget never reads a half-written picture.
- It also runs on `Focused(false)` (the shade pulled down over the view, whose tile reads the list): a change made a moment
  ago (a game hidden) is what the tile shows.
- The App reads what the cases need (names, the covers' places, the moments) and `continue_feed::publish` does the rest on
  a thread, one at a time and the newest last (an older list never ends on disk after a newer one). `continue_feed::make`
  paints the missing cases (a `Text` is made only then), `write` puts the PNGs and then
  `files/handheld/continue/feed.json` (atomic) and removes pictures the list doesn't name. When the list changed (or
  `shortcuts-pending` is there, below) the view calls `HandheldActivity.continueChanged`, which draws every placed widget
  and sets the shortcuts (`ContinueWidget.refresh`). The tile reads the list each time the shade opens.
- Shortcuts (`ContinueWidget.shortcuts`): what left the list goes first, with calls Android never rate-limits (dynamic ones
  removed, a pinned one disabled; with Kids Mode on a pinned one also gets pocket-ui's name and icon instead of the game's). When
  Android makes the new set wait (rate limit), `continue/shortcuts-pending` is left and the next list is handed over again.
  Shortcut ids are a SHA-256 of the path.
- Each game says what a tap does (`continue_feed::Action`): `continue` only for a game with a moment in our player
  (`is_frozen_path`), `play` otherwise (another emulator app may resume by itself; we can't tell, so we don't promise it),
  `open` for an Android game. The wide widget's label is "Saved moment" or "Last played" by it, its button says the action.
- Kids Mode: Android has none (`device::ANDROID_HIDES`; `app_kids.rs` turns a `kids.json` with `on` off at the start, RG556
  03.12.2026), so players are promised nothing about it. The code still filters by it, should the mode come to Android: the
  view writes only `kids.cfg.games` while it is on, and `ContinueFeed.read` applies `kids.json` (`on`, `games`) on every
  read; the strings `continue_empty_kids` are for that case. Checked by hand on the RG556 with a `kids.json` set on: the
  tile showed only the picked game.
- `ContinueFeed.java` reads the list (JVM test `scripts/android/test/ContinueFeedTest.java`, run by
  `java-reader-rule.sh`): a missing, broken or other version's list is empty (the empty state, never a gap); picture names
  must be `case-<hex>.png`/`icon-<hex>.png`, so no path leaves the folder.

## A tap

The intent is `xyz.pocketui.app.CONTINUE` with the game's path (`ContinueFeed.EXTRA_PATH`), to `ContinueStart` first: a
window-less Activity in the main process (no history, not in Recents). Each game's intent has its own data
(`pocketui-continue:<shortcut id>`), so its PendingIntent is its own and a card drawn for one game never starts another.

- `ContinueStart`: a path not on the list (a stale shortcut, another app's intent), or whose file is gone, opens pocket-ui as its icon does, and
  whatever runs there stays; the game our player has now (`android-playing.json`, the player on top of the view's task)
  brings that task to the front, the game goes on; any other listed game goes to `HandheldActivity` with the path
  (going there directly would close a running player above it: `HandheldActivity` is `singleTask`).
- `HandheldActivity.noteContinue` keeps it (in `onCreate` only without saved state, and in `onNewIntent`); one Android
  replays from Recents (`FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY`) starts nothing (`ContinueFeed.asked`).
- The view takes it once (`takeContinue`) in `android_resumed`, and on `Focused(true)` for the tile pulled down over the
  view (after the way back from an emulator app, which takes it itself). `App::continue_from_home_screen` checks the path against the list it would offer now (`continue_feed::pick`):
  only a game on it starts, through `App::launch`, the same way as Continue on the shelf (its route: our player, an
  emulator app with `RunningGame`'s way back, an Android game's app; the start's scene). Any other path (the Activity is
  exported, any app can send one) starts nothing. A game the widget showed that
  can't start now (deleted, card out, hidden) leaves the shelf with "<game> isn't on your shelf right now."
- Back from a game when the tap came (an emulator app's game, then the widget): the game the tap names starts instead of
  the way back's scene; one that can't start leaves the way back as it was.

## Building

`scripts/android/build-apk.sh` makes `R.java` with `aapt package -m -J` before `javac` (the widget's layouts and strings);
the strings are in `android/res/values*/strings.xml` for every language of the app.

## Tests

- Rust: `android_handheld::continue_feed::tests` (Linux): the order and the cap, the game that runs first, Kids Mode's
  picks, a tap only for a listed game, the shelf's note, the write and the pictures' names, and the cases and icons
  painted for cartridge, disc and DVD cases with and without box art.
- JVM: `ContinueFeedTest` (above).
- Emulator smoke (Air, Android 15): the widget empty, after a game small and wide, the shortcuts, a tap cold and warm.
- Emulator smoke done 03.12.2026 (Air, Android 15, Pixel launcher, German): empty state in the picker and on the home
  screen, small and wide after a game, two shortcuts with their cases, a warm tap back into the running player, a tap from
  the background and a cold tap (no task, no process) starting the game, a shortcut switching games, spoofed paths
  refused by `ContinueStart` and by the view.
- RG556 device test 03.12.2026 (Android 13, Launcher3 landscape): empty state, the cases after a game, warm and cold taps,
  shortcuts, the tile, Dolphin warm and cold. It found the cold-tap way back from an emulator app (`back_from_app`) and the
  wide card's empty top (the ledge is now part of the case picture, centred), both fixed.
- Open: the Mini V2 with its pad.
- Known limits: an app may still start the exported `HandheldActivity` directly, as before this feature;
  the tile's subtitle may stay cached by SystemUI when its process dies with the shade open; at 200 % font size the
  smallest empty card can clip its second line.
