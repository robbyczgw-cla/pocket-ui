# Web companion: protocol, endpoints, threat model

The web companion serves the player's library to a browser on the home Wi-Fi or the tailnet (Wi-Fi since 0.5): browse and search, edit status, notes,
stickers, favourites, smart shelves and the preferred version, upload games, BIOS files and PortMaster files, play
time, the battery history and a screenshot. User guide: [user/web-companion.md](user/web-companion.md). Code:
`src/web/` (library), `src/web_page.rs` (Settings → Connections → Web companion's state), `src/app_web.rs` (the App's side).

> **Status** (ledger: [STATUS.md](STATUS.md)): built and tested on a desktop (unit tests, the API end to end over real
> sockets with a stand-in tailscaled and a stand-in App, the page in headless Chromium against `examples/web_dev.rs`).
> **Smoke-checked on a Mini V2 over a real tailnet** (2026-10-24, after the review fixes): see
> [Device checks](#device-checks-partly-done), where the rest is still open.

pocket-ui runs as root. The companion is therefore built small, with no new crate (std, `libc`, `sha2`, `base64`,
`serde_json`, `png`, all already in the tree) and no shell anywhere.

## Threads and what it costs

| State | What runs |
|---|---|
| Off (the default) | Nothing: no thread, no socket. `App::web_sync` returns at its first line; `web::Shared` is not even made until the Settings page opens |
| On, no browser | A supervisor thread in `poll` on its listening sockets and a wake pipe, waking every 30 s to compare the Tailscale and Wi-Fi addresses (one `getifaddrs`); three workers blocked on a channel. All four at nice 19 and the idle I/O class (`web::lower_priority`) |
| On, a browser | One worker per request (`Connection: close`, one request per connection). Reads come from the App's files and a library cache (five minutes; read again after an upload). Edits go to the App as `UserEvent::Web(Event::Edit)` and are applied with the same functions a button press uses; the worker waits at most 3 s (`web::EDIT_WAIT`) for the App to take the edit. Who comes first wins (`web::EditReply`): the App claims the edit right before it changes anything, the worker marks it expired when it gives up, so an edit the browser was told failed is never applied later |
| A game runs | Everything but `/api/session`, `/api/status`, `/api/screenshot` (one `grim` capture per 10 s at most, otherwise the last picture again), `/api/pair`, the live game table (`/table`, `/api/table`, `/api/table/manual`, `/api/table/guide`, `/api/table/note`, `/api/table/upload`) and the pieces of an upload already started (`/api/upload/part`, `/cancel`) answers `503 {"playing": true}`. An upload under way pauses between 256 KB chunks until the game ends (and gives up after 30 minutes); a save or state being put back stops instead, with nothing changed |
| Switched off | The listening sockets close at once; `Server::stop` waits for the supervisor at most 1 s (it never blocks: the queue-full `503` is one non-blocking write) and never for a worker. Workers close what is still queued unanswered, an upload stops at its next chunk and removes its temporary file, an edit still on its way to the App is answered "off" and not applied |
| On, but the port can't be opened | The supervisor keeps the reason (`Shared::problem`: port 80 in use, not allowed) and tries again every 30 s; Settings → Connections → Web companion shows **Not listening** and the reason instead of "Waiting for Wi-Fi" |

The UI thread's share: `web_sync` per loop turn, which calls `WebUi::turn` (start when due, then a few comparisons;
stores into `Shared` only when the game, Curator's index or the private-screen flag changed; a start that failed is
tried again after 30 s, never per frame), the edits themselves, and, after a game upload, swapping in the library the worker has
already read (`Edit::LibraryChanged(Systems)`), only on Home or the Settings list and never in a game. The server
starts `START_AFTER` (3 s) after pocket-ui, never in the way of the first frame. Settings → Connections → Web companion redraws once
a second only while the pairing code is shown.

Upload readers report bytes to `web::transfer` across HTTP requests. Each transfer wakes the page on the first
read and at most once per 150 ms thereafter. A short piece restores its starting offset. The rate drops to zero
after a second without data. After six seconds the page goes back to the last saved file or the address alone.
The next read brings progress back. Only a successful final placement counts, including for restores.

## Where it listens

`net::plan` takes, on port 80, (1) the addresses of interfaces whose name starts with `tailscale` and whose address
is in Tailscale's ranges (100.64.0.0/10, fd7a:115c:a1e0::/48), and (2) since 0.5 the Wi-Fi's IPv4 address (`wlan0`,
the USB adapter found at the start on a handheld without a Wi-Fi chip (`net::wifi_iface`, as the Wi-Fi page),
`POCKETUI_WIFI_IFACE` in the virtual device) when it is a home network's (`net::is_home`: 10/8, 172.16/12, 192.168/16,
169.254/16, and 100.64/10, which phone hotspots hand out). Never `0.0.0.0`/`::`, never loopback, never IPv6 on the
Wi-Fi (a global IPv6 address may be reachable from the internet), never a public Wi-Fi address, never another
interface. Each socket is bound to its address **and** tied to its interface with `SO_BINDTODEVICE` (`net::bind`): on
Linux's weak host model, a packet for 100.x arriving on wlan0 would otherwise be accepted. Every accepted connection is
checked again (`net::peer_allowed_on`: a Tailscale address on the Tailscale socket, a home-network address on the
Wi-Fi socket) before a worker sees it; refusals are counted in the log. A CGNAT address that a phone hotspot hands to
wlan0 counts as the Wi-Fi's, because of the interface name (`Listen::lan`). When Tailscale or the Wi-Fi comes up later
or an address changes (another network), the supervisor notices within 30 s, opens the new socket and closes the old;
the plan includes the interface's index, so a `tailscale0` made anew by a restarted tailscaled with the same name and
address is listened on anew too (a socket tied to the old index would hear nothing). When the Wi-Fi socket opens, the
Pocket's mDNS name is read from avahi-daemon's process title (`net::mdns_name`, "avahi-daemon: running
[SM8250.local]" on ROCKNIX); without avahi (the Brick's card) there is none and the page shows the address only.

**Android** (the handheld view, since 0.12): `net::plan` is `net::plan_android` on port 8080 (`web::PORT`, `port_for`:
an app may open no port below 1024). It listens only on the networks Android itself names Wi-Fi or Ethernet:
`NetworkRule.lanLinks` (android/java) lists, from `ConnectivityManager`, every network with the Wi-Fi or Ethernet
transport, no cellular transport and `NET_CAPABILITY_NOT_VPN` (never mobile data, never a VPN's tunnel), with its
interface and IPv4 addresses (`net::android_links`, `net::parse_lan_links`). `net::plan_android` takes the
home-network IPv4 addresses that are on that interface now (`getifaddrs`). An interface's name alone never counts
(carriers hand out private and 100.64/10 addresses too, vendors name interfaces as they like), and when Android names
no such network or can't be asked, nothing listens. The plan is made again every 30 s like Linux's. Every Android socket
is `lan`: the Tailscale app's daemon answers no app, so nobody is the owner's device, every browser pairs with the code,
and the page has no **Your Tailscale devices** row (`web_page::ROWS_ANDROID`). An app can't use `SO_BINDTODEVICE`, so
the socket is bound to its address alone (`net::bind`); `peer_allowed_on` still refuses every peer outside the home
ranges. Uploads go into the first ROMs folder the view reads (`android_handheld::roms_roots`, `Roots::default`), where
shared storage has no hard links or `RENAME_NOREPLACE`: there the name is taken first with `O_CREAT | O_EXCL`
(`create_new`) and the rename replaces only that empty file, so a file that is there or appears in the same moment is
never replaced (`files::shared_storage_rename`). Saves stay the player's (`/api/saves*` answers `{ "android": true }` or `409`; the
Saves tab names Settings › System › Save backup).

## Who gets in

1. **Host check** (DNS rebinding): `Host` must be one of the Pocket's names from tailscaled (host name, MagicDNS name,
   its first label), its mDNS name on the Wi-Fi, or an address it listens on; otherwise `421`.
