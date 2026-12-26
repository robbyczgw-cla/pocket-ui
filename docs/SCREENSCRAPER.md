# ScreenScraper as a source of box art and the box's other faces

In 0.8: the client, the storage and the index (tested against recorded answers and in live runs, below), the settings
row with its background run (`src/app_screenscraper.rs`) and the real spines on the shelf (below). The box backs and
labels in the game box and the insert animation are read by `media`/`insert_rig`/`game_box` (feat/screenscraper-labels). ScreenScraper ([screenscraper.fr](https://www.screenscraper.fr),
API v2: [webapi2.php](https://www.screenscraper.fr/webapi2.php)) has what the libretro thumbnail collection
([covers.rs](../src/covers.rs)) lacks: the box's back and spine, the whole box as a texture, the cartridge or disc label.

| Module | What it does |
|---|---|
| `src/screenscraper.rs` | The developer id (`dev`, `available`), the player's login (`login`, `save_login`, `forget_login`), systems (`system_id`), what a game is asked for by (`identity`), regions (`rom_regions`, `region_order`, `pick_media`), the pictures and their folders (`Face`, `path`, `existing`), the answers (`parse_user`, `parse_game`, `Quota`), what ends a run (`Refusal`, `refusal_for`, `day_over`), the index (`Index`), the client (`Client`) and the job (`run_until`) |
| `src/screenscraper_facts.rs` | What `jeuInfos` says besides the pictures: the description per language, genre, players, developer, publisher, years per region, rating (`Facts`, `parse`, `save`, `load`), and what of it the game card takes (`fill_card`); tests in `screenscraper_facts_tests.rs`, `tests/screenscraper_card.rs` (below) |
| `src/screenscraper_mask.rs` | How the developer id is kept in the binary (shared with `build.rs`) |
| `src/screenscraper_tests.rs` | Every path against a fake server answering from `testdata/screenscraper/` |
| `src/app_screenscraper.rs` | The App's side: the settings row's state (`RowState`), the background run in passes, sign in and out |
| `examples/screenscraper_live.rs` | A live run from a host build (below): the real job against the real server, a line per request, a table per game |
| `scripts/screenscraper-env.sh` | The release builds' way to the id: reads the build machine's file, exports it for `build.rs` |

The HTTP is RomM's ([ROMM.md](ROMM.md)): `romm_net::Net`, the system's curl on Linux (the address with the ids goes in
through stdin as a curl config, never on a command line), Android's HTTPS (`RommHttp.java`) on Android. Only `https://`.

## The developer id

ScreenScraper's API is for free, distributed frontends that present themselves in its forum and get a `devid` and
`devpassword`; `softname` names the program. pocket-ui's application is under way (25.11.2026). The id is never in the
repository:

1. The build machine keeps it in `~/.config/screenscraper-dev` (mode 600; `SCREENSCRAPER_DEV_FILE` names another file):
   lines `DEVID=…`, `DEVPASSWORD=…` and, optionally, `SOFTNAME=…` (default `pocket-ui`).
2. `scripts/screenscraper-env.sh`, sourced by `scripts/release-app.sh` and `scripts/android/build-apk.sh` (and to be sourced
   by the release kit's ARM build, next to `release-rustflags.sh`), reads the file without running it and exports
   `POCKETUI_SCREENSCRAPER_DEVID`, `POCKETUI_SCREENSCRAPER_DEVPASSWORD`, `POCKETUI_SCREENSCRAPER_SOFTNAME`. It prints only whether the id is in the build.
3. `build.rs` packs them (XOR with a fixed mask, `screenscraper_mask.rs`, so the binary has no plain text of them) into
   `$OUT_DIR/screenscraper_dev.txt`, never into a printed `cargo:` line (cargo keeps those in the build's output file and shows them
   with `-vv`); `screenscraper::dev()` includes and unpacks it. Without both values the file is empty: the build has no ScreenScraper
   (`available()` is false, no row, no request). The gate's and every developer's build are such builds.

The mask is no protection against someone who wants the id; every frontend with a ScreenScraper client ships its id like
this or plainer. Never print, log or commit it.

## The player's login

Optional (`ssid`, `sspassword`): a guest's quota is small, an account's larger (and larger again for contributors).
Kept in `<data>/screenscraper/login` (user and password on two lines, mode 600, `secret::write_private`, as RomM's
token), never logged or put on a command line. `forget_login` signs out; the pictures stay.

## A game's question

`jeuInfos.php` with `crc`, `romtaille`, `romnom`, `romtype=rom`, `systemeid`: the API wants a checksum and the size.

- **The checksum** is `rom_id`'s: for a zip or 7z the CRC-32 and unpacked size its directory states (nothing is unpacked);
  for a loose file the CRC `rom_id` keeps in `identify/checksums.tsv` (worked out here the same way when it isn't there yet).
  A file `rom_id` has a second CRC for (an iNES, SNES copier, PC Engine or Lynx header left out; N64 bytes in big-endian
  order) is asked for a second time with that CRC and the size without the header, only when the first was not known.
- **Arcade sets** (`arcade_names::is_arcade`: `arcade`, `fbneo`, `fbn`, `mame`, `cps1`-`cps3`, `neogeo`) are asked for by
  `romnom` (the set's file name, `sf2ce.zip`), `systemeid` (75 arcade, 6/7/8 CPS-1/2/3, 142 Neo Geo) and `romtype=rom`
  only (`Client::game_by_name`): a romset zip's CRC and size are the packer's, and a wrong one only makes a miss. Not asked:
  a name that isn't a set's (`Street Fighter II (World).zip`), a BIOS (`neogeo.zip`), and once the FBNeo list is on the
  card a set it doesn't have (`arcade_names::worth_asking`). Their index line has `crc` 0 and the file's size.
- **Discs and large game cards** (`disc::is_disc`: PlayStation 1/2/3, PSP, PS Vita, Saturn, Sega CD, Dreamcast,
  GameCube, Wii, Wii U, Nintendo 3DS, PC Engine CD, Neo Geo CD, 3DO, CD32, CD-i, Xbox; plus > 64 MB Nintendo DS ROMs
  and Android picked-folder placeholders): see [Discs and large cards](#discs) below; no checksum.
- **Left out** (no request, counted as `no_checksum`): `.rar` archives, multi-game `.zip`/`.7z` archives, and systems
  ScreenScraper has no id for (`system_id`, the same numbers as ROCKNIX's EmulationStation scraper, with pocket-ui's
  aliases `gc`, `ps1`, `n3ds`, `megacdjp`, `neogeocd`, `turbografxcd`, `tg-cd`), or an image whose file can't be read now.

## Discs

A disc image or modern game card (3DS, Wii U, PS3, Vita, > 64 MB DS ROM) is hundreds of MB to gigabytes, and a CHD's,
CSO's, CIA's or RVZ's checksum is the packer's, never Redump's: these games are asked for by what they say of themselves
and by their name (`src/screenscraper_disc.rs`), `romtype=iso` for optical discs and `romtype=rom` for cards/cartridges
(3DS, DS, PS Vita), never with `crc`.

- **The serial** (`disc_serial::serial_for`, read by the identify thread into `<data>/identify/discs.tsv`, or here when
  that has no line yet): PlayStation 1/2 `SYSTEM.CNF` (`SLUS-20946`), PSP `UMD_DATA.BIN` or a `.pbp`'s `DISC_ID`
  (`ULUS-10041`), Saturn sector 0 at 0x20 (`MK-81009`), Sega CD at 0x183 (`T-93175`), Dreamcast `IP.BIN` at 0x40 on
  track 3 (`T-8101N`), GameCube/Wii the disc id (`GALE01`), Nintendo 3DS the NCCH product code at 0x150 of partition 0
  (`CTR-P-AMKP`, `KTR-P-BFGE`), Nintendo DS the 4-byte game code at 0x0C verified by the logo CRC (`NTR-IPKE`,
  `TWL-IRBO`). Formats (`disc_image`, a few KB each, never the whole image): `.iso`/`.bin`/`.img`/`.gcm`,
  `.3ds`/`.cci`/`.cxi`/`.app`, `.nds`/`.dsi`, `.cue` (its first data track, past audio tracks, at its `INDEX 01`),
  `.gdi` (track 3), `.m3u`, `.chd` v5 (`chd.rs`: deflate, LZMA and huff hunks, chdman's defaults, CD and DVD; zstd and
  FLAC hunks and parent images are not read; nothing past its first 256 MB is read, every hunk must unpack to its full
  size), `.cso` (CISO v1), `.pbp`, `.rvz`/`.wia` (the disc header at 0x58), `.wbfs`, GameCube `.ciso`, `.gcz`. Not read
  (asked by name): `.cdi`, `.zso`, `.cia`, `.zcci`, `.3dsx`, a disc with no serial (PC Engine CD, Neo Geo CD, 3DO, …).
- **The questions** (`disc::steps`), one `jeuInfos` each, the next only when the one before brought nothing sure:
  `serialnum` alone (dashed as Redump writes it; no `romnom`, so its answer can't be a guess by a name); then, for a raw image only, the data file's
  `romnom` with its `romtaille` (a container's size is no disc's; never for a track named by its place, `track03.bin`);
  then `romnom` alone, the Redump list's name with the data file's extension when the serial gave one (and is still the
  file's), else the file's name. A playlist without a list name is asked by the file name of its first disc (`first_disc`,
  not for one that only says its place, "Disc 1.cue") and last by its own, and either title may be the answer's. The first is booked as the day's game, the rest as requests of it. A name question
  the day has no misses to spare for ends the chain without noting the disc: it is asked again on a later day.
- **Only a sure answer is kept** (`disc::judge`): never `notgame` (text or boolean) or a "ZZZ(notgame)" name, never an
  answer without the system asked by; then `rom.romserial` is the disc's serial (a GameCube/Wii id also as the game-code
  part of Redump's `DL-DOL-GALE-USA`); an answer with another serial is never the disc, whatever its name. The answer
  to the serial question without a `romserial` (ScreenScraper's usual one, see below) is sure unless its ROM's regions
  contradict the serial's (`serial_region`: `SCUS` us, `SLES` eu, `SLPS` jp, a GameCube/Wii id's fourth letter) or the
  Redump name for the serial is none of `jeu.noms`. Without a serial in the answer otherwise: its ROM is the very file (same `romfilename` and `romsize`, the name-and-size question), or one
  of `jeu.noms` is exactly the disc's title (the Redump name, else the file name cleaned; compared as
  `library::display_name` + `covers::normalize` without a leading "the"; `title_matches`), never for a demo, beta,
  prototype, sample or kiosk disc. Anything else is noted as not known (`Entry::Missing`) with nothing saved: no
  picture, no facts. The shelf keeps the painted spine. A disc found by its name has its pictures' misses guarded like
  a guess's.
- **Its index line** has the serial's CRC-32 (0 without one) and the data file's size: a disc whose serial is read
  later, or a changed file, is asked again. A playlist's lines carry a mark in the CRC (`PLAYLIST_BY_ITS_DISC`): lines
  from before its first disc's name was asked don't count as misses, so each playlist not found then is asked for once
  more. A playlist found then is still known (`former_identity`: the same serial and size without the mark). A disc found
  by its name before its serial could be read, and not found with the serial, keeps what was known.
- **Unknown games**: a disc without a serial is a guess like an arcade set (`ARCADE_MISSES`, `ARCADE_HOLD`,
  `misses_to_spare`); a disc with one asks its serial like a cartridge its checksum, and its name questions only while
  `misses_to_spare`.
- **Order** (`prioritize_recognized`): recognised cartridges, discs with a serial, the rest, arcade sets last.
- **Labels**: each medium fetches its preferred label face first (`support-2D` for discs and UMDs, `support-texture` for
  cartridges and cards); the secondary face is fetched only when the preferred face is missing or unusable. These two
  types also count when they hang on the ROM (`parent` `rom`) instead of the game, and with the number in the type
  (`support-2D-1`, one per disc), after the plain type.
- **Sets of discs**: for a game on several discs each picture of a disc has its number, in `support` and at the end of its
  address (`media=support-2D(us)[1]`). The number is part of the name `mediaJeu` wants (`Media::asked_as`): without it
  the answer is `NOMEDIA`. Any type of picture may have one; it is read, kept in the index and sent for all of them.
  `pick_media` takes the picture of the file's own disc, then the region, then one without a number, then the lowest
  number. Which disc a file is (`disc_of`): its name ("(Disc 2)"), the Redump list's name, or `rom.romnumsupport` when the
  answer's ROM is the very file (its name and size, or its checksum; never a game found by its name alone); a playlist and
  a file that doesn't say count as disc 1. A manual and a map are for the whole set: the player's language and the region
  decide, the number only between two of one region.
- **A known game is asked for by its id** (`Client::game_by_id`, `gameid`), one question and never the search above: to get
  the numbered pictures of a set an older version noted without them, or to learn the day's limit. `systemeid`
  and `gameid` are all the server needs, and its answer has no `rom` element. It only adds (`refreshed`): what the line knew and the answer lacks stays (manual, map, box pictures; each
  series; the facts, texts and genres by language and years by region); an answer about another id, a miss, an error page or none changes nothing.
  Facts are only added to a file that could be read, or where there is none yet (`screenscraper_facts::add`). When a game or
  an update takes the card while the answer is on its way, or the file is damaged or can't be read, the file stays as it is
  and the facts of that answer are dropped; the pictures and series it named are still noted. A line marked `#?` isn't asked
  again for them ("Look up artwork again" does). A language, region or series named twice is kept once, the first one.
- **Correcting a match**: "Look up artwork again" on the card (`app_identify::look_up_again`) also calls
  `screenscraper::forget_all` (the index line, spine, back, box texture, labels, logo, facts) and starts a run.
- **Live probe** (03.12.2026, the developer id as a guest, 10 requests, header-only test discs named by their serial;
  answers in `testdata/screenscraper/jeuInfos-disc-*.json`): `serialnum` finds the game (`SCUS-94163` Final Fantasy
  VII, `SCUS-97328` Gran Turismo 4, `GALE01` Melee), also without any `romnom`, and answers with the ROM of the
  serial's region ("Final Fantasy VII (USA).m3u"); `rom.romserial` and every `roms[].romserial` are empty, so the serial
  can't be checked against the answer. The same files asked by name (with or without `romtaille`) were 404 (not counted
  as unknown games that day: `requestskotoday` stayed 0).
- **The pictures** come from `mediaJeu.php` by `jeuid`, `systemeid` and `media=<type>(<region>)`, as PNG
  (`outputformat=png`) and at most `Face::max_edge` pixels on a side (`maxwidth`, `maxheight`: 1024 for box faces,
  512 for `support-2D` cartridge and disc photos, 2048 for textures, 640 for screenshots). A file is kept only when it
  decodes whole (`image::settle_as_png`): a PNG of any colour type as it is, a JPEG rewritten as a PNG; a `NOMEDIA` text,
  an error page or a broken file leaves nothing behind. At most `MAX_MEDIA_BYTES` each.

## Regions

`region_order`: the regions ScreenScraper gives the ROM (`rom.romregions`), else the ones its file name's tags name
(`rom_regions`: "(USA, Europe)" → `us`, `eu`; "(J)" → `jp`; "(Germany)" → `de`), then `wor`, `us`, `eu`, then `jp` and
`ss`. `pick_media` takes the first region of that order the game has a picture of, else any of that type (a Japanese
box back beats none). A disc found by its title alone may have been answered with another region's ROM: the regions the
file names itself (`DiscAsk::own_regions`: its name, the list's, a playlist's first disc's, its serial) go first then.

## Keeping ScreenScraper's rules

The API makes quota handling the client's job.

- **One request at a time.** One thread, whatever `maxthreads` allows, and one request at a time on the whole handheld
  (`LANE`: a sign-in's check waits for the run's request, and the run is stopped first). Accounts with more
  `maxthreads` (contributors) don't load in parallel yet.
- **Its pace.** `ssuserInfos.php` once before a signed-in run's first request (a run with nothing to fetch asks nothing; a
  guest asks none, ScreenScraper answers a guest's with 403 "Vérifier les identifiants utilisateurs", and takes its numbers
  from the `ssuser` of each `jeuInfos` answer); between two
  requests at least `60 s / maxrequestspermin` (1.2 s while it isn't known). A picture's download takes at least its size
  over `maxdownloadspeed`.
- **Its day** (`Ledger`, `<data>/screenscraper/day.json`, one entry per quota: `guest`, `user:<name>`): every request
  (`jeuInfos`, `ssuserInfos`, each `mediaJeu`) and every miss (404) is counted on the card before the next one goes, so a
  new run, a new start or another card the same day goes on counting. The server's `requeststoday` / `requestskotoday`
  only raise the counts, never lower them (they move in steps of ten). Before every request: an account stops at its
  `maxrequestsperday` and `maxrequestskoperday`; a **guest** at half of its `maxrequestsperday` (`GUEST_SHARE`, 5000 of
  the live 10000; the guests' quota is shared) and after `GUEST_GAMES_PER_DAY` (1000) games asked for, the pictures of
  games already known on top: when the games are used up, new look-ups wait for tomorrow
  (`Run::held`, the shelf says "Spines: more tomorrow") and the known games' pictures go on. A guest's day and an account's
  are separate: signing in after the guest's day ended goes on, signing out after the account's did too.
  - **One owner of the day's file** (`DAY`, review round 3): every client in the program (the spines' run, a sign-in's
    check, the labels', the manuals') changes the counts only through `book` (before a request goes) and `note` (what
    an answer said, a miss, a day's end), each one transaction under one lock: the file read as it is on the card,
    checked field by field (`entry_from`: whole numbers, a known day's end; anything else is damaged), the day turned
    over for every count first, the limits checked, the booking made (a new game and its request in one), the file
    written atomically. Answers only raise counts, never lower them (`Client::unreserve` alone takes one back). A look (`Ledger::load`, `day_over`) never writes.
  - **An answer is taken in once, under the lane** (`Client::answered`): its miss (404), its day's end (430, 431) and its
    `ssuser` limits go into the file, on the day its request was booked on (an answer after midnight counts on the day
    before), before the next request anywhere in the program may be booked. Callers only read the answer's own data.
    A part the card refuses waits in `UNSAVED`, for every client: whoever books next writes it first, and nothing goes
    until it is written.
  - **The row's "Today"** is read from the file when a run or a sign-in ends (`Client::day_count`), not from a
    client's last look.
  - **Booked before it goes** (`Client::reserve`, under `LANE`); a stop (Off, a sign-out) is checked after the booking,
    right before the request goes, and the booking of a request that isn't sent then is taken back
    (`Client::unreserve`). When the card refuses that write, the booking stays counted, so the day can end early but
    never late.
  - **Midnight** (French, UTC+1) turns the day inside every booking, not only at a run's start: a game asked after
    midnight is one of the new day's.
  - **A limit not said yet** (a new handheld, or a day's file without it) is never spent on a guess: only requests whose
    answer says it (`jeuInfos`, `ssuserInfos`), at most `PROBES` (5) a day, counted in the file (a restart gets no fresh
    five); no picture at all until it is known. A known game is asked for again to learn it, never one whose line says `#?`. A guest's limit of 1 leaves
    it nothing (half rounds to nought), never "no limit".
  - **The day's file** lives in the data folder (`/storage/.config/pocket-ui/screenscraper/day.json` on ROCKNIX, the
    app's own storage on Android): the handheld's own folder, not the games card; a second system card is a second
    installation with its own (a product decision). One that is there and damaged holds every quota back for the rest
    of the day (`{"broken": <day>}`, every quota starts afresh tomorrow); one that can't be written holds every request
    back. It is read directly, never through `background_io`, whose reads a game's start cancels.
  - **Signing in** is booked in the account's day like every request and is not sent when that day is over.
- **A game it doesn't know** (404) is noted in the index and not asked for again until its file changes: unknown games
  have their own, smaller daily quota, and when it is used up nothing is looked up that day for any system. Arcade sets,
  asked for by name, are kept from spending it (Discord 0.8.1, an FBNeo rompack): a folder stops after `ARCADE_MISSES`
  (10) misses in a row in a run; once `ARCADE_HOLD` (20) of its files on the card were missed and none found, it is not
  asked by name again until they change (lines of files that are gone or changed don't count, so a new pack starts
  afresh); no arcade set or arcade picture is asked once half of the day's unknown games are used, checked after
  `ssuserInfos` has brought the account's counts (`Client::misses_to_spare`; a failed read holds nothing back for the day); while no answer has said the day's limits (a guest's day) only the day's
  first request may be an arcade guess, so the `PROBES` aren't spent on 404s that bring no limits. A missed arcade set
  is not asked again even while the day's limit is still unknown. In a `fbneo`/`fbn` folder only sets the FBNeo list has
  are asked; other arcade folders may hold MAME sets it lacks.

| Status | Meaning (ScreenScraper) | What pocket-ui does |
|---|---|---|
| 200 | the answer | a game's line in the index, or the picture |
| 400 | a field is wrong | this game is left for the next run |
| 401 | closed for guests and inactive members (server busy) | the run ends: "ScreenScraper is busy right now…" |
| 403 | wrong developer id; a wrong login | the run ends: "…doesn't accept this pocket-ui version…" or "…didn't accept your name or password…" (told apart by the answer's text). A picture's 403 has no text: an account's `ssuserInfos` tells a refused login; anything else ends the run with the neutral "ScreenScraper didn't hand out pictures just now…" |
| 404 | game / ROM not found (counted as a miss) | `jeuInfos`: noted as not known; `mediaJeu`: the picture taken off the game's list |
| 423 | API closed | the run ends: "ScreenScraper is closed for now…" |
| 426 | this program is blacklisted or too old | the run ends: "ScreenScraper wants a newer pocket-ui…" |
| 429 | too many threads / requests a minute | wait `BUSY_WAIT`, try again; twice, then the run ends as busy |
| 430 | the day's quota is used | the day ends: "That's all ScreenScraper allows for today…" |
| 431 | too many unknown ROMs today | the day ends: "ScreenScraper didn't know many of your games today…" |
| none, 5xx | no answer | this game is left for the next run; `GIVE_UP_AFTER` in a row end the run |

A day that ended (430, 431, the guest's brake: "That's all for today. The rest comes tomorrow.") is kept in that quota's
entry of `day.json` until the next French midnight (taken as UTC+1, so in summer an hour late, never early); a run
before then asks nothing, and the shelf says "Spines: more tomorrow" where its quiet dot is.

A **stop** (Off, Pictures Off, a game, a sign-in or sign-out) gives up the request it is on, the picture's download too
(its stop flag is set from the download's progress); a stopped picture stays on the game's list. Only ScreenScraper's
own "none" (`NOMEDIA`, 404) takes a picture off it; a broken file (decoded whole before it is kept), an error page or
a card that refused it is tried again next run. A sign-in or sign-out makes the running run's later answers (its
progress, its end, an older sign-in's answer) speak for nobody (`ScreenScraperUi::generation`; Off counts too, so a
sign-in that succeeds after Off is not kept); the login is kept on the UI's side, only from the newest sign-in. A
picture's 403 whose diagnosis (`ssuserInfos`) gives a definite answer (a refused login, the day's end, closed) ends the
run with it; only an ambiguous one gets the neutral line.

**Off**: no request at all, ever; the spines already downloaded stay on the shelf
(`tests/screenscraper_shelf.rs`). Off or offline with nothing downloaded, the shelf is today's, pixel for pixel. On
Android `wifi::ip` can't tell offline: a run there sends its first requests and ends after `GIVE_UP_AFTER` silent
ones, showing nothing on the shelf (the line comes only once a spine did, and the run shows no dot).

## Where the pictures go

| `Face` | ScreenScraper type | Folder under the data folder | Read by |
|---|---|---|---|
| `Cover` | `box-2D` | `covers/<system>/<rom stem>.png` | the library as it is (`covers::active_cover_path`), every layout, labels printed from the cover |
| `Snap` | `ss` | `snaps/<system>/…` | Split's cycle, the game card (`game_pictures`) |
| `Title` | `sstitle` | `titles/<system>/…` | the same |
| `BoxBack` | `box-2D-back` | `boxbacks/<system>/…` | the game box's back, first under its title (`game_box`, `App::real_back`) |
| `BoxSide` | `box-2D-side` | `boxsides/<system>/…` | the spines in Shelf and Cabinet (`media::photo_spine`, below) |
| `BoxTexture` | `box-texture` | `boxtextures/<system>/…` | not yet: several faces of the 3D case |
| `Support` | `support-2D` | `supports/<system>/…` | a disc's face; a cartridge's label cut from it where no `support-texture` is (`real_label`) |
| `SupportTexture` | `support-texture` | `supporttextures/<system>/…` | the cartridge's or card's real label (`real_label`, `media::game_pic_labelled`); a disc's where no `support-2D` is |

A picture already there (downloaded from libretro, or the player's own) is never replaced; `existing` is what the
renderer will ask. The index, `<data>/screenscraper/<system>.tsv`, has a line per game file: `stem  CRC  size  state`, the
state `-` (not known) or `<game id>[@<system id>] <ROM regions> #<disc>,<type(region)[number].format>,…` (every picture ScreenScraper has of
it, `[number]` only for one disc of a set; `@<system id>` when the game is under another system than the folder's, a Game Boy Color game in `gb` is under 10,
and `mediaJeu` wants that one; a picture `mediaJeu` answered with `NOMEDIA` is taken off the list, so it is not asked
for again). It is
valid while the file's CRC and size are the same. A stopped run goes on from it: a known game's missing pictures are
fetched by its id without asking for the game again. The `#` (with the ROM's own disc number, 0 when not said) marks a line
written since the numbers are kept, `#?` an older one that had its one more question (`RomSupport`). A line without it, of a disc system, a playlist or a file named as one of a set, is
asked for once more when a disc or label picture is missing (`misses_numbers`): older versions asked for a set's
pictures without their number and struck them off. That is one request per file, ever: the `#?` is put on the card after the
request is booked and right before it goes, so a refusal, a miss, an error page, no answer or a power cut after that doesn't
bring a second one ("Look up artwork again" does), nor does an unknown day's limit: a guest's `#?` line is passed over
until another game's answer says the limit. While the day is over, half of its misses are spent or the server's name
can't be found (offline, `Net::resolves`), nothing goes and nothing is noted. `forget` drops a game's line ("Look up artwork again").

## Licence and credit

ScreenScraper's data and media are CC BY-NC-SA 4.0 and come from the sources the API page lists. pocket-ui keeps them only
as the player's local cache on the player's card: never in an image, a pack or a server of ours. Where the feature shows,
the credit line is `screenscraper::CREDIT`: "Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0)".

## The settings row

Settings → Games → **Box art & downloads** ([docs/user/extras.md](user/extras.md#screenscraper)), the row
**ScreenScraper** right under Pictures (`setup.rs`: `SCREENSCRAPER_ROW`; the page's other rows keep their numbers through
`extras_logical` / `extras_at`), only when `shown()`: a build with the id, or `POCKETUI_SCREENSCRAPER_ROW=1` in a made-up run
(`POCKETUI_MOCK`, snapshots `setup:extras-screenscraper=<off|on|running|signed|quota|paused>`).

- Value **Off** (default; `settings.json` `screenscraper`) or **On**; A and Left/Right switch it. Pictures **Off** stops
  it too (nothing downloads by itself); the row then stays On and its text starts with "Paused while Pictures is Off."
  instead of the day's lookups (`SCREENSCRAPER_PAUSED`), so the player sees why nothing arrives.
- **Real spines**, **Real labels**, **Real box backs**, **Real manuals**: four rows right under it (`PICTURE_ROWS`,
  `picture_row`; the page's other rows move down by `screenscraper_rows`), On, On, Off and On unless switched
  (`screenscraper::Show`, `settings.json` `screenscraper_no_spines`, `screenscraper_no_labels`, `screenscraper_backs`,
  `screenscraper_no_manuals`: nothing written while they are as they start). Real manuals Off leaves out the Details
  row Game manual (`app_manual`); manuals on the card stay. A press switches one at once (`App::screenscraper_pictures_switched`: the spines, labels and
  the box's back are made again). What a frame shows asks `App::screenscraper_shows(face)`: that row On, else exactly
  what pocket-ui draws without ScreenScraper, also for pictures already on the card (`spine_photo`, `real_label`,
  `real_back` give nothing). ScreenScraper itself Off only sends nothing: what it brought stays shown. A run fetches
  only what is shown (`Show::fetches`, the passes filtered). Tests: `tests/screenscraper_rows.rs`.
- The explanation: what it brings, the account ("Signed in as …" or how to sign in), the last run's line ("Looking up 3 of
  120 games…", "42 new pictures.", a `Refusal::message`), today's count ("Today: 168 of 20000 lookups.") and the
  credit line.
- **X: Sign in** / **Sign out** (Sign in only while it is On, and online: Off sends nothing). Sign in types the name, then the password (shown as dots) on the on-screen keyboard
  (`Step::ScreenScraperLogin`); `App::screenscraper_sign_in` checks them with `ssuserInfos` on a thread and keeps them only when ScreenScraper
  takes them (`save_login`); a refused or unanswered one shows its line and is not kept.
- **More → Accounts** in the web companion follows the same switch. Turning ScreenScraper off
  cancels a pending sign-in, even if you turn it back on before the answer arrives. You can still
  sign out while it is off. If the file cannot be removed, the account stays visible.
- **On the shelf**, where the quiet dot by the clock is otherwise: "Getting spines 34 of 120" while the spines come
  (the first pass), "Spines: more tomorrow" when the day ended. Off, Pictures Off, offline or idle: nothing,
  the shelf is exactly as without ScreenScraper (`tests/screenscraper_shelf.rs`).
- **The run** (`App::auto_screenscraper`): where the libretro covers' run ends or finds nothing missing
  (`auto_covers`), when it is switched on and after a sign-in; online, no game, not while another picture job holds
  `covers::claim`. Four passes (`PASSES`): spines, then `box-2D-back` + `support-texture` + `support-2D`, then box art
  for the games still without (libretro's comes first), then missing `sstitle` + `ss` (for the box's back and the card).
  Existing front covers still get spines, backs and labels. Games recognised by the local No-Intro list come first,
  in library order within each group. `box-texture` is not fetched: nothing reads it yet. Starting a game pauses the run
  (`background_io::paused`). The shelf checks for the first spine as soon as it is saved, then groups later refreshes.
  The run refreshes all picture caches when it ends (`cabinet.covers_changed`).

## The spines on the shelf

`media::photo_spine` puts the photo on the case's template: into the printed part (band and label together,
`spine_photo_rect`; on pocket-ui's own cases only the label, their band in the system's colour stays), the case's top
(where a sticker goes) and its cut edge as on a painted spine.

- **Turned:** ScreenScraper keeps the SNES's and the N64's spines lying (680x97, title left to right), the others
  standing (GBA 88x700, MD 96x680, DS 63x458). `upright_spine` turns a lying one a quarter clockwise (its left end on
  top, the letters' tops to the right, as the shelf's titles read) and keeps it at most `SPINE_PHOTO_EDGE` long. Done
  once per file on the cabinet's reader thread (`Kind::Spine`), never in a frame.
- **Whole and in its own colours** (`spine_photo_fit`): never cut, never stretched, never
  tinted (the US N64 spines are green or blue in ScreenScraper's scans, and stay so); the case round it a neutral dark
  grey (`PHOTO_FRAME`), not the cover's colour. As large as fits with its shape kept,
  centred; the rest of the spine carries on the photo's own edge, row by row (a light logo band over a dark body keeps
  both tones out to the sides). Each row's tone comes from the two of the four pixels nearest the edge that agree best,
  steadied by the middle of the rows around it (about a seventh of the spine's length, `edge_tones`), so a cut line or a
  sliver of the front cover's art at the photo's edge (Animal Crossing's GameCube spine: two green columns beside a
  black band), a logo running to the edge and the PS2's PlayStation box reaching close to it don't pull out as bars,
  streaks or blocks. The GBA photos are half as thick as pocket-ui's GBA box for their length,
  so they stand with a band in their edge's tones each side.
- **Nothing over it:** the real spine carries its own printed title; ours over it read as text on text. The selected
  game's name stands large above the shelf. Games without a photo keep the painted spine with our title, unchanged.
- **Where:** every spine the app makes goes through `App::spine_or_photo`: the Cabinet's cases (`spine_pic`), the
  Cabinet's case coming out (`shown_pics`), the Shelf look's standing spines (`stand_pic`) and its selected case
  (`stand_front`). `CaseKey::photo` makes a spine again once its photo is read.
- Tests: `media::tests` (`a_lying_spine_photo_stands_up_reading_top_to_bottom`,
  `a_real_spine_shows_whole_never_cut_or_stretched_and_nothing_over_it`, `a_real_spine_has_no_title_written_over_it`,
  `a_picture_that_is_no_spine_stays_off_the_shelf`), `tests/screenscraper_shelf.rs` (Off/offline pixel for pixel
  today's shelf; a real spine beside painted ones; the shelf's line).

## Live runs

`examples/screenscraper_live.rs` runs the real job (`run_until`) from a host build against the real server (an x86-64
build for an x86-64 machine: the copy comes back to `<wt>/target/air/`). The id is read
at run time from `~/.config/screenscraper-dev` (never built in, never printed); `--record <dir>` keeps every answer with
the ids and `commandRequested` cut out; `--max-requests <n>` is a hard budget (past it nothing more is sent, also no
picture).

```sh
cargo build --profile gate --example screenscraper_live
target/gate/examples/screenscraper_live /tmp/ss-data games.tsv --record /tmp/ss-rec --want side,back,support,supporttexture
```

26.11.2026, as a guest, from a Linux build machine: 114 game files of the test library (No-Intro sets and some hacks, loose and one zip).

| System | Games | Found | Not known | No checksum | Spine | Back | `support-2D` | `support-texture` | `box-texture` | Spine saved (lying/standing) |
|---|---|---|---|---|---|---|---|---|---|---|
| gb | 10 | 10 | 0 | 0 | 10 | 10 | 10 | 10 | 10 | 10 (0/10) |
| gba | 38 | 36 | 2 | 0 | 36 | 36 | 34 | 34 | 36 | 36 (0/36) |
| gbc | 1 | 1 | 0 | 0 | 1 | 1 | 1 | 1 | 1 | 1 (0/1) |
| megadrive | 2 | 2 | 0 | 0 | 2 | 2 | 2 | 2 | 2 | 2 (0/2) |
| n64 | 15 | 15 | 0 | 0 | 15 | 15 | 15 | 15 | 15 | 15 (15/0) |
| nds | 8 | 7 | 0 | 1 | 7 | 7 | 7 | 7 | 7 | 7 (0/7) |
| nes | 2 | 2 | 0 | 0 | 2 | 2 | 2 | 2 | 2 | 2 (0/2) |
| pcengine | 2 | 2 | 0 | 0 | 2 | 2 | 2 | 2 | 2 | 1 (0/1) |
| snes | 36 | 36 | 0 | 0 | 36 | 36 | 36 | 36 | 36 | 36 (33/3) |
| **all** | 114 | 111 | 2 | 1 | 111 | 111 | 109 | 109 | 111 | 110 (48/62) |

- Not known: two GBA ROM hacks (404, counted in `requestskotoday`). No checksum: a patched DS file over `rom_id::MAX_HASH`.
- Found by the first CRC for every headered SNES file (`.smc` with 512 bytes of copier header) and for the zip (its
  directory's CRC and unpacked size, `romnom` with `.zip`); `alt` was never needed.
- A guest's numbers (`ssuser` in `jeuInfos`): `maxthreads` 1, `maxdownloadspeed` 128 (KB/s), `maxrequestspermin` 3072,
  `maxrequestsperday` 10000, `maxrequestskoperday` 1000. The counts in the answers move in steps of ten.
- Sizes ScreenScraper sends at `maxwidth=1024`: spines up to 680 long, backs 680x497 (SNES, N64) to 800x800 (GBA),
  `support-texture` about 600 on the long side, `box-texture` 1090 to 1500 wide (1-2 MB, not fetched).
- Time: about 13 s a game for spine, back and both label pictures at the guest's 128 KB/s, mostly the backs; the spines
  alone are 20-160 KB. Hence the spines' own first pass.
- One spine per game and region: ScreenScraper lists one `box-2D-side` for each region, never a second side of the same
  box. All 15 N64 spines came as `us`; most US N64 scans are green, GoldenEye's is blue-grey: that is the one it has
  (a system can't pick one look: ScreenScraper supplies one spine per region, so there is nothing to pick).
- No 429, 430 or 431 came; their handling is tested against the fake server (`screenscraper_tests.rs`). The API's debug
  switches were not used.

## Facts and text

`jeuInfos`' answer has more than the pictures need: `synopsis` (per language), `genres`, `joueurs`, `developpeur`,
`editeur`, `dates` (per region), `note` (out of 20). `run_until` keeps them where it reads the answer
(`screenscraper_facts::save`, `<data>/screenscraper/facts/<system>/<rom stem>.json`): no request of their own, nothing of
the quota. Kept are only the languages the interface speaks; the text with its entities decoded, its line breaks one
space, at most 4000 characters, ending after a whole sentence.

When a card opens (`App::show_card`; again after Connections rebuilt its facts), `App::screenscraper_card_facts` reads the game's
file on a thread (snapshots at once) and `fill_card` adds what the card lacks, never replacing a fact:

| On the card | From | Only when |
|---|---|---|
| Year | `dates`: the region of the ROM's file name (`region_order`), else the earliest | the card has none |
| Released | "JP/US 2003 · EU 2004", at most four regions | the regions' years differ |
| Players, Developer, Publisher | `joueurs` ("1-4"), `developpeur`, `editeur` | the card has none |
| Genre | the main genre (`principale`) in the interface's language, else English | the card has none; pocket-ui's own (English, from its offline list) gives way to ScreenScraper's in the interface's language, the player's gamelist genre stays |
| Community rating | "18 of 20 on ScreenScraper", a fact of its own (apart from the player's Rating) | the card has no reviews |
| The description | `synopsis` in the interface's language, else English (`Summary::ScreenScraper`, "Text: ScreenScraper.fr, CC BY-NC-SA 4.0" under it) | the card has none, Wikipedia's (English) or RomM's; the player's EmulationStation gamelist text stays |

On the box's back ScreenScraper's description stops where the screenshot and title screen do (at least six lines; three on a narrow back such as the Brick's),
ends with "…" and "The whole text: SELECT" (the page has it all), and the facts follow across the whole back
(`game_box::COMPACT_LINES`; other descriptions keep the back as it was).

Facts from it put the credit line (`CREDIT`) under the card's facts and, unless its description already names it, under
the back's. What was kept shows with ScreenScraper On or Off, as the spines already downloaded do (decided 26.11.2026:
Off sends nothing, what came stays); a game without a file has exactly today's card (`tests/screenscraper_card.rs`). A
card's late Wikipedia text never replaces ScreenScraper's (`App::card_text`).

## The series

`jeuInfos`' `familles` (the series; the main one first, its English or world-wide name where there is one, else its first
language: most are only in French) and `numeros` (its number, when it is a plain one) are kept in the index's two last
columns (`families` joined with `;`, `number`; `-` for none; lines without them still load). `series_of(data, system)`
gives them by ROM stem to the series shelf, read on its own thread.

## Manuals

A game's real manual (`manuel`, always a PDF, one per region) is in `jeuInfos`' `medias` like the pictures, so the index
knows which games have one without a request (`screenscraper::manual::listed`, `available`). A study
(26.11.2026: 17 of 17 well-known SNES, GBA, N64, PS1 and PS2 games had one, typically 2.5 to 5 MB,
32 to 72 pages).

- **The row.** Details shows **Game manual** ("The original, page by page") only for a game the index lists a manual
  for, while ScreenScraper is On and Pictures is not Off (`app_manual::card_manual_row`; `settings.json`
  `screenscraper_no_manuals` hides it). The index is read once per system on a thread of its own when a card of it opens; the
  row comes with it. Without a manual the page is exactly as before (`tests/screenscraper_manuals.rs`).
- **Fetched when opened, one request.** A on the row opens the page (`manual_view`); a manual not on the card yet is
  fetched now on a thread (`manual::fetch`: `mediaManuelJeu.php?systemeid&jeuid&media=manuel(<region>)`, paced, counted
  in the day's ledger and refused like every request). Region: the player's language first (`language_regions`: `de`,
  `fr`, `sp` for Spanish, `pt`/`br`, `jp`, `kr`, `cn`/`tw`, `it`, `nl`), then the file's regions (`region_order`), else
  any. Offline: "Needs Wi-Fi: the manual comes from ScreenScraper". While it loads, the page shows the megabytes so far
  and a bar whose bright part moves with every piece that comes (the size is not known ahead). B stops the download.
- **Pages, not a PDF.** ScreenScraper's manuals are scans that Ghostscript put together: each page is exactly one JPEG
  (`DCTDecode`), no fonts. `manual_pdf::pages` reads the page tree (classic table or cross-reference stream with PNG
  predictors, object streams, `/Prev`, inherited resources; a broken table falls back to scanning for objects) and
  `manual::save_pages` writes every page's JPEG unchanged to `<data>/manuals/<system>/<rom stem>/<region>/001.jpg …`,
  then `pages.txt` (`jpg W H` or `other` per page) as the mark that the manual is complete (written in a staging
  folder of its own, `.part-<pid>-<n>`, renamed, removed on any failure). The cache belongs to the region picked: a
  player who switches language gets that manual, and the other one goes once it is there. Pages that together are
  more than the PDF (one picture on many pages) are not written: not readable. One manual is opened at a time from
  download to pages (`manual::open`), the card's list of pages is read on the loading thread too. The PDF is not kept. No PDF renderer, no new library: the same code on Linux and Android. A page that is not
  one picture shows "This page can't be shown here".
- **A file from the network.** `manual_pdf` takes at most 200 000 objects and 2000 pages, inflates no stream past
  16 MB and all of them together past 64 MB (a zip bomb stops there), nests at most 64 deep, follows no loop in the page
  tree, follows an indirect `/Length` at most 4 hops, and gives up after 5 s (read in the lexer's loop too). Everything
  made from the file (parsed values, names, every copy of a value, stream data) comes out of one budget of 32 MB and
  300 000 values, at most 50 000 entries per array or dictionary, names at most 127 bytes (the PDF standard's) checked
  before they are made; dictionaries move, they are not copied. Offsets, lengths and counts from the file are checked,
  never trusted (`MAX_*`). An
  encrypted file, one over a limit, or one without a single page that is a picture is "This manual can't be read here":
  `<data>/manuals/<system>/<rom stem>/<region>.unreadable` marks that region: it is not fetched again, another region
  of the game still is, and with every region marked the row is left out. A page whose picture does not decode (or
  whose header claims more than 8192 pixels a side, checked before decoding) says it can't be shown and is not asked
  for again; at most three pages decode at a time.
- **The page.** One page whole on the screen; **L1/R1** (and Left/Right while whole) turn it; **A** zooms 2x, 3x and
  back to whole, as the pause menu's Zoom; the **D-pad** moves the part; **B** leaves the zoom first (as on the box's real back), then the manual. On a touch screen a swipe to the left or right turns one page,
  and so does a tap on the right or left half (`ManualView::touch`, `app_touch`). "3 / 32" (and "2x") on the hint
  bar's line at the left, never over the page. Pages are decoded on threads (`manual_view::decode`, at most 2400 pixels on the longest side, the
  JPEG's own 1/2 and 1/4 steps), this one first, then the next and the one before; three are kept in memory (about 8 MB
  each at most). `--snapshot manual:<system>:<game>[:<keys>]` paints it (`r`/`l` R1/L1, `a` A, `u` `d` `<` `>`;
  `POCKETUI_SNAPSHOT_MANUAL=loading` as it waits).

## Still open

- Discs: a live probe of `serialnum` per system (see [Discs](#discs)); CHD hunks in zstd/FLAC/huff, `.cdi`, `.zso`.
- `box-texture` (the whole box unfolded) is not fetched until something reads it.
- Signing in from the phone (QR code, the web companion): after 0.8; 0.8 signs in with the on-screen keyboard.
- Parallel downloads for accounts with more than one `maxthreads`.
- The release kit's ARM build sources `scripts/screenscraper-env.sh` beside `release-rustflags.sh` (the release
  template); `scripts/release-app.sh` and `scripts/android/build-apk.sh` do already.
