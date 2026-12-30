# Playing

## Home

![The Shelf look on the Super Nintendo: the selected game's box art over its case on the shelf](pictures/shelf.webp)

Home lays everything out along one shelf from left to right (or top to bottom as a list in Split):

1. **Curator**, your library by mood: the Lens and your smart shelves ([Curator](curator.md#curator)). Its row highlights
   today's pick ("Today: Super Metroid"). It sits at the top on Home (in Cabinet, it sits as its own shelf below
   Favourites). A new Pocket has **Find a game · Lens** below Search instead, until you save your first smart shelf.
2. **Search**, to find any game as you type ([Finding a game](#finding-a-game)). SELECT opens it from anywhere on the
   shelf. In Cabinet, you can also press Up from the top shelf.
   **Find a game · Lens** narrows your games down by mood, time or how you like to play ([Lens](curator.md#lens)).
   **Just Play** sits right above Continue, where Home opens (or one box left of your last game in Cabinet, where Up or
   Down onto the Continue shelf always lands on your last game): hit A to jump straight into a
   picked game, **X** to see what it chose and why, or **Y** to start a 5-minute **Mystery Box** surprise from your
   unplayed shelf ([Just Play](curator.md#just-play)). Toggle it in Settings → Games → Curator (hidden in Kids Mode).
3. **Your recent games**, up to six. The first is your last-played game, labelled **Continue** on the Shelf so you can
   press A immediately.
4. **Favourites**, every game you starred with Y, sorted alphabetically. Appears once you star a game and hides when
   empty.
5. **Pinned smart shelves**, each appearing as its own row (or shelf in Cabinet). Every Curator section can be toggled in
   [Settings → Games → Curator](settings-playing.md#curator).
6. **PC streaming**, shown when Moonlight is installed (included on ROCKNIX) and enabled under Settings → Games →
   Systems on the shelf. Launches Moonlight directly (no pause menu, doesn't log game play time; see
   [PC streaming](pc-streaming.md)).
7. **Your systems**, sorted alphabetically. Only consoles with games appear, skipping any you hid under
   [Systems on the shelf](settings-playing.md#systems-on-the-shelf).

**What highlighted rows preview.** Wherever box art appears (above the shelf in Shelf, in the side panel in Split), these
rows show previews too:

- **Curator:** today's picked cover plus games waiting for you: either unfinished games untouched for a month ("4 to
  rediscover") or unplayed titles ("12 never played"), with a short note explaining the pick ("Today: Super Metroid ·
  Never played · you gave it 5 stars"). The pick refreshes daily or when your play shifts it.
- **Favourites** and **pinned smart shelves:** side-by-side covers of their first games, or clean printed title cards for
  games without box art. Empty shelves simply read "No games here yet".
- Right after boot, while Curator scans your library for a moment, rows display titles cleanly with no blank boxes.

Any game hidden from its card (**Hide from the shelf**, [Hide or delete a game](library.md#hide-or-delete-a-game)) disappears
from shelves, search and the game switcher; unhide it under Settings → System → [Storage](storage.md) → Hidden games.
Deleting from the SD card asks twice to confirm.

Press **START** on Home or inside any console list to open **Settings** (B returns; see [Settings](settings.md)). Tap
**HOME** on the shelf for quick settings (brightness, volume, Wi-Fi, Bluetooth, sleep and power; brightness and
volume only on pocket-ui for Android).
On Anbernic H700 handhelds, the speaker is louder below 100%. The maximum stays the same. Your saved volume
percentage carries over, and the speaker gain ramps up when needed.

Each row includes a quick detail line:

- **Recent games:** console, last played and total play time (with region/filename disambiguation if you own two copies,
  like "Tobu Tobu Girl (Europe)").
- **Console game list:** "Last played …, … in total", or "Not played yet".
- **Consoles:** game count, plus console trivia in most layouts ([Console pages](console-pages.md)).

The top-right status bar shows the clock, Wi-Fi icon when connected, and battery percentage (with ", charging" on power).
Devices without a battery sensor show time only, and an unset clock stays blank until synced. After quitting a game with
[Sync](sync.md) enabled, a brief status appears beside it ("Saves synced").

Long titles end with "…" at rest; pause on a row for 1.5 seconds and the title scrolls smoothly across. Starred games
display a small star beside their name.

## Finding a game

**Jump by letter.** Press **L2** or **R2** in any console list, Favourites, smart shelf or the Home console list to skip
alphabetically with a big letter indicator (numbers and symbols appear first under "#"). Hold to keep jumping. On Home,
R2 from recent games jumps straight to your first console.

**Search.** Press **SELECT** on any shelf, in every layout, to open live search with the keyboard. (Up from Continue and
**A** opens it too, and so does Up from the top shelf in Cabinet.) It opens with what you typed last time and its games:
type a letter to start a new search, or press **B** once to clear it. **SELECT** closes it again at any time. With a big library this is the fastest way to a game.

- Case and accents don't matter: "pokemon" matches Pokémon.
- Partial words work: "mar ka" matches Mario Kart.
- Typo-tolerant: "mrio kart" or "zelad" still finds your game (1 typo from 4 letters, 2 from 7; first-letter typos fall
  back to "close matches" when nothing else hits).
- Region tags ("(USA)", "[!]") and leading list numbers ("0902 - ") are ignored.
- Prefix matches rank first.
- Empty searches show your last five queries so you can rerun one with A. Hidden systems stay excluded.
- With [RomM](romm.md) on **Show games: Downloaded**, search finds the games on this Pocket first. Press **R2**
  (**All RomM**) to search every game on your RomM server too, and **R2** again to go back. A starts a RomM game
  that isn't here yet: it downloads first, just as from a shelf that shows every RomM game.

Press **START** (or **Results**) to jump into the result list: **A** plays, **Y** stars, **X** opens the game card, and
**B** returns to typing. Touch screens let you tap keys directly and double-tap a result to launch.

## Looks

pocket-ui includes four shelf layouts. Pick yours with a live preview in Settings → Look → **Layout**. Every layout
supports Dark, Light or Automatic [Appearance](settings.md#appearance) and adjustable [Motion](settings.md#motion).

| Look | What it shows |
|---|---|
| **Cabinet** | Wooden shelving with a lamp, console and little TV; pull a box out to see its cover. |
| **Shelf** | Games lined up spine to spine; your picked game rises up to show its cover. |
| **Easy** | One big game box at a time with simple menus. See [Easy](easy.md). |
| **Split** | Clean game list on the left, big box art and details on the right. |

Minimal and Cards were retired in 0.4; if you used either, pocket-ui switches you to Split once with a short notice.

When box art is available, it appears on the front of the raised case in Shelf, in the right-hand panel in Split, and on
the pulled-out case in Cabinet (where each spine also picks up its cover's colour). See [Box art & downloads](extras.md#box-art).
In Split, pausing on a game gently cycles between its box art, gameplay screenshot and title screen when available
([Pictures](extras.md#pictures)); with Motion set to Off, it stays on the box art. Split also displays covers for Curator,
Favourites and pinned shelves.

**Cabinet** is the default layout. Use **Up/Down** to switch shelves and **Left/Right** to browse games. Only full shelves
that fit beneath the preview area are shown. The counter beside the game details (for example **2 / 6**) counts all shelves,
including Continue, Favourites and Curator; small arrows indicate shelves above or below.

In **Shelf**, your games line up spine to spine on a single shelf in their real cases, with each spine tinted to match its
cover. Long titles shrink slightly or wrap to a second line before getting trimmed with "…". Consoles, Curator, Favourites
and Search appear as colour-coded boxes (each console with its short label, like "SNES"). Move along the shelf with
Left/Right (or Up/Down), or jump five items at a time with L1/R1. The selected game rises out of the row to show its front
cover above the shelf alongside its title, last-played info, console facts, or previews for Curator and Favourites. Games
without box art get a handmade cover instead. When a shelf has spare room, a bookend holds the boxes upright beside a plant
or lamp and the milestones you've earned (the growing plant, trophy, framed "100 %" and console figurine), with lighting
that follows the time of day.

In Cabinet, every game sits in its authentic case, scaled to true proportions: cardboard boxes for SNES, N64, NES, Game Boy
and GBA; clamshells for Mega Drive; white-grid cases for Master System and Game Gear; clear acrylic jewel cases with a
smoked-acrylic ribbed translucent hinge for PlayStation (with covers up to 19% larger and no double black bar on NTSC
ScreenScraper art); light cases for Dreamcast and Saturn; tall black cases for PS2; plus dedicated cases for GameCube, Wii,
PSP, DS, 3DS, Xbox and Vita. Other systems use pocket-ui's own colour-coded case. Inside each box sits the cartridge or printed disc (complete
with cover art, rim title and authentic styling like PlayStation's black disc, GameCube's mini-disc, Dreamcast's silver ring,
Wii's white disc or a PSP UMD shell). Games with no box art look handmade, using masking tape and marker on a plain box or a
hand-labelled CD-R until artwork arrives.

Where space allows, bookends hold your cases upright alongside a lamp, cactus or plant. Your shelf grows as you play: the
plant sprouts and grows with your total hours, a trophy appears after your first completed game, a framed "100 %" marks your
first 100 % sticker, and playing any console for 10 hours earns its mini figurine. Room lighting shifts with the clock too
(bright morning, warm evening lamp, dim night). Both decorations and time-of-day lighting can be toggled under Settings →
Look → Cozy extras. The selected game slides out onto the top of the cabinet with its full cover visible, never cropped.
Shelves run top to bottom: recent games, Favourites, then one shelf per console. With the Curator row on, the Curator shelves
stand between Favourites and the consoles. Without it, the Curator shelf (Play history, Mystery Box and Rediscover) stands
below the last console. Press A to launch and watch the cartridge or disc load into its console.

![A game with no box art: masking tape with its name in marker on a plain box, and a blank cartridge beside it](pictures/tape-label.webp)

**Curator in Cabinet** ([Curator](curator.md#curator)): on a new Pocket, **Find a game · Lens** is the first box on the
Continue shelf, left of Just Play. With the Curator row on, the **Curator** shelf holds a box for the Lens plus one for each
smart shelf and label (press Y to pin one to Home, or X for its options). Pressing A on any box opens its games on a temporary
shelf right below Curator; B closes it. Smart shelves and labels pinned to Home stay visible permanently below Curator.
Pressing START inside the Lens displays matching games the same way. Empty lists stay closed with a short note. Your
Favourites sit as real cases on their own shelf, just like any console.

### Cozy launch animations

In Shelf and Cabinet, pressing A starts the emulator while your case opens and slides its cartridge or disc into the console
with a soft click and glow. **Quick** jumps straight into the game as soon as it's ready, and pressing any button skips the
animation. **Game start animation: Cozy** (Settings → Look → Game start animation; default in Shelf and Cabinet) takes about
a second. pocket-core waits for the intro, fades the shelf out, and brings the game up from a bright CRT line in about a
third of a second (including handhelds and Continue). If Remind me where I was is enabled, its card keeps your last frame
visible while you read. With menu sounds on, you hear the case, loading click and soft TV hum. Other layouts skip this
animation.

Classic computer games load their own media: DOS 3.5-inch floppies slide into a beige PC drive, Amiga disks load into the
side of an Amiga 500, and C64 5.25-inch disks click into a 1541 drive beside the computer. Disks show their own label or box
art, or a handwritten label when no art is found. ZX Spectrum tapes drop into the Spectrum +2 deck, while MSX and arcade
games show their machine powering up.

With **Cozy** and **Playful cases** enabled, each console loads its game like the real hardware did:

- **PlayStation, GameCube, Dreamcast and Saturn:** the case and console lid open, the disc lowers flat onto the spindle, and the lid snaps shut.
- **PS2 and Xbox:** the disc tray slides out, accepts the disc and glides back in.
- **SNES, N64 and Mega Drive:** cartridges push down into the slot and click into place.
- **Game Boy, Game Boy Color and GBA:** cartridges flip label-away and slide behind the top edge.
- **Nintendo DS and Wii:** DS cards slide behind the top screen, while the Wii pulls discs into its front slot.

The full sequence takes about 1.6 seconds, and any button press skips straight to the game.

Other systems keep their own playful loading touches too (under Settings → Look → Cozy extras → Playful cases, on by default
with Cozy): cartridges seat with a subtle squash and click, disc trays clunk shut, the Mega-CD pops its lid, and the PSP
turns around so its UMD slides into the rear door.

Selected cases spring forward with a slight wiggle, discs beside open boxes spin gently for a few seconds, and holding Left
or Right on the Shelf tilts the spines slightly before they settle back.

For GBA, you can switch to **Game Boy Advance SP** under Settings → Look → [Cozy extras](settings.md#cozy-extras) →
**GBA console**. Its clamshell flips open while cartridges slide contacts-first into the front slot (label facing down).
Quick mode keeps the same orientation on its shorter timeline, and console art across the menus updates to match. The
original Game Boy Advance is the default.

### The TV on the cabinet

In Cabinet, a small retro TV sits on the right side of the top shelf and previews the selected game. It shows a downloaded
screenshot first (Settings → Games → Box art & downloads → Box art), falling back to your last played frame, then the box
cover, or the console picture if none exist. Images crossfade smoothly as you browse (or snap immediately with Motion Off).
Handheld games (Game Boy, GBA, Game Gear, Neo Geo Pocket, Lynx, WonderSwan, DS, PSP and more) appear directly on their own
handheld display in place of the TV.

To the left of the TV sits the matching home console in the colour you picked on its [console page](console-pages.md),
swapping automatically as you move between shelves like a real living-room setup. Arcade shelves (Arcade,
FBNeo, MAME and CPS 1 to 3, plus NAOMI, Atomiswave, Model 2, Model 3 and Daphne on Linux handhelds) show a **retro
bartop Arcade Cabinet** in place of the living-room TV. Handheld and computer shelves leave the console spot clear. The preview display, console and top
shelf stay anchored while the game shelves scroll underneath. On smaller screens, the display scales down (or hides if there
isn't enough room to see it clearly). When the highlighted game case needs the extra space, the console picture hides too.

Turn on Settings → Look → [Cozy extras](settings.md#cozy-extras) → **TV plays the game** (off by default) to run silent
live attract-mode demos (up to 25 seconds) on the cabinet TV after pausing 2 seconds on an unplayed game. Press A to expand
the game to full screen and play right from there (shrink-wrapped games still tear open their plastic wrap first; see
[Sealed new games](settings.md#cozy-extras)). Because this runs a background emulator, it uses extra CPU and battery; leave
it off to keep crisp still previews.

### Easy

One big game at a time with simple menus: see [Easy](easy.md).

### Shelves by series

Big fan of Zelda, Sonic or Final Fantasy? Set Settings → Look → Layout → **Order** to **By series** to give every series
with two or more games in your library its own shelf ahead of your consoles (in Shelf, Split and Cabinet):

- **One shelf per series** (sorted alphabetically): groups every game in the series across all consoles in release order.
  Each game keeps its own console's case, so a Zelda shelf mixes NES cartridges, GameCube discs and DS cards. Short labels
  tell entries apart ("Ocarina of Time", "II: Adventure of Link", "2" for Sonic the Hedgehog 2, or the release year for the
  first game).
- **Single games stay on their console:** standalone titles and series where you only own one game (such as Crazy Taxi)
  remain on their console's shelf. As soon as you add a second game from that series, it gets its own shelf.
- **Series covers and spines** (Shelf look): a series cover fans out up to four of its best-known boxes (or shows a single
  box if you only have one cover, or the series name if you have none). Spines display the series name. This uses artwork
  already on your card and downloads nothing extra.
- Sub-series stay grouped where fans expect them (Super Mario Land sits on the Super Mario shelf), while Mario Kart, Mario
  Party, Yoshi and Wario keep shelves of their own.
- **Series cards:** press **A** to open a series' games, or **X** to open its **series card** (in Shelf and Split; in Cabinet,
  series are shelves so X opens the highlighted game's card). The card shows the creator, start year, how many main games
  exist and how many you own, key entries (with yours marked), your games by year and console, and a short history for 58
  major series. Series without a custom history still list their years, your games and their consoles.
- **Back to consoles:** in Shelf and Split, press **Y** on any series card (**X** on a series; the hint bar reads
  **By console**) to switch Home straight back to console order. A brief note points to Settings → Look → Layout → **Order**
  whenever you want series order back. In Cabinet, switch **Order** directly in Settings → Look → Layout.

Series grouping uses pocket-ui's built-in offline game database (Wikidata) plus title matching ("Burnout 2" and "Burnout 3"
group automatically), so it works completely offline. If [ScreenScraper](extras.md) has already downloaded art, its series
data helps too without making extra requests. Right after startup, while Curator scans your library, Home shows consoles
briefly before switching to series. Easy and Kids Mode always stay ordered by console. Hidden systems and games stored in
Shelf space's crate stay off series shelves as well.

## Console pages

Most systems have a dedicated console page with hardware facts and credits (press X on any system): see
[Console pages](console-pages.md).

## Starting a game

Highlight a game and press A ("Play"). The shelf fades out and the game launches. If you've played it before, your last frame
fades in while the emulator loads (the same preview Recent games uses), followed by any screen frame. With Settings → Playing
→ **Remind me where I was** enabled (off by default), returning after more than two weeks shows a quiet card with the date
you last played and your personal note for a few seconds, or until you press a button ([Where was I?](continue.md#where-was-i)).
When you quit, you return to where you left off (on Home, the cursor jumps back to the top so your last game is ready under
Continue). You can also set Settings → Playing → **On start** to boot straight back into your last game
([Settings](settings-playing.md#on-start)).

pocket-ui tracks play time from launch to quit and adds it to each game's total.

If a game fails to start in pocket-ui's built-in player, a notice at the top of the shelf explains why for a few seconds,
and in most cases automatically retries with RetroArch. See
[Systems](systems.md#when-a-game-does-not-start-on-the-own-host).

### After Quit

With **Game start animation: Cozy** and **Motion: Full**, quitting mirrors launching: the picture switches off, the cartridge
or disc slides out, and the case closes back onto the shelf. Home console games shrink to a bright line and dot when
**Old-TV switch-off** is enabled, while handheld displays fade to dark. If Continue is available, the case stays slightly
ajar. This also works in Easy and Kids Mode when Cozy is enabled.

The shelf responds right away, so any button press or tap skips the animation and acts immediately. Quick, Reduced and Off
return straight to the shelf. Case audio follows your Menu sounds and Case sounds toggles. With Playful cases on, the PSP
adds a soft click as its UMD door opens or closes.

## Recent games

**Hold SELECT** on the shelf to view your recent games side by side (a quick press opens [search](#finding-a-game)). Each card shows where you left off (your last quit
frame, newest save slot, cover art, or a colour-coded title card) along with the title, console and last-played time. Multiple
versions of the same game display their region or filename just like in console lists.

- **A** reads **Continue** when a saved session is waiting (the same games standing ajar on the shelf) and jumps straight
  back in; otherwise it reads **Play** and starts the game normally.
- **Y** stars or unstars the game. Hidden games do not appear here.
- **B** closes the switcher.

While playing, **hold HOME and press SELECT** (or press SELECT inside the pause menu) to pause and open the switcher with
your current game highlighted first as "Now playing". Press A on it to resume, or press A on another game to save and quit
the current one and jump straight into the next. Switching from Game Boy, GBC, GBA, NES, SNES or Mega Drive to another game
in pocket-ui's [built-in player](systems.md#on-pocket-uis-own-host) starts as soon as the first has saved, taking barely
longer than a normal launch. If the first game can't save, it stays open and pocket-ui asks you what to do; the other game
doesn't start.

The [Easy](easy.md) layout has no switcher; SELECT opens search there, pressed or held.

## Screenshots

**Hold HOME and press A** while playing to save a PNG screenshot. A brief "Screenshot saved" notice appears, along with a
quiet shutter click when Settings → Screen & sound → [Menu sounds](#menu-sounds) is on. Your game never pauses.

- **Location:** `roms/screenshots/<system>/<game> <date> <time>.png` on your SD card, for example
  `roms/screenshots/gba/Tetris 2026-10-24 18-05-09.png`. Timestamps use hyphens instead of colons for SD card compatibility,
  multiple captures in the same second get a suffix, and invalid filename characters become underscores. Because the folder
  lives inside `roms`, [file sharing](getting-started.md#5-add-games) exposes it right beside your games.
- **Built-in player:** captures the game's raw native image (for example 160 x 144 pixels on Game Boy) without frames,
  overlays or scaling, while gameplay continues smoothly. You can disable the shortcut under Options → Shortcuts → **Screenshot**.
- **PlayStation 2, GameCube, Wii, 3DS and PortMaster ports:** captures the full screen as displayed. Because overlays can't
  draw over these games, you'll hear the shutter click (if Menu sounds is on) or a low double tone on failure. This shortcut
  cannot be disabled there.
- **RetroArch:** uses the same shortcut, toggleable under Options → Shortcuts → Screenshot.
- **Errors:** if a capture fails, a message tells you why ("Screenshot not saved: the SD card is full", "...: the folder can't
  be written to", or "...: no picture yet"). Screenshots are saved completely or not at all; a failed capture never leaves a
  broken file behind. Settings → System → [Storage](storage.md) shows what's using space, and pocket-ui warns you on the
  shelf when less than 1 GB remains.
- The [web companion](web-companion.md) also displays each game's screenshots on its page.

### Looking at your screenshots

You don't need a computer to browse your screenshots. Settings → Games → **Screenshots** lists every capture newest first,
grouped by day ("Today", "Yesterday", then dates), showing a thumbnail, game title, console and time. The Settings row also
displays your total count. Any game with captures also gets a **Screenshots (3)** row on its [game card](library.md#what-the-card-shows)
that filters the gallery to just that title (B returns to the card).

| Button | In the list | Full screen |
|---|---|---|
| A | Open full screen | Nothing |
| B | Go back (to Settings or the game card) | Back to the list |
| D-pad Up / Down | Previous or next capture; L1 / R1 jump five | Previous or next capture |
| D-pad Left / Right | Nothing | Previous or next capture (newest first) |
| X | Delete: "Delete this screenshot?" (A deletes permanently, B cancels) | Same |
| Y | Set as **Shelf picture** (below) | Same |

- **Touch screen:** tap to open full screen, swipe up or down to scroll the list. In full screen, swipe left/right or tap
  the left or right edge to step through images. Bottom hint pills are tappable too.
- **Full screen:** displays the screenshot on a black background with the title, timestamp and counter ("3 of 12"). Small
  images (like Game Boy) scale by whole integer multiples so pixels stay crisp and uniform; larger images fit the screen.
- **Shelf picture (Y):** promotes a screenshot to become that game's "In the game" preview in Split and on its game card
  ([Box art & downloads](extras.md#pictures)), replacing any downloaded one. Y only appears when Game pictures includes
  screenshots.
- **Empty or loading:** shows "No screenshots yet" with a reminder of the shortcut, or "Looking for screenshots…" while the
  SD card is scanning.
- **Unreadable files:** damaged or incomplete PNGs show a "?" in the list and "This screenshot can't be opened" full screen.
  You can still delete them with X.
- **Naming rule:** only files matching pocket-ui's naming pattern (`<game> <date> <time>.png` inside a console folder) appear
  here. Other pictures copied into the folder stay untouched on the card.
- **No slowdown:** pocket-ui scans screenshots in the background after boot and after closing a game, preparing thumbnails
  one at a time so scrolling stays smooth. A few thumbnails stay cached in memory and the rest reload when you return.

## Playing on a TV

This section covers connecting pocket-ui OS with a cable. pocket-ui for Android also runs on Android TV and Google TV boxes:
see [On a TV](device-android.md#on-a-tv).

> **Still being tested.** TV output is new. Save your game before plugging or unplugging a cable.

Anbernic handhelds with a mini HDMI port (the RG35XX Plus, H, SP and 2024, the RG40XX H and V, the RG CubeXX and their
siblings) connect with a plain HDMI cable. The Retroid Pocket Mini V2 has no HDMI port: it needs a USB-C to HDMI adapter
or dock that supports DisplayPort Alt Mode (plain charging cables and hubs without video support show nothing).

- **Plug it in (Auto-Dock TV mode):** the picture moves to the TV and your handheld's screen goes dark. With **Settings →
  Screen & sound → TV dock mode** active (Linux HDMI/USB-C handhelds and Android external displays), pocket-ui switches
  automatically to a non-destructive TV profile with larger couch text, TV shelf layout, optional overscan safe area, external
  wireless or USB controller as Player 1 (with built-in fallback) and HDMI audio routing (PipeWire on supported ROCKNIX
  systems; BaseOS H700 and Android manage HDMI audio automatically, and ROCKNIX H700 keeps audio on the handheld). Unplugging
  restores your handheld settings untouched. Home briefly shows "Showing on the TV", and a running game keeps playing.
- **The whole TV:** Home and its shelf use the full 16:9 picture, with no black bars at the sides.
- **Resolution:** Anbernic handhelds ask the TV for 1280 x 720 at 60 Hz (nearly every TV offers it), which keeps menus
  as quick as on the handheld's own screen. Games get crisp integer scaling: NES and PlayStation fill the full height at
  3x, SNES at 3x leaves a thin border. The Mini V2 uses 1920 x 1080 at 60 Hz (6x on Game Boy Advance). Your TV upscales
  either one.
- **Picture shape:** games keep their shape on the TV, with the screen frame beside them. pocket-ui always sends the TV a
  wide picture, also through cables and adapters that don't pass on the TV's picture sizes (it then uses 1280 x 720, or
  1920 x 1080 on the Mini V2). If games still look stretched, check that your TV's picture size is set to 16:9 or
  "Just scan", not 4:3 or Zoom.
- **Sound on Anbernic H700 handhelds:** on **ROCKNIX H700**, sound stays on the handheld's speaker or headphones for now,
  because the system doesn't support HDMI sound there yet (Home says "Sound stays on this handheld." when you plug in).
  **BaseOS H700** (and Android) manage HDMI audio automatically, so the TV audio setting is hidden there.
- **Sound on the Mini V2:** the system switches it to the TV, but this hasn't been tested on real hardware yet.
- **Controls:** use your handheld's buttons, a Bluetooth controller, or a USB controller plugged into a dock. The touch
  screen is inactive while the picture is on the TV.
- **Unplugging:** brings the picture straight back to your handheld ("Back on the built-in screen"), running games included.
- **Battery:** an unpowered adapter draws from your handheld's battery. A powered dock charges the handheld, though more
  slowly than its wall charger.
- **Sleep:** pauses your game while leaving the TV signal active.

## Continuing where you left off

- **pocket-ui's built-in player:** saves your spot automatically every time you quit, unless you turn off Settings → Playing
  → [Continue where I quit](settings-playing.md#continue-where-i-quit) and exit from the pause menu. With that setting off,
  the game starts fresh next time while your older save state stays available under Load.
- **RetroArch:** saves on quit using ROCKNIX's default setting, even if Continue where I quit is off.
- **PlayStation 2, GameCube, Wii and 3DS:** save your spot when you choose Quit in the pause menu (unless Continue where I
  quit is off). Next time you launch, the emulator boots briefly and then loads your state (about three seconds after video
  appears on GameCube, Wii and 3DS; Dolphin briefly shows its own message).
- **Other emulators:** start fresh each time. Use the game's built-in save feature.

If a game in pocket-ui's built-in player freezes and stops answering Pause or Quit, pocket-ui closes it after a few seconds
and preserves your previous working save state (games that are merely busy saving or loading are not interrupted). Frozen PSP
games close automatically after 25 seconds, and saving a PSP state on exit has a 20-second safety timeout. Progress made
after your last saved state can't be recovered, though newer in-game saves are always protected when resuming.

Notices about fresh starts or restored states stay cleanly inside the screen as the game opens.

Your last five games with a saved session sit slightly ajar on the shelf so pressing A drops you right back in: see
[Continue](continue.md#continue).

## Menu sounds

pocket-ui's menus play subtle clicks: a soft tick as you move, a short rising chime on A, a falling tone on B, and distinct
cues when opening the pause menu, quick settings or Recent games. A low double tone signals an unavailable action, such as
loading an empty save slot, and Vol+/Vol- play a short tick. In Shelf and Cabinet, pressing X plays the authentic sound of
opening that box: a crisp plastic snap for jewel cases, or a soft cardboard flap for cartridge boxes.

Menu sounds never play during gameplay except for the [screenshot](#screenshots) shutter click. While a game is open, only
the pause menu and game switcher make sounds; launching or resuming a game stays silent. Sounds never play when the device
is asleep, muted or at 0 volume.

Connecting or disconnecting Bluetooth headphones in the menus adjusts audio buffering automatically within two seconds. When
muted, menu audio stops running in the background.

Configure them under Settings → Screen & sound → **Menu sounds**:

- **A** toggles menu sounds on or off (on and quiet by default).
- **Left** and **Right** adjust volume in ten steps (30% by default). This works alongside system game volume, so with
  system volume at 50% and Menu sounds at 30%, clicks stay extra soft. Adjusting the level also turns menu sounds on and
  plays a sample tick at each step.