2. **Principal** (`api::Ctx::principal`):
   - a paired browser: cookie `pocket_session` (32 random bytes, base64url; `HttpOnly; SameSite=Strict; Path=/`,
     a year). The Pocket keeps only SHA-256 of the token in `<data>/web/browsers.json` (folder 0700, file written
     atomically), with a public id, a name from the User-Agent (and the tailnet device's name) and dates. At most 16
     browsers; pairing a 17th forgets the one unused longest. Revoking deletes the entry. An entry paired more than a
     year ago (`auth::SESSION_LIFETIME`, the cookie's `Max-Age`) is refused and forgotten on the Pocket too. Every
     cookie of that name the browser sends is tried, so one set for a wider domain by another site can't hide it.
   - the owner's device, when Settings → Connections → Web companion → Your Tailscale devices is **Open** (the default): tailscaled's
     LocalAPI `whois` for the peer address (over `/run/tailscale/tailscaled.sock`, HTTP/1.0, 2 s limit, answers kept a
     minute, dropped when "Your Tailscale devices" changes) must name the same user id as this node's `status`, neither
     of them tagged (`net::owner_allows`). A device shared into the tailnet by another user, or a tagged one, needs a
     code. The unit of trust is the Tailscale **account**, not the device: every untagged device of the owner's
     account gets in (the manual says so), and revoking a paired browser on such a device does not lock it out while
     the switch is Open. **Only on the Tailscale socket:** a connection on the Wi-Fi socket (`Conn::lan`) is never
     asked about with `whois` and is never the owner, so every browser on the Wi-Fi pairs with the code, the owner's
     phone too (when it opens the Wi-Fi address).
3. **Pairing** (`auth::Pairing`, `POST /api/pair`): Settings → Pair a browser makes a six-digit code from
   `/dev/urandom` (rejection sampling, uniform), valid five minutes, for one browser. Five wrong tries end it; leaving
   the page ends it. At most one try a second is tried, whichever connection it comes from and whether a code is
   showing or not; a try within that second is turned away at once with `429` (`api::PAIR_WAIT`, not tried, no try
   spent), so no worker ever sleeps on the gate and the three workers never starve behind tries. A wrong code and a try without a
   code get the same answer (`api::NOT_PAIRED`, no count of tries left), so nobody can watch for the moment a code
   appears. The QR code holds `http://<address>/#pair=<code>`, the first address on the page: the Wi-Fi's when it
   listens there (every browser at home can open it), else the tailnet name. The fragment never reaches a server or a
   log. The same code, limits and expiry on both networks.
   `GET /api/session` does not say whether a code is showing.
4. **CSRF**: every `POST` needs `X-CSRF-Token` = the first 16 bytes of HMAC-SHA256(key, principal) in hex, where the
   key is 32 random bytes in `browsers.json` that never leave the Pocket. The page gets it from `GET /api/session`,
   which another site can't read (no CORS headers are ever sent, so no preflight passes either).
5. **Origin**: a `POST`, and any `/api/` request, is refused (`403`) when `Sec-Fetch-Site` is present and not
   `same-origin`, or `Origin` is present and not this host and port. This also keeps a page of another site, open in the
   owner's browser (which needs no cookie), from causing a screenshot or reading anything.

## HTTP

`http.rs`, std only: one request per connection; the head at most 16 KB and 64 header lines, all of it within 15 s
of the accept (`HEAD_DEADLINE`, counted from when the supervisor accepted it, so time in the queue counts); a body
other than an upload's within another 15 s; an upload's body 60 s per read; only `Content-Length` bodies (`Transfer-Encoding` → `411`, two
lengths → `400`); JSON bodies at most 64 KB; methods `GET`, `HEAD`, `POST` (others `405`). A refused request's body is
drained for up to 1 MB / 1 s after the answer, so the browser reads the reason instead of a reset. Three workers and a
queue of 24; beyond that `503` with `Retry-After`. Every response carries:

```
Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; font-src 'self';
  connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'
X-Content-Type-Options: nosniff        X-Frame-Options: DENY          Referrer-Policy: no-referrer
Cross-Origin-Opener-Policy: same-origin  Cross-Origin-Resource-Policy: same-origin
Permissions-Policy: camera=(), microphone=(), geolocation=(), usb=(), payment=()
Cache-Control: no-store                (the page's own files: public, immutable, versioned with ?v=)
```

The page (`src/web/page/`: one HTML file, `app.css`, `app.js` and its feature scripts in plain JavaScript, the icon, the manifest, the two
Barlow faces) is compiled in (`assets.rs`). It loads nothing from elsewhere, has no inline script or style (`h()` and `svg()` refuse a `style` attribute; a colour known only at run time goes in as a CSS variable, `vars`), and puts
every text from the Pocket into the page with `textContent`. Every text of its own goes through `t("…")` (`texts.rs`, `GET /api/texts`) and its dates,
numbers and sizes through `Intl` in the Pocket's language (`locale()`), so the page speaks the language set on the Pocket;
`tests/web_page_texts.js` walks every view in a marked language and fails on English that skipped `t()`. Texts the
server writes (its error lines, PortMaster's instructions) are still English. The log names method, route, status and time, never a
query, a cookie, a code or an address.

## Endpoints

Ids are the first 16 hex digits of SHA-256 of a game's path; paths never travel. "Auth" is a paired browser or the
owner's device; every `POST` also needs the CSRF token and passes the origin check.

| Method and path | Auth | While a game runs | What it does |
|---|---|---|---|
| `GET /`, `/index.html`, `/table`, `/app.css`, `/app.js`, `/accounts.js`, `/table.css`, `/table.js`, `/cover-diagnostics.js`, `/icon.svg`, `/favicon.ico`, `/manifest.webmanifest`, `/fonts/body.ttf`, `/fonts/title.ttf` | no | yes | The page. Any other path needs auth and then is `404` |
| `GET /api/texts` | no | yes | The page's texts in the language set on the Pocket: `{"lang", "texts": {English: translation}}`. `texts.rs` reads every `t("…")` literal of the page's scripts (`texts::SOURCES`) and translates it with the Pocket's own tables (`assets/i18n/*.tsv`, `{n}`/`{s}` placeholders as there); what a table lacks stays English. Made once per language |
| `GET /api/session` | no | yes | `signedIn`, `via` (`paired`/`tailscale`), the name, the CSRF token; without auth only the version and whether a game runs |
| `POST /api/pair` `{"code"}` | no (origin check) | yes | A right code: the cookie. Wrong, or no code showing: the same `403` (`api::NOT_PAIRED`); one try a second, others at once `429` |
| `POST /api/logout` | yes | no | Forgets this paired browser and clears the cookie |
| `GET /api/accounts` | yes | no | Sign-in status and usernames, RetroAchievements display name and Hardcore, and whether ScreenScraper is available and enabled. RomM shows the server, user, save permission and any pending approval link and short code. No passwords or tokens |
| `POST /api/accounts/romm` | yes | no | Start pairing with `{server}` (HTTP or HTTPS). For RomM 4.8 and 4.9 use `{server, code}` with the eight-character code from your profile. The request fits in 4 KiB. Poll `GET /api/accounts` for progress |
| `POST /api/accounts/romm/cancel`, `POST /api/accounts/romm/logout` | yes | no | Cancel a pending browser request or confirm sign-out with `{confirm: true, pending: N}`. If the upload count has changed, the response shows the current status and the login stays in place |
| `POST /api/accounts/retroachievements`, `POST /api/accounts/screenscraper` | yes | no | A worker verifies `{username, password}` (4 KiB maximum). ScreenScraper must be on both when the request goes out and when the App saves the login. Turning it off cancels pending sign-ins. The App saves the RetroAchievements token or ScreenScraper login only after claiming the edit. Returns the same status as GET |
| `POST /api/accounts/retroachievements/logout`, `POST /api/accounts/screenscraper/logout` | yes | no | Remove the selected login and refresh the open pages, even with ScreenScraper off |
| `GET /api/status` | yes | yes | Now playing (name, system, since), whether a game is running, whether ScreenScraper is enabled, and `lens`: `{gen, state, waiting, shelvesRev}` (`state`: `ready`, `indexing`, `playing`, `restoring`) |
| `GET /api/screenshot` | yes | yes | The screen at half size as PNG (`grim`, 3 s limit); a new capture at most every 10 s (`X-Shot-Age`). While the Pocket shows any Settings page or a first-start step (`Shared::screen_private`, published by the App every loop turn and set before a pairing code exists), a grey placeholder with `X-Screen-Hidden: 1`, and the screen is not read |
| `GET /api/table[?id=]` | yes | yes | Active (or last played) game's table: game info, personal note, manual page count and bookmark, and local guide names (no paths) |
| `GET /api/table/manual?page=<n>[&id=]` | yes | yes | One scanned manual page as JPEG (16 MB max, JPEG header checked). While a game runs only pages already cached are served; a game that starts while an uncached PDF is being cut into pages stops that with `503 {"playing": true}` |
| `GET /api/table/guide?name=<file>[&id=]` | yes | yes | A discovered `.txt` or `.md` guide for the active game as UTF-8 text (matched by filename only, 1 MB max) |
| `POST /api/table/note` `{note?, manualPage?, guideLine?, activeGuide?, id?}` | yes (CSRF) | yes | Saves personal note and reading bookmarks atomically to `<data>/game-table/<system>/<stem>-<hash>.json`, through the same per-game serialized read-modify-write as the in-game reader (`game_table::update_state`), so a bookmark saved on the handheld at the same moment never brings back an older note |
| `POST /api/table/upload?name=<file>[&id=][&overwrite=1]` | yes (CSRF) | `.txt`/`.md` yes; `.pdf` no (`503`) | Streams a `.txt`, `.md` (1 MB max) or scanned `.pdf` (16 MB max, only when no game runs) guide into `<data>/guides/<system>/`; `409` if already present without `overwrite=1`. A game that starts while a PDF still streams or is being checked ends the upload with `503 {"playing": true}`, and the guide already there stays |
| `GET /api/library` | yes | no | Systems with counts and colours, favourites count, the number of games (`games`) and of games per play status (`statuses`), stickers (with counts), smart shelves (each with its `ref` for the Lens builder), limits |
| `GET /api/games?system=` \| `favorites=1` \| `sticker=<id>` \| `shelf=<index>` \| `q=<text>` \| `all=1` [`&st=<status>`][`&fav=1`][`&find=<words>`][`&offset=`] | yes | no | A list (600 per answer; search: 80 characters, 200 hits). `st` (a play status key; an unknown one is `400`), `fav=1` (favourites only) and `find` (every word in the name, any case, 80 characters) narrow any list and combine; alone they narrow all games. `total` is the narrowed count |
| `GET /api/game?id=` | yes | no | One game: the list row, note, file name, gamedb facts, `shots` (the times of its screenshots), Curator's versions |
| `GET /api/shot?id=&at=[&download=1]` | yes | no | One of the game's screenshots (HOME + A in a game, `src/screenshot.rs`) as PNG, or `&shelf=1` for a shelf picture, or `&poster=story|square` for a poster of the year (`year_shelf`): `at` is the time part of the file name (`YYYY-MM-DD HH-MM-SS`, optional ` (n)`); anything else is `404`. `download=1` adds `Content-Disposition: attachment`. 16 MB at most, PNG only |
| `GET /api/album` | yes | no | All album photos (`<data>/album/…`, JPEG + `album.tsv`), game screenshots, shelf pictures and the year's posters (`posters`, `postersTotal`) across the library, newest first, with `albumOn` and translated moment notes; no paths |
| `GET /api/album/photo?id=&file=[&download=1]` | yes | no | One verified album photo JPEG for the library game `id` (`file` must match an entry of `album.tsv`, plain file, JPEG magic, 4 MB max); `download=1` adds `Content-Disposition: attachment` |
| `GET /api/media/zip[?id=&scope=all\|album\|shots]` | yes | no | Streams an uncompressed (stored) ZIP (`Transfer-Encoding: chunked`) of all (or one game's) album photos, `album.tsv` and screenshots/shelf pictures/the year's posters (`year/`); stops if a game starts or the companion turns off; no secrets |
| `POST /api/album/delete` `{id,file}` | yes | no | Deletes one verified album photo on the App thread (`Edit::DeleteAlbumPhoto`) |
| `POST /api/shot/delete` `{id,at}` \| `{shelf:true,at}` \| `{poster:"story"\|"square",at}` | yes | no | Deletes one verified game screenshot, shelf picture or poster on the App thread (`Edit::DeleteScreenshot`) |
| `GET /api/update` | yes | no | Current version, available signed release (`current`, `available`, `summary`, `notes`, `size`), install step/progress, low-battery warning and last message |
| `POST /api/update/check` `{}` | yes | no | Starts a signed-channel update check on the App thread (`Edit::CheckUpdate`), never while a game runs |
| `POST /api/update/install` `{version}` | yes | no | Starts installing the offered signed release on the App thread (`Edit::InstallUpdate`) through the existing signed channel, never while a game runs |
| `GET /api/cover?id=[&kind=snap\|title]` | yes | no | The game's cover PNG from the covers folder (8 MB at most, PNG only); `kind=snap` or `title` the screenshot or title screen from the `snaps/` or `titles/` folder instead (404 for any other kind, and with Settings → Games → Box art & downloads → Game pictures on Box art only). `/api/game` lists the kinds the game has as `pictures` |
| `POST /api/cover/change?id=` | yes | no | Send a raw PNG (8 MB, up to 1024 pixels per side). The App saves a custom cover for this game and keeps the previous one |
| `POST /api/cover/reset?id=` | yes | no | Moves the custom cover to the backup folder and returns to automatic cover selection |
| `GET /api/diagnostics/status` | yes | no | App version, known model name and whether the export has any log events |
| `GET /api/diagnostics` | yes | no | ZIP attachment with `system.txt` and `pocket-ui.log`. Log entries use fixed names of recognised events |
| `GET /api/stats` | yes | no | Totals from `library.json` and `recents.json`: time, sessions, games played, per system, the top 30, and `history` (below), with every path removed |
| `GET /api/battery` | yes | no | `battery_history`'s last 48 hours |
| `GET /api/uploads` | yes | no | Where uploads may go: systems (with extensions), BIOS needs, ports waiting for files, free space, limits |
| `POST /api/upload/check?kind=…&size=` | yes | no | The name and place an upload would get, whether it exists, or why not (a check may make the target's folder) |
| `POST /api/upload?kind=rom&system=&name=` \| `kind=bios&name=[&sub=dc]` \| `kind=port&dir=&rel=&name=` [`&overwrite=1`] | yes | no (a running one pauses) | The body is the file (`Content-Length`). The page itself sends in pieces (below); this stays for `curl` |
| `POST /api/upload/start?<the same>&size=` | yes | no | Starts an upload in pieces: every check of a whole upload, the room for `size` bytes reserved until it ends, the temporary file made. `{ok, id, piece, path}`; `piece` is the size the page sends (8 MB, `files::PIECE`) |
| `POST /api/upload/part?id=&offset=` | yes | no (a running one pauses inside the piece) | One piece as the body (`Content-Length`). `offset` must be exactly the bytes the Pocket has, else `416 {received}` and nothing is read (a piece sent twice after a lost answer is not written twice); a piece cut off on the way is taken back (`400 {received}`) and may come again; past the size fixed at the start: `413`, the upload ends. Not the last: `{ok, received}`; the last puts the file in place and answers as `/api/upload`. Only the browser (or tailnet device) that started it adds to it |
| `POST /api/upload/cancel?id=` | yes | no | The page gave up: the temporary file goes, the room is free |
| `GET /api/saves?id=` | yes | no | The game's saves (`kind`: save, clock, card) and states (`slot`: continue, undo, slot with `n`; `picture`), by name, size and time (`saves.rs`). Which files are the game's: `game_files::saves_of`/`states_of`, as "Delete from the card" decides; on the Brick and dArkOS below `POCKET_CORE_SAVE_DIR` (`Roots::saves`) |
| `GET /api/saves/file?id=&name=` | yes | no | One of them as it is: `name` must be one the list names, else `404`; streamed, `Content-Disposition: attachment` |
| `GET /api/saves/zip[?id=][&states=1]` | yes | no | One ZIP (`zip.rs`: stored, data descriptors, no ZIP64, so at most 4 GB, else `413`): every save of the card as Settings' saves backup takes them (`backup_saves::on_card`), with `states=1` the states too, or with `id` everything of one game. Paths inside are the card's (`roms/gba/Game.srm`). Streamed with `Transfer-Encoding: chunked`; a game starting or the companion stopping cuts it off without the last chunk, so the browser reports a failed download |
| `GET /api/saves/all` | yes | no | Counts and sizes of the card's saves and states, whether each ZIP fits, how many saves backups there are |
| `POST /api/saves/check?id=&name=&size=` | yes | no | Where a file sent as `name` would go and what it would replace (`replaces`: name, size, time) |
| `POST /api/saves/upload?id=&name=[&replace=1]` | yes | no, and a game starting ends it | The body is the save or state. The place comes from the game, never the request: a save type (`game_files::SAVE_EXTS`) becomes `<game>.<type>` beside the game (the spelling of one there kept), a state's ending (`game_files::is_state_of`) `<game><ending>` in `<states>/<system>/`; the folder resolved inside the ROMs, states or saves folder. It arrives in the uploads folder; then the file in its place, if any, is copied into a saves backup (`backup_saves::create`, `Reason::BeforeRestore`, in `roms/backup/pocket-ui-saves`), and only then renamed into place. Without `replace=1` an existing file is `409`; a backup that fails changes nothing. 64 MB per save, 512 MB per state |
| `POST /api/saves/upload/start?id=&name=&size=[&replace=1]` | yes | no, and a game starting ends it | The page puts a save or state back this way (`saves::begin_pieces`): every check of `/api/saves/upload` at the start (the game from `id`, the place from the game, the kind of file, the limit, `409` without `replace=1`), the room for `size` bytes reserved, the temporary file made. `{ok, id, piece}`; the pieces then go to `/api/upload/part` and `/api/upload/cancel` as a game file's do. A piece that comes while a game runs, or after a game started and ended since the start (`Shared::games_started`), ends it with nothing changed (`500 "A game started. Nothing was changed."`). The last piece is put in place as a whole put-back (the one there backed up first) and answers as `/api/saves/upload` |
| `GET /api/pockets` | yes | no | Pocket Sync, read only (`pockets.rs`): on or off, each paired Pocket's name and `last` (synced, asked, failed, unreachable, busy, unpaired, bad, never) with `okAt`/`downSince`, the last 20 saves that came and went (game id and name when the library has it, the file name, the other Pocket's name), and the saves with an open question (`versions.json`, `Rec::asking`). From `peers.json` only names are read: no key, address or Pocket id leaves. Nothing pairs or syncs from here |
| `POST /api/game/favorite` `{id,on}`, `/api/game/status` `{id,status}`, `/api/game/note` `{id,note}`, `/api/game/rating` `{id,rating}` (0–5, 0 takes it away), `/api/game/sticker` `{id,sticker,on}`, `/api/game/preferred` `{id}` | yes | no | An edit, applied by the App |
| `POST /api/stickers/new` `{name[,id]}`, `/api/stickers/rename` `{sticker,name}`, `/api/stickers/delete` `{sticker}` | yes | no | Stickers, as Settings → Games → Curator's sticker pages do them |
| `POST /api/shelves/rename` `{index,was,name}`, `/api/shelves/delete` `{index,was}` | yes | no | Smart shelves, by place and old name (a shelf changed on the Pocket meanwhile is refused) |
| `GET /api/lens[?shelf=<ref>]` | yes | no | The Lens builder's filters in the Pocket's language, with limits, orders and `gen`; with `shelf` also that shelf's filters (`marks`) and those no game here has (`missing`) |
| `POST /api/lens/query` `{gen,ref?,facet,set}` | yes | no | How many games the filters leave, a suggested name, and for the group `facet` how many each value would leave (`counts`) or gives back (`taken`). `set` lists changes to the shelf `ref`, or to no filters: `{facet,key,mark}` with `include`, `exclude` or `off` |
| `POST /api/lens/games` `{gen,ref?,facet,set,order,offset}` | yes | no | Those games, 60 at a time |
| `POST /api/lens/shelf` `{gen,once,new \| ref,set?,name?,order?,pinned?,turnOnLens?}` | yes | no | Makes a smart shelf or changes one; only the filters in `set` change, all others stay as saved |
| `POST /api/lens/saved` `{gen,once}` | yes | no | What became of a save whose answer got lost: `saved`, `refused`, `not_saved`, `spent` or `restarted`. Never writes |

Errors are `{"error": "<a sentence for the page>"}` with the status: `400` bad request, `401` not signed in, `403`
refused (CSRF, origin, place, file type), `404`, `409` exists or changed, `411`, `413` too large, `421` wrong host,
`503` busy or a game runs, `507` no room.

### Play history

`web::set_history_source(fn(&Path) -> Option<serde_json::Value>)` registers a function (once) that `GET /api/stats`
calls with the data folder; its answer goes under `"history"`, `null` without one. `main()` registers
`play_history::stats_json` (docs/HISTORY.md, "Read API"; a function pointer stored in a `OnceLock`, nothing runs then).
It is called on a worker for each `GET /api/stats` (never while a game runs) and caches its result until the log or
the day changes; `Ctx::history` lets tests and the development server put their own in.

**No path reaches the browser.** The read API names each game by its full path (`games`, `came_back`, `completed`,
`recent`). Before the answer is sent, `api::without_paths` walks the whole value: every `path` field is removed, a
game that is in the library gets its hashed id instead (the same id as everywhere else, for a link to its page), and
any other string that starts with `/` or `\` becomes `null`. The test
`the_play_history_reaches_the_stats_page_without_a_single_path` checks the raw answer for `/roms/`, the data
folder and the word `"path"`.

The page: with `history`, **Play history** first (counted since, all-time time and sessions with what was carried
from before the log, a note when `damaged`; Week / Month / Year as buttons and in the address, `#/stats/year`; per
period the tiles, a bar chart per day or per week, the longest and current streak, most played, systems, came back,
completed, or "Not recorded: the history counts from …" when `not_recorded`, or "Nothing played in this period"),
the twenty recent sessions (without time: "it did not end normally"; undated: "before the clock was set"), then
**All time, by game** from the library. Without it: a sentence that Play history is off or empty, then the library
totals under **Play time**. Charts are drawn for the width they get and again when the window changes size.

## Uploads

`files.rs`. Three kinds of place only:

- **Games**: the system's folder from es_systems.cfg, only inside `/storage/roms`, never `ports`, `bios`,
  `portmaster` or `savestates`, never a system whose extensions are scripts or programs; the folder,
  once links are followed, must still be inside the ROMs folder and its first folder there must still not be one of
  those (a link `roms/gba` → `roms/ports` is refused); it is made if missing, one level below. The file is written
  through the resolved folder. The name must end in one of the system's extensions.
- **BIOS**: `roms/bios` (itself checked the same way), or `roms/bios/dc` for the files `hostsys` names there (the
  folder spelt as hostsys spells it, not as sent; not a link). No scripts, no programs.
- **PortMaster**: `roms/ports/<port>/<folder>/<relative path>` for an installed port that says it is not ready to
  run; `<folder>` is the one its instructions name (`port_files::place`), else none. Every folder
  on the way is made by us and must not be a link; at most 12 levels; no scripts (`.sh`, `.bash`, `.py`, `.pl`), no
  native code by name (`.so`, `.so.N…`, `.elf`, `.ko`, `.AppImage`, `.run`) or by content (a file that starts with
  the ELF magic is refused while it arrives and nothing is kept).

Names (`sanitize_name`): the last part after `/` or `\`; control characters, invisible ones (zero-width, writing
direction marks and overrides, the byte-order mark), look-alike slashes and `\ / : * ? " < > |` become `_`; no leading
dots or spaces (no hidden files, never `.` or `..`), no trailing dots or spaces; at most 200 bytes, the extension kept.
A relative path is cleaned segment by segment and refused for `..`, `.`, empty segments or a leading `/`.

Writing (`receive`): a hidden temporary file beside the target (`.<name>.<pid>-<n>.upload`, `O_CREAT|O_EXCL|O_NOFOLLOW`,
0644), `fsync`; then the target's folder is resolved once more and must be the very path it was written through (a
folder on the way that became a link meanwhile is refused); then `renameat2(RENAME_NOREPLACE)` (ext4, exFAT and FAT
take it), or a hard link and an unlink; a file system with neither refuses rather than check-then-rename. So an
existing file is replaced only with `overwrite=1`, which the page sends after asking; a link or anything but a plain
file in the target's place is refused. A short body, a write error, a game running for more than 30 minutes or the
companion being switched off remove the temporary file. Temporary files of an earlier pocket-ui (another pid) beside
the target are removed. Limits: 9 GB per game or port file, 128 MB per BIOS file, and the card keeps 256 MB free:
each upload reserves its size under a lock before a byte is read (`files::reserve`), so uploads at the same time
can't all count the same free space; a card whose free space can't be read takes nothing.

## Setting up RomM

Open **More → Accounts** and enter your server address. Choose **Pair with RomM**,
then **Open RomM to approve**. Check the address and the short code before you approve
the Pocket in RomM. The Pocket polls your server and finishes pairing even if you
close the tab. Return to Accounts to check the result or cancel a pending request.
You never enter your RomM password in the companion.

On RomM 4.8 and 4.9, open your profile in RomM, choose **Client API Tokens → Pair**
and enter the one-time code in the companion. This gives read access only.
To sync saves, choose **Pair again** after upgrading to RomM 5.0 or later.
Pairing again with the same server and username keeps pending saves and the sync
setting. Signing out or changing accounts clears that sync history. The card shows the
number of pending save and Continue uploads before you switch or confirm sign-out.
Downloaded games and local saves stay on the Pocket.

## Threat model

The Pocket builds the approval link from the chosen server and the short code.
It ignores the server's proposed link. Any authorised browser can choose a server
reachable from the Pocket and see a pending browser code. Use a server you trust.
Prefer HTTPS. With HTTP, traffic between the Pocket and RomM can expose credentials
to anyone monitoring that connection. The private device code and access token
never go to the companion browser. The Pocket sends them to RomM through the same
transport used by the handheld pairing screen. Linux passes the request to curl
through standard input. Protect the SD card, which holds the saved token.

Only one RomM pairing can run at a time across the browser and the handheld.
Starting a game or stopping the companion cancels a pending browser pairing.
The app checks for game launches again before committing the change. On systems
where RomM is disabled, the card is hidden and the endpoints reject changes.

The companion clears its request buffer, the sign-in body and the password strings it owns when it drops them.
That does not cover copies held by a browser, a network library or the operating system. RetroAchievements
uses a saved token. ScreenScraper needs the password for later requests and stores it in `screenscraper/login`.
On a card without file permissions, anyone with access to the card can read that file.

Assets: the device (pocket-ui runs as root), the player's files and saves, the library notes, the screen, and the player's service credentials. Trusted:
the Pocket's own files and es_systems.cfg, tailscaled and its LocalAPI socket (root only), the player at the Pocket.
Out of scope: someone with SSH or the card in hand.

| Attacker | Can reach the port? | What stops them |
|---|---|---|
| A device on the same Wi-Fi | Yes, while the companion is on | Pairing requires the code shown on the handheld. The browser gets five attempts per code, at most one per second. The browser uses plain HTTP on Wi-Fi. Anyone who can monitor that traffic can read the pairing code, session cookie and any RetroAchievements or ScreenScraper password entered in the browser. Use a trusted network. |
| The internet | No | The Wi-Fi socket takes only home-network peers and only binds a private IPv4 address (no IPv6 on the Wi-Fi), so a router forwarding port 80 reaches nothing; the tailnet through tailscaled's WireGuard |
| Another user's device on the tailnet (shared node) or a tagged node | Yes, if the tailnet's ACLs allow | `whois` names another user or a tag: a code is needed, which only the Pocket's screen shows. Guessing: one try a second, five per code, 1 in 200 000 per code |
| The owner's own device, with a malicious website open | Yes (the browser can send requests to 100.x) | No CORS; the origin check refuses requests marked cross-site; writes need the CSRF token, which the other site can't read; `SameSite=Strict` cookies; the Host check stops DNS rebinding; `X-Frame-Options`/`frame-ancestors` stop framing |
| A paired browser that is lost | Yes | Revoke it in Settings → Connections → Web companion → Paired browsers; the token is useless from then on (only its hash was kept) |
| A malicious authorised user (the owner or a paired friend) | Yes | An authorised browser can see account names, replace logins and sign out of any service, even in Kids mode. The account API never returns saved passwords or tokens. The browser can read library data and covers and can see the screen outside Settings and first start. Uploads are limited to the destinations above. Overwrites need confirmation. In `ports/`, only installed ports waiting for data can receive files. A port may interpret its own data as code, including Lua or game bytecode. Trust anyone who can upload files as you would someone with access to the file share. |
| Someone using the owner's Tailscale account on another device (family, a server added with the owner's key) | Yes | With "Your Tailscale devices" Open, nothing: the trust unit is the account (the manual says so). Code makes every browser pair, and revoking then locks a device out |
| A slow or flooding client | Yes, on either network | Three workers share a queue of 24. The server allows 15 seconds for request headers and returns `503` when the queue is full. RetroAchievements and ScreenScraper share one sign-in worker. RomM has its own pairing worker. Other sign-ins get `429` immediately. Sign-out needs no service request. Workers run at low priority to keep games and menus responsive. |

### Security self-review (2026-10-23)

Done endpoint by endpoint against the code above, with a test for each property in `src/web/tests.rs`:

- **Static files**: a fixed table; no path is mapped to the file system, so `..`, `%2e%2e` or encoded slashes have
  nothing to reach (`/../../etc/passwd` → `401`, then `404`). Index served with the version only.
- **`/api/session`**: unauthenticated it tells the version and whether a game runs, nothing more (the pairing state
  was removed in this review). The CSRF token only to an authenticated principal.
- **`/api/pair`**: origin-checked; JSON at most 64 KB; codes from the kernel's random source, uniform; compared in
  constant time; one tried a second (others `429` at once); five per code; used once; the cookie's token 256 bits, stored hashed.
- **`/api/logout`**: CSRF; removes only the caller's own entry.
- **`/api/status`**, **`/api/battery`**, **`/api/library`**, **`/api/games`**, **`/api/game`**, **`/api/stats`**:
  read-only; ids are hashes looked up in the library, never paths; query text bounded; responses carry no paths
  (only the file name of a game) and `no-store`. The play history inside `/api/stats` comes with full paths and
  leaves without them (`without_paths`, reviewed 2026-10-23 when the history was wired).
- **`/api/cover`** uses the library game to locate its PNG and prefers the custom cover when present.
  The custom file name is a digest of system and ROM path. The browser's file name is discarded. Cover edits pass
  the ordinary CSRF checks and reach the App via `Edit::Cover`. The App checks that the game still exists and that
  no game is running before saving. It keeps each previous custom image under `covers/.custom/backups/`.
- **`/api/diagnostics`** exports the app version, a known model name and up to 200 recognised events from the
  last 256 KiB of the current app log. Each event is written as a fixed identifier such as `game.started`. The export drops the original
  text, timestamps and values. Settings, account files and pairing state
  are outside the package. The attachment uses `Cache-Control: no-store`.
- **`/api/screenshot`**: authenticated; `grim` started without a shell, 3 s limit, one per 10 s; a page of another
  site can't trigger it in a modern browser (origin check) and can't read it in any.
- **`/api/uploads`**: read-only.
- **`/api/upload/check`**: `POST` with CSRF since this review (it may make an empty target folder).
- **`/api/upload`**: CSRF; kinds and places as above; name and path cleaning (NUL, control, invisible and look-alike
  characters, `..`, absolute paths, links on the way and in the target's place); size limit and free space before
  reading; atomic, no-replace rename; cut uploads keep nothing; `RENAME_NOREPLACE` closes the race with a file
  appearing meanwhile.
- **Uploads in pieces** (`/api/upload/start`, `/part`, `/cancel`; `files::Partial`, `files::Pieces`; 25.11.2026: Chrome on
  Android broke off a 1.62 GB PS2 disc sent in one request at once, so the page reads 8 MB at a time with
  `file.slice().arrayBuffer()` and sends each piece on its own): the same checks as `/api/upload` at the start, with the
  size fixed there and its room reserved until the upload ends; a random 64-bit id tied to the principal that started it;
  each piece must start exactly where the file stands; the program check reads the first bytes across pieces; the file is
  put in place only after the last byte, the same way. An upload nothing arrived for in an hour (`PIECE_IDLE`), one the
  same browser starts again for the same target, one cancelled and every one under way when the server stops is dropped
  with its temporary file; the start of the server sweeps those an earlier run left. The log says start, end and why one
  stopped, with sizes and status codes only. Saves and states put back go the same way (`/api/saves/upload/start`,
  `saves::PieceSave`): the game and the place are fixed at the start and never come from a piece; after the last piece
  the file takes its place as a whole put-back's does, and a game that started meanwhile (even one already over) ends
  it with nothing changed.
- **Edits** (`/api/game/*`, `/api/stickers/*`, `/api/shelves/*`): CSRF; values typed and bounded by `library_meta`
  (note and sticker lengths) and `curator::prefs` (shelf names); applied on the UI thread through the App's own
  functions, so the files are never written by two threads.
- **`/api/lens*`** (`lens.rs`): counting reads a snapshot the UI thread publishes (`CuratorShare`), one count at a time; a
  second gets `429`. A save is written on the UI thread after it has checked `gen` and the shelf's `ref` again, so a library
  or shelf that changed meanwhile answers `409` with a `code` and nothing is written. `once` is the page's random mark for one
  press: the same mark never saves twice, also when the answer was lost. Filters are bounded in number and length.

Changed in this review: the "Also on Wi-Fi" option was removed (the companion listens only on Tailscale); the origin
check covers every `/api/` request; the upload check became a `POST`; pairing tries are serialized across
connections; the head of a request has a total deadline; `/api/session` no longer tells whether a code is showing;
the BIOS folder itself must stay inside the ROMs folder and its `dc` subfolder is spelt as hostsys spells it; port
uploads refuse scripts; invisible and look-alike characters are cleaned from names; temporary files of an earlier run
are swept; `blob:` images are allowed for the screenshot.

Known limits: plain HTTP inside the tailnet (WireGuard encrypts it; a certificate would need Tailscale's HTTPS
feature, which is a tailnet-wide setting) and on the Wi-Fi (not encrypted: someone on the same Wi-Fi can read a code
or a cookie; accepted for a home network, 0.5); the cookie has no `Secure` flag and can't carry the `__Host-` prefix for
that reason. A paired browser stays valid for a year unless revoked. Uploaded files are root's (0644), like files
copied over SSH.

### Independent review (2026-10-24) and what was done

An independent review found one crash and eighteen smaller
points. Each fix has a regression test (`src/web/tests.rs`, section "security fixes of 2026-10-24", and `app_web.rs`'s tests).

| | Finding | Done |
|---|---|---|
| F1 | `web_start` called `web_sync`, which called `web_start`: switching on more than 3 s after the start (and every start with it on) overflowed the stack | Fixed: the lifecycle lives in `WebUi` (`turn`, `start`, `stop`, `publish`, `set_prefs`); starting never calls back into the loop. `App::web_sync` and the Settings switch call those functions; tests run them as the App does (on at the start after 3 s, on later, off, on again, a failed start waiting 30 s, pairing). The App itself needs a display and an event loop and is not built in tests; that path is the device check below |
| F2 | No total deadline for a body; the head's deadline started at the worker | Fixed: a non-upload body has 15 s after the head; the head's 15 s count from the accept |
| F3 | The supervisor wrote the queue-full `503` blocking; `stop` joined it on the UI thread | Fixed: one non-blocking write (`server::reply_busy`); `stop` waits at most 1 s |
| F4 | The screenshot could capture the pairing code and other Settings screens | Fixed: hidden while any Settings page or first-start step shows, and from before a pairing code exists; a placeholder says so |
| F5 | "No code" answered at once and differently: an oracle for when a code appears | Fixed: one answer a second for every try, the same text, no count of tries |
| F6 | Paired browsers never expired on the Pocket | Fixed: a year after pairing, as the cookie |
| F7 | Switching off let queued requests, edits on their way and uploads finish | Fixed: queued connections are closed, edits are answered "off", an upload stops at its next chunk and keeps nothing |
| F8 | A cover was read whole before its size was checked | Fixed: the size first, then a bounded read |
| F9 | Uploads at the same time shared one free-space check; unknown free space passed | Fixed: a reservation under a lock; unknown free space refuses |
| F10 | Port uploads were not a code-execution boundary | Native code is refused by name and by ELF content; the threat model now says what remains (engine data formats, placeholders), the same as the file share |
| F11 | A folder checked once could be swapped for a link before the rename; a plain-rename fallback | Fixed: written through the resolved folder, resolved again before the rename; the plain-rename fallback is gone |
| F12 | A link inside `roms` could lead into a `NEVER` folder | Fixed: the first folder is checked again after resolving |
| F13 | A `tailscale0` made anew with the same address kept a dead socket | Fixed: the interface index is part of the plan |
| F14 | Trust is per account; whois answers kept a minute | The manual says what Open means; whois answers are dropped when the switch changes. A device removed from the account in Tailscale may still get in for up to a minute: accepted, as asking tailscaled on every request would cost a LocalAPI call each |
| F15 | The history scrubber only looked at `path` fields | Fixed: keys with slashes go, and any text that starts with a slash, mentions `/storage/`, `roms/`, the data folder or the ROMs folder |
| F16 | Another site's cookie of the same name could hide the real one | Fixed: every cookie of that name is tried |
| F17 | A broken escape in the address stopped the page | Fixed: decoded with a fallback |
| F18 | Sticker and shelf numbers were cut to 32 bits | Fixed: refused when they don't fit |
| F19 | A worker panic is permanent; lock poisoning | Not changed as suggested: pocket-ui is built with `panic = "abort"`, so a panic anywhere ends the process (and the launcher starts it again); `catch_unwind` can't help and poisoned locks never outlive it. Instead the one indexing found in a reachable path (`shrink_png` with a picture whose pixels don't match its size) refuses such a picture; no other reachable panic was found |
| F20 | Android listened on any vendor-named interface with a private or 100.64/10 address the route out gave, without Android's word on its transport | Fixed: only networks `ConnectivityManager` names Wi-Fi or Ethernet, never cellular or a VPN (`NetworkRule.lanLinks`, `net::plan_android`); none named, nothing listens |
| F21 | Android kept listening with the view in the background or the screen off | Fixed: `HandheldActivity.onPause`/`onResume` and `android_suspended` tell `App::web_in_front`; behind, the server stops and the pairing code goes; in front, it starts again when on |
| F22 | An edit whose request had timed out stayed in the loop's queue and was applied after the browser heard it failed | Fixed: `web::EditReply`, one atomic claim; the App applies only an edit it claimed before the request gave up |
| F23 | Android's shared-storage upload without `overwrite` checked and then renamed: a file made in between was replaced | Fixed: the name is taken with `create_new` (`O_EXCL`) first, the rename replaces only that empty file (`files::rename_reserving`) |
| F24 | The pairing gate slept under its lock: tries from several connections held all three workers | Fixed: one try a second, others `429` at once without sleeping |
| F25 | A favourite the card refused to save answered 200; a shelf rename could give two shelves one name, so a stale delete could meet the other | Fixed: `Favorites::set_saved` reports the error and keeps the list as saved; shelf names are unique (`unique_shelf_name`, `shelf_name_taken`), a browser's change to a shelf whose name is shared is refused |
| F26 | A search was cut to 200 before its filters; all games were sorted whole before filtering; the page showed only the first 600 | Fixed: filters first, then the cap or the sort; the page adds the next 600 with **Show more** |
| F27 | Covers, snaps, title screens, screenshots and album photos were read through links | Fixed: `files::read_inside` opens with `O_NOFOLLOW` and serves only a file the kernel opened inside the data or screenshots folder |

## Working on it

```sh
cargo run --release --example web_dev -- --port 8737 [--empty] [--playing] [--no-history]
```

serves `http://127.0.0.1:8737` as the owner's device sees it and `http://127.0.0.1:8738` as another user's device
(the pairing page; the code is printed) with a made-up library, covers, play time, a smart shelf, a port waiting for
files and 40 hours of battery, in `/tmp/pocketui-web-dev`. `--empty` has no games at all; the Stats page gets made-up play history over the made-up games
(`play_history::demo`, given with full paths as the real one is), `--no-history` leaves it out. These sockets are bound by
address only, for development. `node scripts/web-shots.mjs http://127.0.0.1:8737 <out> library system/gba upload stats`
takes the page as a phone and a computer see it, dark and light (`CHROME=…`, and `CHROME_ARGS=--no-sandbox` on a
Linux host without user namespaces). Settings → Connections → Web companion: `--snapshot web[:off|:none|:waiting|:busy|:pair|:browsers|:revoke][:<row>]` (`busy`: port 80 taken); with `POCKETUI_ANDROID_PROFILE=1` the Android page (three rows, port 8080, home-network notes).

## Device checks (partly done)

Done on the Mini V2 (2026-10-24, `63d7030`): checks 1 and 2 in part. Off means nothing listens and no `web` thread
runs; switching on more than 3 s after the start does not crash; it listens only on the Tailscale addresses and
refuses the Wi-Fi address; a restart with it on works; the session API answers over the tailnet; the stats carry no
paths; with Settings open the screenshot is a placeholder (check 5, first half). Not done: pairing with a code
(3), uploads (4), a running game and the latency comparison (6).

1. Off (default): `ss -ltnp` shows nothing on port 80, `ps -T` no `web` threads. Then switch it on in Settings
   (more than 3 s after pocket-ui started: the path that once crashed), off, on again; restart pocket-ui with
   it on: it starts listening about 3 s after the start, and pocket-ui keeps running.
2. On with Tailscale connected: port 80 on the `100.x` and `fd7a:…` addresses with `%tailscale0` and on the wlan0
   IPv4 address with `%wlan0`; from another device on the same Wi-Fi, `curl http://<wlan ip>/` gives the page and
   `/api/library` `401` until it pairs with the code; `curl --interface wlan0 http://100.x/` (with a route) fails; from a
   tailnet device the page opens. Another Wi-Fi network: within 30 s it listens on the new address, not the old.
3. Owner's device opens without a code; a device of another user (or Your Tailscale devices = Code) gets the
   pairing page; the QR code pairs; five wrong codes end the code; revoking ends a browser at once.
4. Uploads: a GBA game appears on Home after returning there; a BIOS file ticks off its line; a port's files move in
   at the port's start; a 2 GB upload over Tailscale, and one cut off midway (nothing left in the folder).
5. With Settings → Connections → Web companion → Pair a browser open, the page's Screenshot shows "Hidden"; on Home it shows the
   screen. Switch the companion off during a large upload: the page reports it, nothing is left in the folder.
6. A game running: the page says so; Now playing and the screenshot work; `scripts/latency.sh --compare` with the
   companion on and off shows no difference in start, menus and switching.
