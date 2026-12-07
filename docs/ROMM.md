# RomM as a source of games

Settings → Games → **RomM** (user guide: [docs/user/romm.md](user/romm.md)). The games on the player's own
[RomM](https://romm.app) server stand on the shelf beside the card's; a game downloads at its first start and is a file on
the card from then on. Shared code for Linux (ROCKNIX, the Brick) and Android's handheld view. Not in the dArkOS port: there
each system's games folder is read only (start.sh's view), so a download has nowhere to go and the row is left out
(`darkos::LEAVES_OUT`, [DARKOS.md](DARKOS.md#settings-in-the-port)).

| Module | What it does |
|---|---|
| `src/romm.rs` | The account and token, pairing, the list (`fetch_catalog`, `catalog.json`), the shelf (`shelf_games`, `names_in`), the download (`download`), covers (`fetch_cover`), the player's words for each failure (`Failure::words`) |
| `src/romm_net.rs` | The requests: `Net::call` (one question, one answer) and `Net::fetch` (one file appended to its part, from its length on). `Curl` on Linux, `AndroidNet` on Android (`RommHttp.java` for `https://`, `Plain` for `http://`) |
| `src/romm_page.rs` | Settings → Games → RomM's state: rows, keyboard, the pairing view, what a press asks for; the save sync's lines (`saves_line`, `saves_lines`) |
| `src/romm_saves.rs` | Save sync: the book (`save-sync.json`), RomM's newest save, `decide`, `sync_game`, where a save goes (`HistoryPlace`, `BackupPlace`) |
| `src/md5.rs` | MD5, only to compare a save with RomM's copy (RomM names saves by it) |
| `src/app_romm.rs` | The App's side: threads, painting, snapshots, the list's refresh, the start's download (`RommFetch`), the save sync around a game (`SaveSync`) |
| `src/romm_tests.rs`, `src/romm_saves_tests.rs` | Every path against a made-up server |
| `tests/romm_server.rs` | The same flows against a real RomM (by hand, see Tests) |

## Pairing

RomM 5.0 and newer: RomM's device flow. `POST /api/auth/device/init` (open) gives a `device_code`, an 8-letter
`user_code` and `verification_path_complete` (`/pair/device?user_code=…`): the Pocket shows the code and a QR code of
that page on the typed server. The player approves it there, signed in to RomM; meanwhile the Pocket asks
`POST /api/auth/device/token` every `interval` seconds (`authorization_pending`, `slow_down`, `access_denied`,
`expired_token`) until a token comes. RomM registers the Pocket as a device (`client_device_identifier`: a random id made
once, `<data>/romm/device-id`; name `pocket-ui (<model>)`).

RomM 4.8 and 4.9: the 8-digit code of a Client API Token's *Pair* (`POST /api/client-tokens/exchange`). A server without
the device flow answers its start with 404/405; when `/api/heartbeat` answers, the page says to pair with a code.

Asked for: `me.read roms.read platforms.read assets.read`, and for save sync `assets.write devices.read devices.write`
(`romm::SCOPES`): the Pocket writes nothing but its saves. What RomM approved (`scopes` of the token's answer) decides
`Account::saves`: a pairing without `romm::SAVE_SCOPES`, a pairing by code, and every pairing made before 0.9 only read,
and the page offers to pair again (by QR code) for saves. The token goes in
`<data>/romm/token` (0600, `secret::write_private`), the server and user in `account.json`. The token is never logged,
never in another file, never on a command line: curl reads its whole request from stdin (`-K -`).

## The list and the shelf

`fetch_catalog`: `GET /api/platforms`, then `GET /api/roms?platform_ids=<id>&limit=500&offset=…&with_files=true` per
platform this Pocket has a system for. The platform's `fs_slug`, `slug` and name go through the folder names other cards
use (`library::system_for_folder`, `layouts::system_ids`), plus a few of RomM's own (`EXTRA_SLUGS`). Never on the shelf:
Switch and PC/phone platforms (`NEVER`), files of a type the system doesn't take, a game whose folder has folders in it,
names that aren't plain file names. They are counted (`Catalog::skipped`).

`library::load_with` (the scan behind the shelf, its cache and every list) adds each system's RomM games that are not on
the card (`shelf_games`), at the path their download will have: `<system folder>/<fs_name>`, or
`<system folder>/<folder>/<start file>` for a game of several files (the start file: `.m3u`, `.cue`, `.gdi`, … ,
`start_file`). Favourites, history, hidden games, covers and sync key the game the same before and after the download,
and nothing moves when it lands. A game on the card with a RomM game's file name keeps RomM's name (`names_in`). A game
already on the card under the same file name (any case) is not listed twice.

The list is read again after pairing, from the page, and 40 s after each start when paired, online and no game runs.
After a read, RomM's covers go into the cover cache (`covers::cover_path`) for games without one: PNG as it is, JPEG
turned into PNG, anything else (WebP) left to the libretro box art. RomM's description of a game goes on its card when the player's gamelist has none (`Summary::Romm`, "From your RomM server"; a Wikipedia text on hand comes first).

## The download

A start of a RomM game hands a `RommFetch` to the launch's preparation (`app_launch::prepare`), which runs beside the start's
scene. Unless the file is there, `romm::download`:

1. checks the free space (the bytes still missing plus 64 MB, `RESERVE`), and `Failure::NoRoom` says how much more;
2. fetches into `<system folder>/.pocket-ui-romm/<id>/<file>.part`, appending from the part's length (a range request),
   so a broken-off download goes on where it stopped (`GET /api/roms/<id>/content/<file>`; one file of a folder game
   with `?file_ids=<file id>`, which serves it as it is instead of a zip);
3. checks each file's size against RomM's;
4. renames the file (or the finished folder) into place, never over something that is there.

The bar ("Getting the game from RomM, once", "3 MB / 8 MB") is `app_loading`'s, as for Java's first load; B stops it
(`romm_press`). A failure ends the start with its words as the note (`Outcome::Empty`).

## Saves

Settings → Games → RomM → **Sync saves** (on by default after a pairing that allows it; "Pair again" for one that only
reads). The in-game save of a RomM game goes to RomM after the game and comes back on every Pocket paired with the same
RomM (`romm_saves`, `app_romm::SaveSync`). How others do it was looked at first: rommapp/grout, Argosy, romm-tender, lodor
and RomM's own player in the browser all use the slot `autosave` and MD5.

- **RomM's side.** `POST /api/saves?rom_id&slot=autosave&emulator=pocket-ui&content_hash&overwrite&device_id` (multipart
  `saveFile`, `Net::upload`: curl's `form` on Linux, `romm_net::multipart` through `Plain`, `RommHttp.upload` for
  `https://` on Android), `GET /api/saves?rom_id&slot=autosave` (the newest of the slot is the save; other slots and
  archival saves without a slot are left alone), `GET /api/saves/{id}/content?device_id` (through `Net::fetch` into
  `<data>/romm/save-work/`, never through the bridge's text). Every upload of a slot stays on RomM as a version; the
  same bytes again add nothing. RomM refuses an upload with `overwrite=false` from a device that hasn't seen the slot's
  newest version (409, tried on RomM 5.4.1). `GET /api/devices/{id}` names the handheld a save came from.
  `/api/sync/negotiate` is not used: its rules change between 4.9, 5.4 and 5.5 (save channels).
- **Deciding** (`decide`). `<data>/romm/save-sync.json` keeps per game the version both sides last agreed on (MD5 and
  RomM's id). Only RomM's changed: it comes down. Only ours: it goes up. Neither: nothing. Both, or never agreed and
  different: played apart. A Pocket's first meeting with a game (no agreement in its book yet) takes RomM's save and
  keeps its own in Older saves: a save made before pairing, or a core's empty memory card from a first start offline,
  never goes over the save the other Pockets play on by its newer file time. Otherwise the newer wins (`ours_newer`: the file's time against RomM's `updated_at`; a file time before
  2024 never wins, the same second goes to RomM's): RomM's is downloaded and kept on the Pocket (`Place::keep`; RomM keeps
  older versions too, but `MAX_SAVES_PER_SLOT` can make it keep fewer) and ours goes up without `overwrite` (the
  download registered RomM's version, so only a save that arrived meanwhile makes RomM refuse), or RomM's
  comes down and ours is kept (below). A 409 on a plain upload: when RomM's newest is still the version we agreed on
  (RomM only didn't know this Pocket has it), ours goes on top; else it is the played-apart case. A save without RomM's
  MD5 is left alone (never downloaded, never passed over).
- **Continue states.** Decisions are about battery saves only. One guard right before a save comes down
  (`Run::fetch`): when this Pocket's Continue state (`Place::continue_time`: `save_history::auto_state_time`, every state
  a restore would park; Android: `<files>/states/<key>`) is newer than its battery save (or there is none) and newer play
  than RomM's save (`ServerSave::time`), nothing is installed and nothing parked: RomM's save is kept here
  (`Outcome::KeptAside`, said once per RomM version, `Base::aside`). Uploads carry the battery save's own time as the
  label `pocket-ui played <time>` (retried and merged with the player's labels, `Base::label_due`).
- **Writing a save that comes down.** Only whole: the size and MD5 RomM gave, never an empty file. On a card
  (`HistoryPlace`) RomM's save becomes a version in the game's save history (reason `BeforeOverwrite`, "In-game save",
  so an older pocket-ui still reads the history) and is restored the history's way (`save_history::restore_battery`):
  the save there kept first as "Before restore", the journal against power cuts, the Continue state parked, refused
  while a `.sync-conflict-` copy is open. The `.rtc` stays as it is. On Android (`BackupPlace`) the save there is copied
  to `<files>/sync-backups/romm/<date>/` first, as Pocket Sync does there.
- **When.** Right before a RomM game starts (`RommFetch::run`, in the launch's preparation, after a first download too),
  at most 5 s (`SAVES_BEFORE_START`); then the game starts with the save here and `romm_saves::Gate` makes sure nothing
  is written after that: the App's one `Gate` is closed from then until the game ends (and for every other game too), so
  no sync still under way (after the last game, a retry) writes a save while a game runs. A job made before the switch
  went off or the Pocket was unpaired does nothing (`Ctx::wanted`, asked under the one-sync lock). What came is the
  start's note. After the game (`main.rs`, beside Sync and Pocket Sync) on a
  thread; the shelf's line when it is done. Saves that couldn't go up (`Base::waiting`, the page says how many) go
  after each read of the list (40 s after a start, Refresh). One sync at a time in the whole program. Without Wi-Fi
  nothing is asked before the start.
- **Left out.** Games whose saves pocket-core doesn't write (standalone emulators, `no_states` cores). A game that isn't
  clearly identifiable doesn't sync at all: another game of its system (its own folders, or a folder the library takes
  for it by name; shown or hidden while its file is there) has the same name in any case of letters
  (`App::romm_save_ambiguous`). One rule for twins, translations beside the original, case collisions and several
  "Disc 1.cue"; its card says "Not synced: the name isn't unique" (`romm_card_line`), and Pocket Sync keeps it. A file
  at RomM's place that isn't RomM's (size and MD5, `romm_saves::is_romms_file`) doesn't sync either. A DS game with a
  DraStic `.dsv` beside it doesn't sync. Memory cards and save folders
  (PS2, GameCube/Wii, 3DS, PSP), save states (not safe across cores, core versions and processors).
- **One owner.** While save sync is on, Pocket Sync leaves every RomM game out (`Store::set_owned_elsewhere`): not in its
  index, no place to write a peer's save. Syncthing shares folders and gets no new features; a save it carries is the
  same bytes RomM has, so nothing goes twice.

## Android

`usesCleartextTraffic="false"` keeps Java's HTTP from plain `http://`, which is what a RomM at home usually is
(`http://192.168.x.y:8080`). So `http://` goes through `romm_net::Plain` (std `TcpStream`, HTTP/1.1, lengths and chunked
bodies, redirects only within the same host and plain HTTP), and `https://` through `RommHttp.java` (Android's
certificate store). Binary answers (covers) go through `fetch` into a file, never through the bridge's text.

## Tests

- `cargo test --lib romm`: pairing, the list (pages, mapping, folders, skipped), the shelf and the library scan, the
  download (whole, resumed, folder, already there), every failure and its words, covers.
- `tests/romm_server.rs` (`#[ignore]`): against a real RomM with only homebrew and dummy files, never real games:
  `docker compose` with `rommapp/romm` and `mariadb`, a library of `roms/gb`, `gba`, `nes`, `psx/<folder>`, a test user
  that approves the pairing. `POCKETUI_ROMM_URL=http://<host>:18080 POCKETUI_ROMM_LOGIN=<user>:<password> cargo test --test
  romm_server -- --ignored`. It pairs by the device flow, reads the list with curl and with `Plain` (the same), downloads
  every game both ways (the same bytes), resumes from half a file, fetches a cover, and checks a server that is gone, a
  wrong token, a wrong pairing code, an address that isn't RomM, and a token revoked in RomM. Removing the device alone in
  RomM 5.4 leaves its token working; revoking the token is what unpairs. `saves_go_round_two_pockets_through_a_real_romm`:
  two Pockets (curl and `Plain`) and a save going round, two played apart (the newer wins, every version stays on RomM,
  the other on the Pocket), RomM gone and back (the save waits, then goes), a read-only pairing refused; it removes
  its saves and devices again.
- `cargo test --lib romm_saves`: every case of `decide`, a cut or wrong download, 409, a clock never set, offline, the
  gate, a broken book, the save history's way; `pocket_sync::net` tests that a RomM game is left out both ways.

## Not yet

- Save states to and from RomM (only with the same core, version and processor), memory cards and save folders.
- A game whose folder has folders in it, and games that are archives RomM unpacks.
