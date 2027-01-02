# Storage

On pocket-ui for Android, **Hidden games** sits directly under Settings → Games → **Hidden games** so you can restore
hidden titles without looking under Storage. The rest of this page is about pocket-ui OS and the TrimUI Brick.

Settings → System → **Storage** gives you a single breakdown of everything on your SD card and how much room it takes.
Sizes calculate in the background whenever you open the page ("Counting…" on your first visit; after that, cached numbers
appear immediately with a quiet "Updating…" beside the title while fresh totals load, catching anything copied over File
sharing). Totals refresh again after you play or delete a game. The footer explains what each highlighted row holds and
what pressing A does.

| Row | What it is | A |
|---|---|---|
| **Free on the SD card** | Available space and total capacity ("41.2 GB of 63.9 GB") | nothing |
| **Games** | All game files across every console | opens per-console breakdown, largest first |
| **Save states** | Manual and automatic save states across all games | clears old automatic states (details below) |
| **Earlier states** | Automatic snapshots kept by [Earlier](pause-menu-saves.md#earlier) (part of Save states; capped at 1 GB total and 100 MB per game, oldest dropped first) | nothing (cleaned up with Save states) |
| **Saves** | In-game saves and virtual memory cards | nothing (never deleted here) |
| **Older saves** | Automatic copies of older in-game saves (up to 64 MB total, 10 per game; oldest dropped first) | nothing (restore from a game's card → Details → **Older saves**, [details below](#older-saves)) |
| **Screenshots** | Screenshots taken with HOME + A | nothing (delete in [Settings → Games → Screenshots](playing.md#looking-at-your-screenshots) or from your PC) |
| **Box art and pictures** | Downloaded box art, screenshots and title screens | clears the cache |
| **Logs** | pocket-ui log files | clears logs from earlier boots |
| **Backups** | Contents of the backup folder | clears older pocket-ui settings backups |
| **Everything else** | BIOS files, music, port data and other files | nothing |
| **Hidden games** | Games you hid from the shelf | opens the list; press A on a game to restore it |
| **SD card check** | File system health reported by the OS: "No errors seen", "Errors seen", "Read-only" or "Can't tell" | nothing (read-only status, [details below](#sd-card-check)) |

Unhiding a game restores it immediately to your shelf, search and Settings → Games counts (Add games, Existing game lists)
without leaving Settings.

Every cleanup asks twice: the first A press shows in red exactly what will be removed and how much space you'll reclaim;
the second A confirms, while B or moving to another row cancels. Here's what each cleanup removes:

- **Save states:** removes *automatic* states for games you haven't played in 6 months (adjust to 3, 6 or 12 months with
  Left/Right). That covers Continue auto-states, "Before load" backups and [Earlier](pause-menu-saves.md#earlier)
  snapshots. Games played within that window keep everything. Your manual save slots and in-game saves are never touched.
  Cleaned-up games simply resume from their last manual slot or in-game save next time.
- **Box art and pictures:** clears the entire image cache, including custom images you placed there. Covers redownload
  automatically whenever your Pocket is online and idle ([Box art & downloads](extras.md)).
- **Logs:** removes logs from previous boots while keeping the current session (pocket-ui only retains the last three
  boots anyway).
- **Backups:** removes older pocket-ui settings backups while keeping the newest one
  ([Backup & reset](settings-system.md#backup--reset)). Your save backups and any other files in the backup folder stay
  untouched; delete those over File sharing if you want them gone.

Need more room? Delete games you're done with under **Cozy extras** → [Delete from the card](library.md#hide-or-delete-a-game).

## Older saves

When a pocket-core game overwrites its in-game battery save (`.srm` / `.sav` and cartridge clock `.rtc`), pocket-ui
automatically keeps a copy of the previous version in the background, up to 10 versions per game and 64 MB in total
(oldest removed first). Older saves stay local on the SD card, are never distributed by Sync or Pocket Sync, and are
never deleted by Storage's clean-ups (they are only removed if you delete a game **with saves**).

To roll back an accidental overwrite, press X on the game, choose **Saves**, then **Older saves**. Restoring asks twice and always backs up your current save at the top of the list first so
you can undo a restore at any time.

## When the SD card is nearly full

Once free space dips below 1 GB, pocket-ui alerts you once on the shelf ("The SD card is nearly full (812 MB left). Saves
need room too …") at boot or after quitting a game, and highlights the Free row in red. **A** on that message
opens this page, to see what takes up the space. The warning stays quiet until you free up at least
1.5 GB again. Why 1 GB? Modern 3D save states are big: a single PS2 state runs 20 to 40 MB and GameCube/Wii states hit
40 to 100 MB, and a session keeps both an exit state and a "Before load" state (up to 200 MB). Below 1 GB free, pocket-ui
also pauses writing new [Earlier](pause-menu-saves.md#earlier) snapshots (which never exceed 1 GB total anyway). Think of
this as an early heads-up before space runs out; it doesn't monitor individual saves.

## SD card check

The bottom row checks three signals the OS already tracks (whether the card was forced **read-only**, the file system's
internal **error count**, and kernel logs for SD read/file-system errors), all read-only in the background whenever you
open Storage. It never modifies or repairs the card.

- **No errors seen:** the card is writable and the OS hasn't logged any errors. This is **not a full surface test**: SD
  cards can still fail unexpectedly, so back up saves you care about.
- **Errors seen** (red): the OS logged file-system errors on this boot or a previous one (the counter persists until you
  repair the card on a computer). Copy your saves and states off over File sharing right away
  (Settings → Games → Add games shows how), then check the card on a computer. Since it uses Linux ext4, a Linux PC is the easiest option without
  extra Windows/macOS drivers.
- **Read-only** (red): after a serious error, the OS locked the card read-only so saves and states can't be written.
  Reboot once; if it stays read-only, back up and check the card as above. You don't have to open Storage to find
  out: at the start and after a game, the shelf says so once ("The SD card can't save new progress right now …"), and **A** on that
  message opens the [web companion](web-companion.md), whose Saves tab downloads all your saves to a computer (a
  backup on the card itself can't be written any more).
- **Can't tell:** the OS couldn't read those counters (common on a PC or virtual device). This means "unknown", not
  "healthy".
- Shows "…" briefly while checking.

## Where pocket-ui keeps its data

On pocket-ui OS, the SD card holds these files in `/storage/.config/pocket-ui/`.

| File or folder | Contents |
|---|---|
| `settings.json` | Your look, appearance, motion, On start, the systems on the shelf, and whether the first start is done. If it can't be read (and its backup can't either), pocket-ui says so at the start and uses the standard settings |
| `recents.json` | Recent games and play times |
| `game-settings/` | The pause menu's Options (picture, emulator, controls, shortcuts, extras) per console and per game |
| `slots/` | The save slot each game used last |
| `fallback.json` | Legacy automatic emulator choices, cleared on update. New retries apply once only |
| `covers/`, `snaps/`, `titles/` | Cover art, and the screenshots and title screens beside it ([Pictures](extras.md#pictures)) |
| `favorites.json` | Starred games (if you use Favourites) |
| `library.json` | Play status, notes, sessions and legacy labels ([Your library](library.md#where-it-is-kept)) |
| `curator.json` | Curator's switches and your smart shelves |
| `smart-shelves.json` | Smart shelves that leave something out ([Lens](curator.md#lens)) |
| `wikipedia/` | Game descriptions loaded from Wikipedia |
| `retroachievements.json`, `achievements/` | The RetroAchievements sign-in key and what the Pocket keeps for offline play ([Achievements](achievements.md#good-to-know)) |
| `battery-history.bin` | The last 48 hours of battery readings ([Battery](settings-system.md#battery)) |
| `battery-games.json` | What each game used of the battery while you played it ([Battery in this game](pause-menu.md#battery-in-this-game)) |
| `port-cpu.json` | Which PortMaster ports keep a processor core busy ([PortMaster ports](performance.md#portmaster-ports)) |
| `play-log.bin` | The start and end times of each game ([Play history](curator.md#play-history)). Not part of a backup |
| `search.json` | Your last five searches (Search on Home) |
| `crash.log` | A short report of every crash of pocket-ui or pocket-core, and of every start after an unexpected shutdown |
| `logs/` | pocket-ui's log, the system's messages and a sensor sample every 5 s, for the last three starts of the system ([What to send](troubleshooting.md#what-to-send-when-something-crashes)) |
| `share/`, `remote/` | The passwords for file sharing and remote access |
| `tailscale.json` | The name you gave the Pocket on your Tailscale network (the sign-in is ROCKNIX's, in `/storage/.cache/tailscale`) |
| `web.json`, `web/` | The web companion's switches, and the browsers paired with it (only a fingerprint of each, readable by the system alone) ([Web companion](web-companion.md)) |
| `performance.json` | Startup settings, fan control outside games and Smooth fan in Settings → System → Advanced → Performance & fan |
| `store/`, `fonts/`, `frames/` | What the Store installed |

In-game saves sit next to each game in `roms/<system>/`. Save states go in `roms/savestates/<system>/`.
The built-in player uses `<game>.pstate` and `<game>.pstate1` through `<game>.pstate7` for the eight slots.
It keeps the moment you quit in `<game>.pstate.auto.z`. Each state has a `.png` preview beside it.
