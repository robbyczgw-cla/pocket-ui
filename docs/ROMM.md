# RomM as a source of games

Settings → Games → **RomM** (user guide: [docs/user/romm.md](user/romm.md)). The games on the player's own
[RomM](https://romm.app) server stand on the shelf beside the card's; a game downloads at its first start and is a file on
the card from then on. Shared code for Linux (ROCKNIX, the Brick) and Android's handheld view. Not in the dArkOS port: there
each system's games folder is read only (start.sh's view), so a download has nowhere to go and the row is left out
(`darkos::LEAVES_OUT`, [DARKOS.md](DARKOS.md#settings-in-the-port)).

| Module | What it does |
|---|---|
| `src/romm_pairing.rs` | Shared pairing slot, approval link, profile checks and ownership of the save and Continue books |
| `src/romm.rs` | The account and token, pairing, the list (`fetch_catalog`, `catalog.json`), the shelf (`shelf_games`, `names_in`), the download (`download`), covers (`fetch_cover`), the player's words for each failure (`Failure::words`) |
| `src/romm_net.rs` | The requests: `Net::call` (one question, one answer) and `Net::fetch` (one file appended to its part, from its length on). `Curl` on Linux, `AndroidNet` on Android (`RommHttp.java` for `https://`, `Plain` for `http://`) |
| `src/romm_page.rs` | Settings → Games → RomM's state: rows, keyboard, the pairing view, what a press asks for; the save sync's lines (`saves_line`, `saves_lines`) |
| `src/romm_shelf.rs` | Show games and Box art for (`shelf.json`), the shelf's not-downloaded games, the art files Delete art may remove and the proof each is ours |
| `src/romm_installs.rs` | Install from RomM's web page: the device record's flag (`advertise`), `claim`, `report`, one `pass`, and `Asker` (when to ask, a game's start stopping a download, tries) |
| `src/app_romm_installs.rs` | The App's side of installs: the quiet tick, the pass's thread, the shelf's line and read |
| `src/romm_saves.rs` | Save sync: the book (`save-sync.json`), RomM's newest save, `decide`, `sync_game`, where a save goes (`HistoryPlace`, `BackupPlace`) |
| `src/romm_bios.rs` | BIOS files (RomM's firmware): the list (`list`, `platforms`), where a file goes (`place`), the download (`fetch_one`, `fetch_missing`), the first download's run (`after_first_download`), what the page says (`words`), `bios.json` |
| `src/md5.rs` | MD5, to compare a save with RomM's copy (RomM names saves by it) and to check a BIOS file |
| `src/app_romm.rs` | The App's side: threads, painting, snapshots, the list's refresh, the start's download (`RommFetch`), the save sync around a game (`SaveSync`) |
| `src/romm_tests.rs`, `src/romm_saves_tests.rs`, `src/romm_bios_tests.rs` | Every path against a made-up server (the BIOS tests through real HTTP on a local port) |
| `tests/romm_server.rs` | The same flows against a real RomM (by hand, see Tests) |

## Pairing

RomM 5.0 and newer: RomM's device flow. `POST /api/auth/device/init` (open) gives a `device_code`, an 8-letter
`user_code` and `verification_path_complete` (`/pair/device?user_code=…`): the Pocket shows the code and builds the QR code
from the typed server and the short code. It ignores the supplied path. The player approves it there, signed in to RomM; meanwhile the Pocket asks
`POST /api/auth/device/token` every `interval` seconds (`authorization_pending`, `slow_down`, `access_denied`,
`expired_token`) until a token comes. RomM registers the Pocket as a device (`client_device_identifier`: a random id made
once, `<data>/romm/device-id`; name `pocket-ui (<model>)`).

RomM 4.8 and 4.9: the 8-digit code of a Client API Token's *Pair* (`POST /api/client-tokens/exchange`). A server without
the device flow answers its start with 404/405; when `/api/heartbeat` answers, the page says to pair with a code.

Asked for: `me.read roms.read platforms.read assets.read`, for save sync `assets.write devices.read devices.write`, and
for BIOS files `firmware.read` (`romm::SCOPES`): the Pocket writes nothing but its saves. What RomM approved (`scopes` of the token's answer) decides
`Account::saves`: a pairing without `romm::SAVE_SCOPES`, a pairing by code, and every pairing made before 0.9 only read,
and the page offers to pair again (by QR code) for saves. The token goes in
`<data>/romm/token` (0600, `secret::write_private`), the server and user in `account.json`. The token is never logged,
never in another file, never on a command line: curl reads its whole request from stdin (`-K -`).

The handheld and the web companion share a pairing slot. A pairing worker waits for save and Continue syncs
before submitting the account change. The app can reject the edit if a game started or the browser cancelled.
On browser sign-out the app clears the login immediately. A worker holds the slot until both books are gone.

Each book stores its server and username in `owner`. The server comparison ignores default ports, hostname case
and a trailing DNS dot. A different owner makes the book unreadable to the new account. Legacy books belong to the
current login. Without a login they are discarded before pairing. Pairing again as the same user keeps the books,
sync settings and cached catalogue. On the same server, an unknown username blocks pairing only if a save or
Continue upload is waiting. A download alone never blocks pairing.

## The list and the shelf

`fetch_catalog`: `GET /api/platforms`, then `GET /api/roms?platform_ids=<id>&limit=500&offset=…&with_files=true` per
platform this Pocket has a system for. The platform's `fs_slug`, `slug` and name go through the folder names other cards
use (`library::system_for_folder`, `layouts::system_ids`), plus a few of RomM's own (`EXTRA_SLUGS`; `pc-9800-series` goes on ROCKNIX's `pc-9800` or dArkOS's `pc98`). Never on the shelf:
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

### Box art from RomM first

`romm_shelf::Prefs::romm_first` (`shelf.json`, written only while on; Off for every pairing until the player switches
**Box art from RomM first** on the RomM page). When it is on, `romm::covers_first` runs at the start of every box art
download, before anyone else is asked: in `game_pictures::run_with_policy` (the automatic run, Get box art, a card's art,
Look up artwork again) and in `screenscraper::run_until` when the run wants `Face::Cover`. For each game without box art
(`covers::active_cover_path`, so a player's own cover counts) it finds the list entry (`Catalog::find`, merged shelves by
`region_pairs::own_system`) and fetches its cover (`fetch_cover`). What it can't give stays missing, and the libretro
collection and ScreenScraper fill it as before. A server that doesn't answer (or no longer accepts the token) ends this
part after one try; a cover that failed is not asked again until the next start (`COVER_MISSES`). Switching it on starts
the automatic run once the choice is written (`RommNews::FirstOn`). Box art already there is never replaced; Look up
artwork again on a card removes it first, so that is the way to swap a cover for RomM's.

`fetch_cover` takes the server's own copy (`path_cover_large`, else `path_cover_small`) with the token. Without one, it
takes RomM's `url_cover` (`Entry::cover_url`) only as an `https://` address with a host and no login in it
(`outside_cover`), and fetches it with an empty token: no `Authorization` header on any way to the server (curl's config,
`Plain`, `RommHttp.java`). A server path is decoded and encoded again part by part; a `.` or `..` part is refused
(`server_path`). The transfer is capped at `MAX_COVER` (8 MiB), the picture is decoded whole as the shelf reads it
(`game_pictures::acceptable`, `image::load_image_fitted`), and one rename puts it in place only when no cover appeared
meanwhile.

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

## Show games, Box art for, Delete art

`romm_shelf` keeps two choices in `<data>/romm/shelf.json` (no file: All and All, so pairings from before change
nothing). **Show games: Downloaded** makes `romm::shelf_games` add nothing; the list is still read (names, descriptions,
saves). **Box art for: Downloaded games** leaves the not-downloaded RomM games out of the background art runs
(`App::art_games` for `auto_covers` and `auto_screenscraper`) and out of RomM's cover loop after a list read; opening
such a game's card fetches its RomM cover, box art and pictures for that game only (`App::romm_card_art`, once per
session, under `covers::claim`; a card that found another art download running may ask again). The shelf's
not-downloaded games are the ones `shelf_games` placed; `library::load_with` publishes their paths at the end of each
read (`romm_shelf::publish_remote`; by path, as a merged Mega Drive shelf shows a Genesis folder's game), so no file is
looked at for it. Until the first read of a start has published
them (a cached shelf), the background art runs wait (`App::art_games`).

With Show games Downloaded, `library::load_with` keeps those games aside instead (`romm::not_on_card`, the same
selection without the setting), one `System` per es_systems.cfg entry with its emulators, and publishes them with the
paths (`romm_shelf::publish_off_shelf`, the same `Arc` while nothing changed). Search indexes them after the shelf's
systems (`App::find_build_index`, made again when a read publishes another list: `find_off_shelf_check` on
`RommNews::ScanDone`) and searches them only on R2 (`SearchPage::with_off_shelf`, `all_romm`). A result opens its
card as `Item::OffShelf`, and a start goes by that system when the shelf has none (`App::off_shelf_system` in
`queue_launch`); after such a game, the shelf is read again so the downloaded game stands on it. Quick settings' RomM
games row (`quick::Row::RommGames`, `App::romm_quick_sync`) changes Show games through the same path as the page
(`App::romm_set_shelf`); it is there only while paired, on the shelf, outside Kids Mode.

A first pairing (no account before, no `shelf.json`) writes Box art for as undecided (`finish_pairing`); the first list
read decides it (`Prefs::decide`): Downloaded games above 2,000 games (`romm_shelf::BIG`), else All, and the page says
why (`RommPage::shelf_lines`). Unpair writes the choices to `shelf.json`, so pairing again keeps them.

**Delete art of other games** (only while Box art is for downloaded games and there is some) counts on a thread
(`App::romm_count`, `romm_split`): the list's games not on the card, and the files at the paths our downloaders write for
them (`romm_shelf::art_paths`: `covers::cover_path`, `game_pictures::path`, `screenscraper::path`). A file is deleted
only when it is a plain file at `<data>/<art folder>/<system>/<name>.png` with no link on the way, the folder one of the
art caches, the system folder not hidden (the player's covers in `covers/.custom` never qualify), and no file on the card
would use the same picture: every file in the systems' folders, shown or hidden, a few folders deep
(`romm_shelf::files_on_card`), plus the library's games elsewhere, compared in small letters (`owned_art`, `art_files`).
Right before each file goes it is checked again, and so is its game: one that landed on the card since keeps its
pictures (`delete_art`). Only the pictures the question's count found are deleted (`RommUi::counted`, the newest count;
an older one that ends later is dropped). The first A asks with the size, in the footer and above the status
(`RommPage::footer`, `free_question`); B keeps them, the second A deletes; a new count asks again. All writes of
`shelf.json` go through `Prefs::update`, one at a time. A Show games change while a read of the library runs reads it
again when that read ends (`RommNews::ScanDone`), which also starts the art for downloaded games after a start's first
read, changed or not.

## Install from RomM

RomM 5.4 and newer can send one of its games to a device from the game's page (*Install on device*). Only devices whose
record has `capabilities.remote_install: true` are offered, and the device fetches the game itself.

- **The record.** Once per start and pairing, `GET /api/devices/{device_id}`; when the flag is missing,
  `PUT /api/devices/{device_id}` with `{"capabilities": {…, "remote_install": true}}`, keeping the record's other flags
  (`romm_installs::advertise`). The device flow's `init` takes no capabilities, so a fresh pairing is written the same
  way a few seconds after it. A pairing from before needs nothing new: `devices.read` and `devices.write` are among
  `romm::SCOPES` already.
- **Asking.** `POST /api/devices/{device_id}/installs/claim` (scopes `devices.write`, `roms.read`) takes every pending
  request and answers all the device holds taken, oldest first (`InstallRequestSchema`: `id`, `rom_id`, `file_ids`,
  `status`, …). Only a token bound to the device may claim; the device flow's token is. A claim also shows the device as
  online on RomM's page for 90 s, so the App asks 30 s after its first frame and then every 50 s
  (`app_romm_installs`), only while `Asker::may_ask`: paired with a device id, online, no game running or starting (nor
  a start's download), no update, not in Kids Mode, not the dArkOS port (its games folders are read only).
- **Installing.** One request per pass, the oldest. Its game comes from `catalog.json`, or from
  `GET /api/roms/{rom_id}` when the list doesn't have it yet (its platform through `romm::system_for`, its files through
  the list's own `entry_from_json`). The download is `romm::download_installed`, as at a game's start: free space,
  parts in `<system folder>/.pocket-ui-romm/<id>/`, one rename into place that never replaces a file. A process-wide
  lock keeps a start's download and an install from writing the same part; a start sets the install's `stop` first
  (`App::romm_installs_pause`, from `romm_fetch_for` and the game's launch).
- **Reporting.** `PUT /api/devices/{device_id}/installs/{request_id}` with `status` `done`, `already_installed` (a file
  or folder of that name in any case of letters is on the card) or `failed` with a `reason` (≤ 500 characters; RomM's
  notification shows it). A 404 or 409 there means the request is gone (cancelled on RomM's page, run out): nothing more
  to say. An outcome without an answer is said again with the next pass (`Asker::unreported`).
- **Breaking off.** A game's start (`Failure::Stopped`) leaves the request taken and the part where it is; the next
  claim gives the request again and the download goes on from the part, and it doesn't count as a try. No answer, a
  broken connection or a server error counts; after `MAX_TRIES` (3) the request ends as failed and its part is removed,
  as for a failure that won't go away by trying again (no room, the wrong size, RomM lost the file, no system here).
- **Older servers.** RomM before 5.4 answers the claim with 404 or 405, a server with installs turned off
  (`DEVICE_INSTALL_ENABLED=false`) with 404, a token not bound to the device with 403, a revoked one with 401:
  `Step::Off`, and nothing is asked again until the next pairing or start. No line on the shelf.
- **On the shelf.** A game that landed: the shelf is read again (`RommNews::Rescan`), and the list too when it didn't
  have the game, so it gets RomM's name and its save syncs. Its files are noted as RomM's (`romm_saves::note_romms_file`),
  as after a start's download. The line "Installed from RomM · <game>" (or "Couldn't install from RomM · <game>") goes
  through `App::romm_notice`, or waits for the end of a game (`romm_line_later`).

## BIOS files

`romm_bios`: RomM keeps firmware per platform (`GET /api/firmware`, `GET /api/firmware/{id}/content/{file_name}`, scope
`firmware.read`; RomM 5.4.1's answer has `file_name`, `file_size_bytes`, `md5_hash`, `missing_from_fs`). Two triggers,
neither ever stops a start:

- **A game's first download** (`RommFetch::run`, when `download_installed` put the game in place): `after_first_download`
  for the game's system, once per system (`bios.json` `checked`; a run that ended early asks again). The start waits for it
  at most `BIOS_BEFORE_START` (15 s); a slower one goes on beside the game. A game sent from RomM's page that landed
  (`romm_installs`) does the same on a thread (`App::romm_bios_after_install`).
- **Download BIOS files** on the page (paired only): `fetch_missing` for every system of this Pocket, with its progress
  (`Event::BiosWorking`, the row's "2 / 5") and its result in the status (`words`).

`fetch_missing` reads `/api/firmware` (403: `bios.json` `refused`, the row says **Pair again** and pairs again by QR code;
any answer clears it) and `/api/platforms` (mapped as the list maps them, `romm::system_for`). Files of platforms this
Pocket has no system for are left out, and each place is taken once.

- **Where.** The BIOS folders the checks read, looked at now (`hostsys::games_bios_dirs_now`, else `hostsys::bios_dir`):
  a new file goes into the first, and one in any of them counts as there. `place`: a name the systems' table knows
  (`hostsys::SYSTEMS`) goes where and as it lists it (in the root when it lists it there, else in its folder: NAOMI's
  `dc/naomi.zip`), then the players' list (`document_library::bios_file`: Dreamcast's in `dc/`), else RomM's name in the
  root.
- **Safe.** `safe_name` takes only a plain file name: no `/` or `\`, not hidden, `.` or `..`, nothing a FAT card refuses,
  no spaces at its ends; any other is counted (`Report::unsafe_names`) and never written. A file at the place in any case
  of letters (`DC/DC_BOOT.BIN`) is never replaced. The file grows as `<bios>/.pocket-ui-romm/<id>.part` (a fresh part each
  time), its size and RomM's MD5 are checked, and it is renamed into place only when nothing is there; the part goes on
  every failure, and so does the empty parts folder.
- **Pairing.** `romm::save_account` and `romm::forget` remove `bios.json`: a new pairing is asked anew, and its first
  downloads look for BIOS files again.

## Saves

Settings → Games → RomM → **Sync saves** (on by default after a pairing that allows it; "Pair again" for one that only
reads). The in-game save of a RomM game goes to RomM after the game and comes back on every Pocket paired with the same
RomM (`romm_saves`, `app_romm::SaveSync`). How others do it was looked at first: rommapp/grout, Argosy, romm-tender, lodor
and RomM's own player in the browser all use the slot `autosave` and MD5.

- **RomM's side.** `GET /api/saves?rom_id` and `GET /api/roms/{id}` work together to separate confirmed RomM 5.5+
  save channels from legacy slot servers (RomM 5.4 and older). On RomM 5.5+, `GET /api/roms/{id}` is always queried
  (even when `/api/saves` is empty) and `user_channels` is parsed strictly: if the detail call fails (including HTTP
  404, 5xx, or timeouts), returns invalid channel data, contradicts `/api/saves`, or leaves multiple own `default`
  channels ambiguous across unresolved files, the sync ends as `Waiting` without installing, uploading, or advancing
  the saved base. Only a valid HTTP 200 JSON response from `GET /api/roms/{id}` with matching `id` and no
  `user_channels` field confirms a legacy server. Once `GET /api/roms/{id}` confirms `user_channels`, uploads always
  use native `POST /api/snapshots` and never fall back to legacy `POST /api/saves` (even when the `default` channel is
  still empty or uncreated alongside older legacy slot rows, which may still be read before the first snapshot push).
  When an own `default` channel is confirmed, it is bound to the launched ROM file (`rom_file_id`, falling back to
  RomM's primary `channel_file_id`), only its validated `current` snapshot is used (never a branch, custom channel, or
  newer legacy row), and an unusable current (missing on disk, empty, neutral, or multi-file) is reported as a failure
  instead of falling back to older saves.
  Confirmed RomM 5.5+ channels upload atomically via `POST /api/snapshots` (multipart `manifest` plus `save`) with
  explicit `channel_id`, `rom_file_id` (or `rom_id` for physical games), `expected_current_id`, and the same
  `parent_snapshot_id` so the channel's existing state bank is carried forward and Hardcore protection is respected
  (`is_hardcore: false`, `approve_hardcore_downgrade: false`). On a game's very first snapshot push (no own `default`
  channel yet), pocket-ui derives a deterministic RFC 9562 UUIDv8 `channel_id` from the signed-in RomM `user_id`
  (`rom_user.user_id` or `GET /api/users/me`) and target `rom_file_id` (or physical `rom_id`), and sends it alongside
  `label: "default"` and `expected_current_id: null` (skipping the deterministic UUID if a channel with that ID already
  exists under another label). RomM's primary key and channel lock on `channels.id` prevent parallel Pocket clients
  from creating duplicate `default` channels for the same file. On HTTP 409, the local save stays waiting so the next
  sync reads and compares against the new `current` without displacing another client's save. After a snapshot push,
  pocket-ui verifies the `current` snapshot of that exact channel UUID; if a new-channel push discovers a sibling own
  `default` channel on the same file (for example from a parallel browser upload), it reports a conflict and waits
  without advancing the base, and subsequent syncs deterministically converge on the single canonical `default` channel
  for that resolved file (populated first, then earliest `created_at`, then UUID) so sync never deadlocks permanently.
  Proven legacy servers without `user_channels` keep the existing
  `POST /api/saves?rom_id&slot&emulator&content_hash&overwrite=false&device_id`
  path (`autosave` or `default`, never custom named slots or unslotted backups). Multipart requests go through curl's
  stdin config (`form-string` plus `form`) on Linux, `romm_net::multipart_with_fields` through `Plain`, and
  `RommHttp.uploadFields` for `https://` on Android.
  `GET /api/saves/{id}/content?device_id` downloads through `Net::fetch` into `<data>/romm/save-work/`, never through
  the bridge's text. Every upload stays on RomM as a version; the same bytes again add nothing. RomM refuses an upload
  with `overwrite=false` from a device that hasn't seen the slot's newest version (409, tried on RomM 5.4.1).
  `GET /api/devices/{id}` names the handheld a save came from.
  `/api/sync/negotiate` is not used: its rules change between 4.9, 5.4 and 5.5 (save channels).
- **Deciding** (`decide`). `<data>/romm/save-sync.json` keeps per game the version both sides last agreed on (MD5,
  RomM's save id, and for RomM 5.5+ channels the bound `channel_id`, `rom_file_id`, and `snapshot_id`). An older
  ROM-wide base is adopted only once the channel target is unambiguous, then bound to that channel and file; a base
  from a different channel is never reused across channels. Only RomM's changed: it comes down. Only ours: it goes up.
  Neither: nothing. Both, or never agreed and different: played apart. A Pocket's first meeting with a game (no
  agreement in its book yet) takes RomM's save and keeps its own in Older saves: a save made before pairing, or a core's
  empty memory card from a first start offline, never goes over the save the other Pockets play on by its newer file
  time. Otherwise the newer wins (`ours_newer`: the file's time against RomM's `updated_at`; a file time before
  2024 never wins, the same second goes to RomM's): RomM's is downloaded and kept on the Pocket (`Place::keep`; RomM keeps
  older versions too, but `MAX_SAVES_PER_SLOT` can make it keep fewer) and ours goes up without `overwrite` (or with
  explicit `expected_current_id` on RomM 5.5+, so any concurrent save still makes RomM refuse with 409), or RomM's
  comes down and ours is kept (below). On legacy slots, a 409 on a plain upload checks whether RomM's newest is still
  the version we agreed on (RomM only didn't know this Pocket has it) before retrying without `overwrite=true`, else
  treats it as played apart. A save without RomM's MD5 is left alone (never downloaded, never passed over).
- **The player chooses.** Where clocks can't decide (`Why`: a late upload of this Pocket on top, a replacement that ended
  half way, another save on RomM since a choice) the book keeps a `Conflict` for the game. The game plays on with the save
  here, and neither save nor Continue goes up or comes down (`romm_saves::undecided`). The card's **Sync saves** row turns
  into **Two different saves** (`App::romm_sync_card_row`, `romm_page::TWO_SAVES_ROW`); the start's note and the shelf's line
  after a game point there. A opens the choice (`romm_page::SaveChoice`, painted by `App::paint_romm_choice`): a thread
  reads both saves (`choice::open`) and shows date and size, for RomM's also the handheld (`device_name`, asked after the
  page is there). A on one runs `choice::resolve` on a thread, B stops it. `romm_page::choice_end` says what follows:
  `Done` syncs the game once more, so a Continue that was held goes too; `Changed` and `Unknown` sync first and then open
  the choice again with the saves of now, or end it when nothing is left to choose; every other end says why and leaves
  it open. Both saves are kept either way (`Place::keep`, `Place::install`). pocket-ui mini has no such page: a game with an
  open choice stays unsynced there, and its RomM page names it while the save sync is on, also after a start with no run
  (`romm::waiting_choices`: the book's conflicts, the names in `romm-two-saves.json`). A choice made on another device
  doesn't reach the mini's book; it ends once RomM holds nothing newer than what the two agreed on.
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
  after each read of the list (40 s after a start, Refresh).
- **Wake and launch.** Once a route returns, a wake pass retries pending saves and checks the last game if it came
  from RomM. During the first 15 s after wake a launch can wait for Wi-Fi within the same 5 s budget (8 s total
  with Continue). Turning Wi-Fi off skips the route wait. B skips the wait and the game starts with the save in place.
  Wake requests release the sync lock during HTTP. The next wake can replace a cancelled pass immediately.
  A completed install or upload still counts after cancellation. A late wake reply can update only its unchanged
  book entry. Before POST the book records the MD5 even without a valid clock, so a lost reply can be reconciled
  against the same save channel before comparing newer local progress.
- **Left out.** Games whose saves pocket-core doesn't write (standalone emulators, `no_states` cores). A game that isn't
  clearly identifiable doesn't sync at all: another game of its system (its own folders, or a folder the library takes
  for it by name; shown or hidden while its file is there) has the same name in any case of letters
  (`App::romm_save_ambiguous`). One rule for twins, translations beside the original, case collisions and several
  "Disc 1.cue"; its card says "Not synced: the name isn't unique" (`romm_card_line`), and Pocket Sync keeps it. A file
  at RomM's place that isn't RomM's (size and MD5, `romm_saves::is_romms_file`, including streaming the ROM inside a
  `.zip` or `.7z` when RomM's checksum is of the inner ROM) doesn't sync either; a game the start
  has just downloaded from RomM is RomM's for that start's sync (`SaveSync::just_downloaded`), so the save another Pocket
  left comes before the very first start too, also where RomM's checksum is of the ROM inside a zip. A DS game with a
  DraStic `.dsv` beside it doesn't sync. Memory cards and save folders
  (PS2, GameCube/Wii, 3DS, PSP), save slots. The Continue state syncs on its own terms (below).
- **One owner.** While save sync is on, Pocket Sync leaves every RomM game out (`Store::set_owned_elsewhere`): not in its
  index, no place to write a peer's save. Until the games are known it moves nothing, and an answer to another Pocket
  that was read before a newer list began is dropped (`Store::open_since`). A list or system folders that can't be read
  are "not known", never "none": they are read again after 5 seconds, then after twice as long each time up to about 5
  minutes, and a damaged list is asked for anew from the server. Syncthing shares folders and gets no new features; a save it carries is the
  same bytes RomM has, so nothing goes twice.

## Continue

While the player has to choose between two saves ("The player chooses" above), the game's Continue is neither sent nor
taken; it goes on with the sync right after the choice.

The Continue state (the moment Quit keeps, `<base>.pstate.auto.z`) of a RomM game goes to RomM after the game, beside its
in-game save, and comes down before a start on a Pocket that plays the game with the same core (`romm_states`, wired in
`app_romm::SaveSync`). It needs **Sync saves** on, and has a switch of its own right under it: **Sync Continue states**
(settings.json's `romm_states_off`, On unless switched off; `settings::romm_states`, read by `romm_states` on its worker
before every request to `/api/states` and before a Continue is put in place). Off: no Continue goes up or comes down, a
sync under way stops before its next request (an upload under way gets no labels, so no Pocket takes it), a moment that
waited is dropped from `state-sync.json` (`switched_off` and `forget_pending`: one kept before Off never goes up, even when
the switch is On again before its turn), and the in-game saves sync as before (`romm_saves` never reads it).

- **RomM's side.** `POST /api/states?rom_id&emulator=pocket-core&core=pocket-core` (multipart `stateFile`, scope
  `assets.write`, which pairing already asks for), then `PUT /api/states/{id}/labels`; `GET /api/states?rom_id` and `GET /api/states/{id}/content`
  (`assets.read`). RomM 5.4 keeps one state per file name and game and updates it in place, so the file name carries the
  core too (`pocket-ui-continue-<core>.state`): one Continue per game and core on RomM, another core's never
  replaced. The file name is where a Pocket reads the core from (`romm_states::core_of`); `emulator` and `core` both
  say `pocket-core` (`romm_states::ROMM_RUNNER`), see "Not for the browser" below. Its state rows have no MD5, so the
  labels carry what a download is checked against: `pocket-ui played <time>`, `pocket-ui state <md5>`,
  `pocket-ui save <md5|none>` (the player's own labels stay). A row without all three (RomM's player in the browser,
  another app) is never taken; a row whose bytes went up but whose labels didn't fails the MD5 check and isn't taken
  either until the next upload puts them on.
- **The file.** What goes up is the moment as the core serialized it: the Continue on the card unpacked
  (`state_file::unpack` of the bytes checked by their own header and checksum), a plain libretro state.
  `pocket-ui state` is the MD5 of those bytes. 0.10 and 0.11 sent the card's
  compressed file instead (`pocket-ui-continue-<core>.pstate.auto.z`, `state_file`'s `PCKSTZ` header, its MD5 that of
  the file); such a row is still taken (`ServerState::packed`) and lands as it came, once it unpacked whole on this
  Pocket (both its checksums, a moment of at most `romm_states::MAX_STATE`, its header's size checked before anything is
  unpacked, so a small file that claims a huge moment costs nothing). A plain one is checked (RomM's
  size, the MD5 label, at most `state_file::MAX_STATE`), packed as the card keeps a Continue (`state_file::pack`) and
  unpacked once more to the very bytes RomM had before it is staged. The Continue here counts as RomM's when either MD5
  matches (the file's or the moment's), so a Pocket that took or sent a Continue on 0.11 doesn't take it again. A Pocket
  on 0.10 or 0.11 looks only for the old name and never sees a plain one; an old row it does see still needs the save it
  was played with (below), so it never lands over newer play.
- **Not for the browser.** A libretro state only loads in the very build of the core that wrote it. RomM's player in
  the browser (EmulatorJS) runs its own builds under the same core names: its Gambatte takes 35029 bytes where
  pocket-core's writes 35074 (measured with Tobu Tobu Girl), refuses the other size without a word, and RomM shows
  "State loaded from server" whatever the core answered, so the game stays at its title screen. RomM 5.4 offers its
  player every state whose `emulator` is empty or the player's core; RomM 5.5.2 every state whose `core` (else
  `emulator`) is empty or names it, and boots the newest such state by itself when it is newer than the save. So a
  Continue goes up with `emulator` and `core` both `pocket-core`: RomM lists it as another emulator's state and never
  loads it in the browser. An upload under the same file name sets both fields anew (RomM 5.4 and 5.5.2), so a Continue
  an earlier version sent under its core's name is named this way at the game's next upload. A Pocket still takes such
  an earlier row (its file name names the core, its fields name no other core). Continues of 0.10 and 0.11
  (`.pstate.auto.z`) keep their old names on RomM until they are replaced.
- **Other programs' states stay on RomM.** RomM 5.5+ keeps the states of its save channels' snapshots in a state bank
  (`user_channels[].current.states[core][slot]`): RomM's player in the browser and other apps put them there, a Pocket
  never does (its Continue goes up through `/api/states` with its labels). They are states of other builds of a core,
  often in RetroArch's container (`RASTATE`), which pocket-core's core refuses: taking one would say "Continue from
  RomM" and then start fresh, with the Continue here pushed to Previous quit. So none is ever taken, whatever its slot,
  time or save. They are counted with the other states Continue can't load (`DownReport::foreign_states`: "Only
  pocket-ui Continue states sync here."), another core's by its name ("RomM has a state for another core."). A bank that can't be
  read still makes the sync wait, as before.
- **Both names, by play.** Rows of the core under either name are ordered by their `played` label (then RomM's time,
  then the id), not by when RomM got them: a 0.11 Pocket that comes back online sends its older Continue after a newer
  plain one went up, and that late upload must not put the older play on top. The first row decides when it is the one
  here, one this Pocket had already, or older than the play here. When it goes with another in-game save, is too big or
  arrives damaged, the next row may still come.
- **The core.** A start takes only the row of the core it resolved (`frozen::Game::core`, the runner `app_launch`
  starts), and only for pocket-core (Android's player writes the same files). The Continue here must be that core's
  too, by its marks: the one beside it (`frozen_phone::read_mark`: Android, DS, Game Boy Advance) and the recent games'
  (`frozen::Game::mark`); a Continue with no mark at all is left alone. A downloaded Continue gets the mark of this
  Pocket's file beside it where marks live there, so `frozen::at_launch` sees it as this core's. Matching is by core
  name, as pocket-ui's own Continue is after a core update; a core that refuses a moment starts from the in-game save
  and keeps the moment under Load (`libretro::Core::resume`).
- **With its save.** pocket-core resumes a moment only when the in-game save on the card is the one inside it (a
  different one counts as newer play, `Resume::SaveIsNewer`). So a Continue comes down only when the save here has the
  MD5 of its `pocket-ui save` label, right after the save sync brought RomM's save; and it goes up only once its save is
  RomM's (the save book agrees on it, or the game has no save). Otherwise it waits (`romm_states::Game::pending`).
- **Newer.** RomM's comes when it is not this Pocket's own (`Game::agreed`, per core: what this Pocket sent or took
  last) and the one here isn't newer play (`romm_saves::ours_newer` on the file time against the `played` label). A
  Continue in use is never replaced: taken by a start that didn't end, a crash's retry, an older player's raw one, or a
  moment whose save didn't reach the card (`.battery-unsaved`).
- **Writing.** The download goes into `<data>/romm/state-work/down-<id>-<md5>.part` (a cut one goes on from there at
  the next start), is checked (RomM's size, the MD5 label, `state_file`'s own checksums for an old one) and packed (a
  plain one, above), written beside the Continue
  under a hidden name, synced and read back, with the played time as its file time. Then, under `romm_saves::Gate`
  (no game started since the sync began, still wanted, the Continue still the one decided on): the mark is written and
  one rename puts RomM's over the Continue here, so there is never a moment without one. The Continue here was set
  aside under a second name before the gate (`slots::prepare_prev_kept`: a hard link, a copy on a card without links)
  and becomes Previous quit with its picture only after that rename (`slots::commit_prev`, as a Quit does). Should the
  rename fail, the mark goes back and what was set aside goes: the Continue and Previous quit stay as they were. Only
  renames under the gate, so a start never waits for a card write.
- **When.** Before a start, after the save's sync (`SAVES_BEFORE_START`), at most `CONTINUE_BEFORE_START` (8 s) more;
  then the download stops and the start goes on with the Continue here. After a game (`main.rs` passes the session's
  core and start time): a Continue the session wrote (`note_session`: the file's time after the start) waits in
  `<data>/romm/state-sync.json` and goes up after the save's sync; offline it goes with the next sync of that game
  (the retry after each read of the list).
- **Size.** Up to `romm_states::MAX_STATE` (48 MB: the compressed file on the card, and the moment that goes up). Measured raw sizes (docs/HOST.md): 2D consoles
  well under 1 MB (gpSP 416 KB, armGBA 788 KB, PC Engine 78 to 167 KB), PS1 about 4.5 MB, Saturn 8.8 MB, N64 16 MB,
  PSP up to 40 MB; the `.z` file is smaller. A bigger one stays on the Pocket. RomM's own limit is 512 MB.
- **Older RomM.** A server that answers 404 or 405 to `POST /api/states` or to the labels has no states (or no labels
  on them): the Continue that waited is dropped, and no new one goes up for a week (`Book::no_states_at`), then the
  server is asked once more. The save sync goes on as before.
- **Hardcore** (RetroAchievements) starts from the in-game save: no Continue comes for it. Standalone emulators keep
  their states their own way: not synced.

## Android

`usesCleartextTraffic="false"` keeps Java's HTTP from plain `http://`, which is what a RomM at home usually is
(`http://192.168.x.y:8080`). So `http://` goes through `romm_net::Plain` (std `TcpStream`, HTTP/1.1, lengths and chunked
bodies, redirects only within the same host and plain HTTP), and `https://` through `RommHttp.java` (Android's
certificate store). Binary answers (covers) go through `fetch` into a file, never through the bridge's text.

## No answer

Without an answer the status is 0 and everything goes on as before: a save waits, a download keeps its part. Only the words
differ (`Answer::failure`, `Fetched::Unanswered`):

| `Failure` | Linux | Android |
|---|---|---|
| `NoTool` | curl can't be found | never |
| `UnknownName` | curl ends with 6 | `UnknownHostException`, and `Plain`'s lookup |
| `Untrusted` | curl ends with 60 | a certificate error in the cause (`RommHttp.why`) |
| `Unreachable` | everything else | everything else |

Without a network no name is found, so `UnknownName` needs a route (`romm_net::has_route`); else it is `Unreachable`.
A name or a certificate is told even when a part of the file is there already or the server sent a redirect first; any other
end of such a download is `Broke`. A download of a whole shelf ends at the first of these four and says why
(`romm_download::run_batch`); a single game the server doesn't have (404) is counted, and the next one follows.

Certificates are always checked. curl starts with `-q`, so a `.curlrc` in the home folder can't switch the check off or
write the token into a trace.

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
- `cargo test --lib romm_installs`: a made-up RomM that keeps requests as RomM does (pending, taken, ended): the
  record's flag (written once, other flags kept), a game sent and landed in its folder and on the shelf, a game already
  on the card, an older server (405) and a refusing one (404, 403, 401) asked once, failed downloads (wrong size, file
  gone, no system) leaving nothing, Wi-Fi gone part way (resumed, then failed after three tries), nothing asked while a
  game plays, a game's start stopping a download, an outcome reported again.
- `cargo test --lib romm_bios` (through `romm_net::Plain` against a local HTTP server): the button's run, a file there
  in other letters or another BIOS folder, names that would leave the folder, where known files go, 403 and pairing again,
  a first download's system once, offline, a wrong checksum. `cargo test --bin pocket-ui bios_start`: a first download's
  start brings the BIOS, and a refused or broken answer still starts the game. `tests/romm_server.rs`
  `bios_files_come_from_a_real_romm`: a made-up firmware file put on the real RomM, downloaded both ways, a file on the
  card kept, a pairing approved without `firmware.read` refused; it removes the file, tokens and devices again.
- `cargo test --lib romm_saves`: every case of `decide`, a cut or wrong download, 409, a clock never set, offline, the
  gate, a broken book, the save history's way; `pocket_sync::net` tests that a RomM game is left out both ways.
- `cargo test --lib romm_page`: every line and row of the page, the choice between two saves (what it shows, one choice
  at a time) and what follows each end of `choice::resolve`.
- `cargo test --lib romm_states`: a Continue going round two Pockets byte for byte (marks beside and in the recent
  games), another core's left alone on both sides, a Continue another core made here never replaced, Previous quit
  with its picture, newer play here kept, the save that goes with it, a cut, wrong or offline download changing nothing
  and going on later, a game starting meanwhile, a Continue in use, another app's states, labels that didn't go on,
  waiting offline, the size guard, a sync no longer wanted; the upload a plain state (no `PCKSTZ` header, a `.state`
  name, the MD5 of the moment) that lands packed and reads back byte for byte, a 0.11 Pocket's packed Continue still
  taken, and Sync Continue states off (nothing up or down, the in-game save syncing on).

## Not yet

- Save slots to and from RomM, memory cards and save folders.
- A game whose folder has folders in it, and games that are archives RomM unpacks.
