# Your library: game cards, play status, ratings and notes

Every game on your shelf has its own **game card**: a clean page showing its cover, release info, your play time, status,
notes, saves and related games already in your collection.

Long highlighted titles scroll gently to the end and back once before resting (reselect to scroll again). When nothing
is moving, pocket-ui rests idle until the clock, battery or a button press updates.

On Home, small title cards without box art scale down or use short console names so everything stays legible.

## Opening a card

Press **X** on a game in Continue, a console list or Favourites. Every look opens **Game details**.
Choose a section with the D-pad and press **A**. The section opens as its own page, with one row per action. Each row
says what it does and shows its current value on the right, such as your play time, your save states or your status.
Press **A** on the row you want. **L1** and **R1** turn to the previous or next section, and **B** goes back to Game
details with that section still picked. When you close something you opened from a row, you land back on the same row.

- **Play & options** lets you play or resume, choose an emulator under **Runs on**, and open **Game options**.
- **Saves** shows your save states. When available, **Sync saves**, **Older saves** and save conflicts appear here too.
- **Info** opens the **Overview**, the full record under **Full details**, your status and rating, and achievements.
- **Manual & media** has [Artwork & match](#artwork--match), the [3D Box](#the-game-box), plus the game's manual and screenshots when available.
- **Cozy extras** has your note, favourite switch, Similar games, Stickers, Hide and Delete (with **Hide** and **Delete** shown right on the tile preview; **Delete** stays hidden on Android where ROMs live in shared storage).

If a ROM file is empty and can't launch, a **Problem** notice on the info page, box front/back and full card explains
why and tells you to recopy it (scrolling cleanly even with Large text or long titles).

| Button | On the card |
|---|---|
| A | Open the highlighted section or action. |
| B | Close the current view. From a section page, return to Game details. From Game details, return to the same game on the shelf. |
| L1 / R1 | On a section page, turn to the previous or next section. |
| Y | Set your play status or [star rating](#my-rating). |
| X | Write or edit your personal note. |
| START | Open [Game options](options.md#game-options) to tweak picture, frame, performance, controls or emulator before launching (or [Performance & fan](performance.md#portmaster-ports) for PortMaster ports). |
| D-pad | Move between sections, or up and down through a section page's rows. On Just Play, Right on Play & options suggests another game. |
| SELECT | Open the full **3D Box**. You can also tap the case beside the title. |

## The info page (Split)

Choose **Info** and then **Overview** in any look. On the left: cover art
(or a console title card), status, play time, last played, star rating, achievements, **Save slots** ("3 of 8" or "All
empty" shown on the console's cartridge/memory card for pocket-core games, just like the
[pause menu](pause-menu-saves.md#save-slots-where-i-quit-and-before-load)), plus speed and "Update available, in Extras"
for PortMaster ports. On the right: title, console and year ("Favourite" if starred), metadata (developer, publisher,
genre, series, players, review scores) and a Wikipedia or gamelist description with source credit. Facts and description
scroll smoothly beneath the fixed header so long info blocks never push the summary away.

| Button | On the info page |
|---|---|
| A | Play the game, or open [Connections](#connections) when highlighting a linked developer, publisher, series or genre. |
| B | Return to Game details. |
| Y | Set play status or star rating. |
| X | Write or edit your note. |
| START | Open [Game options](options.md#game-options) (or Performance & fan on ports). |
| D-pad Up / Down | Step through linked facts (marked with an arrow), then scroll facts and description. |
| L1 / R1 | Page through facts and description. |
| SELECT | Return to Game details. |

Long titles on both the info page and full Details page split gracefully at ` - ` or `: ` into a main title and smaller
subtitle (up to three lines, scaling down before truncating) without shifting cover art or facts.

## The game box

Press **SELECT** in Game details, tap the case beside the title, or choose **3D Box** under **Manual & media** to hold
the game's case in your hands. It can be a cardboard cartridge box (horizontal for SNES), PS1/Saturn jewel case,
colour-coded PS2/GameCube/Wii/Xbox DVD case, Mega Drive clamshell, PSP UMD case, DS case, or pocket-ui's signature case.
The whole case stands on a calm page, and you can turn it all the way round to see its front, its spine and its back.
With [**Real box backs**](extras.md#screenscraper) on, the original artwork fills the entire back of the case,
including on the lower screen. If the game has a supported save, press **L2** or tap **Save card** in 3D Box
to read your progress separately. Press **L2** again or **B** to return to the original artwork.

| Button | In 3D Box |
|---|---|
| D-pad Left / Right | Hold to turn the box. Let go and it slows down softly. |
| D-pad Up / Down | Hold to tilt the box and see its top or its bottom. |
| L1 / R1 | Step to the previous or next side: front, spine, back. |
| A | Show the back, or the front again when the box is turned away. |
| L2 | Open or close the **Save card** when both the original back and your save progress are available. |
| Y | Open the fullscreen readable back (press **Y** or **B** to return to the 3D Box). |
| X | Open the photo album when saved milestone photos exist (with [Photos of big moments](#photos-of-big-moments) On), or open the **More** menu otherwise. |
| START | Open [Game options](options.md#game-options), with **Runs on** for this game's emulator. |
| SELECT | Return to Game details. |
| B | Return to where you opened the 3D Box from (Manual & media, Game details, or the shelf). |

The side you are looking at is lit in the row of **Front**, **Spine** and **Back** under the box. On a touch screen, drag
the box with your finger, flick it to let it spin, double tap it to see the front, or tap **Front**, **Spine** or **Back**.

Press **Y** for the **Full back** reading view whenever you want to read the back at full width on smaller screens:

| Button | In Full back view |
|---|---|
| D-pad Up / Down, L1 / R1 | Scroll the description and facts; Up/Down also steps through linked developer, publisher, series and genre pills. |
| A | Follow a highlighted fact into [Connections](#connections). |
| R2 | On a real box back: zoom in to read it. The D-pad pans around; **B**, **Y** or **R2** zooms back out. |
| Y or B | Return to the rotatable 3D Box. |
| SELECT | Return to Game details. |

Pressing L1/R1 leaves any highlighted fact. The back mirrors a real retail box: title banner up top, gameplay screenshot
and title screen beside the blurb, metadata and your play stats underneath, and the console logo at the bottom. If no
description is cached yet, it tells you why ("No Wikipedia article for this game" vs "Offline: the description comes
with Wi-Fi", which fetches automatically next time you're online).

### PlayStation 1 clear jewel cases

PlayStation games now sit in clear jewel cases with a smoked-acrylic ribbed translucent hinge on the left, matching real
retail CD cases for both NTSC and PAL releases, with covers up to 19% larger and no double black bar on NTSC ScreenScraper
covers.

## Where you are in the game

**Living Box Backs** reads your party and progress from supported in-game saves. It works offline without an account.
Open **3D Box** with **SELECT** in Game details. If the game has original back artwork, press **L2** for your
**Save card**. Otherwise, turn the box over with **A** to see your progress on the back, or press **Y** to read it
at full width.

- **Progress cards across 80 games:** Pokémon party sprites and earned badges (Gold/Silver/Crystal,
  Ruby/Sapphire/Emerald, FireRed/LeafGreen and party icons through DS SoulSilver), **9 PlayStation 1 memory card classics**
  (*Final Fantasy VII*, *VIII*, *IX*, *Tactics*, *Crash Bandicoot 2*, *Spyro the Dragon*, *Metal Gear Solid*, *Castlevania:
  Symphony of the Night* and *Resident Evil 2*), our first Sega Mega Drive (*Sonic the Hedgehog 3 & Knuckles*) and NES (*The
  Legend of Zelda*) classics, progress bars for Super Metroid, Super Mario World, Super Mario 64 and Yoshi's Island, plus
  pendants, crystals, Triforce pieces, emeralds, souls, hearts, medallions and switches across supported hits.
- **Everywhere you check your progress:** The same live summary shows beside **Continue** on the shelf and on
  [Where was I?](continue.md#where-was-i). Turn off Settings → Look → Cozy extras → **Progress from saves** any time if you
  prefer plain box backs without save reading.

For games whose save format isn't supported yet, your [RetroAchievements](achievements.md) step in when signed in
(*"34 of 60 achievements · 56%"*, shown once you've unlocked at least one; cached offline and refreshed on Wi-Fi at most
once an hour after play; hidden if **Progress from saves** is Off).

![The back of the Super Metroid box: "62% items · game clock 4:31" with its bar at the top, then a picture from the game and the description](pictures/case-back.webp)

Progress always reads the game's real save file (`.srm`, `.sav`, `.dsv`, `.eep`, `.mcr`, `.mcd`), never a save state, so it
matches across every Pocket and emulator. The game clock is the game's own internal timer (separate from pocket-ui's Played
counter; imported saves from another handheld read "Played: Not here yet" until you play here).

| Games | Versions |
|---|---|
| Pokémon Red, Blue, Yellow, Gold, Silver, Crystal, Ruby, Sapphire, Emerald, FireRed, LeafGreen | USA and Europe in English |
| Super Metroid, Metroid: Zero Mission, Zelda: A Link to the Past, Link's Awakening DX, Oracle of Ages, Oracle of Seasons, The Minish Cap, Ocarina of Time | USA |
| Super Mario World, Super Mario All-Stars + Super Mario World, Super Mario 64, Mario Kart 64, Star Fox 64, Paper Mario, Zelda: Majora's Mask, Donkey Kong Country 1 to 3 | USA |
| Diddy Kong Racing | USA, Europe |
| Pokémon Diamond, Pearl, Platinum, HeartGold, SoulSilver, Black, White, Black 2, White 2 | USA and Europe in English |
| Golden Sun, Golden Sun: The Lost Age | USA and Europe in English |
| Final Fantasy III (VI), EarthBound, Chrono Trigger, Fire Emblem, The Sacred Stones, Kirby & the Amazing Mirror | USA |
| Role-playing games: Super Mario RPG, Lufia II, Pokémon Mystery Dungeon: Red Rescue Team, Final Fantasy VI Advance, Tactics Ogre: The Knight of Lodis, Breath of Fire II, Mario & Luigi: Superstar Saga | USA |
| Banjo-Kazooie, Metroid Fusion, GoldenEye 007 | USA |
| PlayStation 1: Final Fantasy VII, Castlevania: Symphony of the Night, Crash Bandicoot 2: Cortex Strikes Back, Spyro the Dragon | USA, Europe |
| PlayStation 1 RPGs: Final Fantasy VIII, Final Fantasy IX | USA, Europe, Germany |
| PlayStation 1 stealth: Metal Gear Solid | USA, Europe, Spain |
| PlayStation 1 tactics & survival: Final Fantasy Tactics, Resident Evil 2 | USA |
| Sega Mega Drive: Sonic the Hedgehog 3 & Knuckles | USA, Europe |
| Game Boy & GBA classics: Advance Wars, Castlevania: Aria of Sorrow, Super Mario Land 2: 6 Golden Coins | USA, Europe |
| NES & SNES classics: The Legend of Zelda (NES), Super Mario World 2: Yoshi's Island | USA |
| SNES RPGs: Secret of Mana | USA, Europe, Germany |
| Mother 3 | English fan translation 1.3a (HQ Sound) |
| Wario Land 4 | USA, Europe |
| Sonic Advance, Sonic Advance 2, Kingdom Hearts: Chain of Memories, Castlevania: Circle of the Moon, Pokémon Pinball: Ruby & Sapphire | USA |

Games are matched strictly by ROM content and verified with real save checksums. Unrecognised hacks, other revisions or
corrupt saves show nothing rather than guessing wrong. Multi-slot RPGs (like A Link to the Past or Super Mario
All-Stars) show the slot you saved most recently.

## Two screens (RG DS Plus)

On the RG DS Plus your shelf is on the upper screen, exactly as on every other handheld. The lower screen shows the
game your shelf rests on as if it stood on the table in front of you: its console with its cartridge, DS
card or disc right beside it, and a strip with the game's name, when you last played it and how long in all, what its
save knows (your level, your team) and how many of its save slots hold a save. A game that earned a trophy shows its
cup at the end of the strip. A system shows its console and how many games it has.

If you have the game's label, it appears on the cartridge, card or disc. Otherwise, the cover fits inside the label.

A handheld on the lower screen shows your game on its display: the picture of where you left off, or the game's
screenshot if you have not played it yet. A DS or 3DS shows it on both of its screens. A game without a picture
keeps a dark display.

With the 80s, 90s, 2000s, Firefly or Night Express theme both screens are one room: the lower screen shows that room's wall and desk, with its
lamp at the back. Firefly's lantern goes out in Light mode. With Seasons on, the lower screen gets the season's touch too.

Press **A** and the cartridge goes into the console on the lower screen, the slot lights up, and the game starts on the
upper screen as soon as it is ready; nothing waits for the lower screen. By default the lower screen turns off while you
play to save battery, or you can set Settings → Screen & sound → **While playing** to **Console desk** or **Manual & notes**
for a live map, shared chart, manual and Markdown walkthrough reader with touch zoom, chapter jumps, Screen off backlight
toggle and saved bookmarks right beside the game. DS games use both screens, as on a real DS. Settings → Screen & sound →
[Lower screen](settings-sound.md#screen--sound) turns the lower screen off; Kids mode keeps it dark too.

When you open a game's card (**X**) or the recent games (hold **SELECT**), the lower screen shows that game's console. Press
**HOME** in a game and the lower screen comes on with your game in its console and a **Continue** button; when you quit,
the cartridge comes back out onto the table. DS games keep their lower DS screen under the pause menu.

The lower screen is a touch screen. Tap the console or the strip to open the game's card above, tap again to close it,
and tap **Continue** under the pause menu to play on. A tap never starts a game; everything also works with the buttons.

When you search for a game, the keyboard moves to the lower screen: big keys for your thumbs, with **123** for digits,
**Shift**, **Space**, **Delete**, **Clear** and **Done**, and a line above them with what you typed and how many games it
found. The upper screen keeps the whole list, and it changes with every key. The buttons still type too: the key under
your cursor lights up below. **Done** shows the list, **B** closes the search, and the lower screen goes back to what it
showed before.

## Photos of big moments

Off until you turn on Settings → Playing → **Photos of big moments**. Whenever your in-game save hits a milestone
in any supported game above (a Pokémon badge, every 10th level for your party leader, Zelda boss remains/instruments/
essences/medallions, Paper Mario Star Spirits, Mario Kart 64 gold cups, Star Fox 64 medals, Super Mario 64 star doors,
every 10% items/exits/Jiggies/balloons, or new chapters/missions), pocket-ui quietly snaps a retro instant photo and
tucks it inside the game's case (works in pocket-core and pocket-ui for Android's player; clock time alone never
triggers it).

Play stays completely uninterrupted. When you **Save & quit** (with Game start animation set to Cozy), your new photo (or
a little stack of them) slides softly into the case with a click, wearing a red **New** tab next time you open it. Pick
the third setting, **Also in play**, if you want a subtle shutter flash and developing Polaroid-style snap right during
gameplay *(Linux handhelds only; TrimUI Brick and pocket-ui for Android offer Off and On)*.

From the front of the box, press **Down** to open the case and flip through your album, newest on top, stamped with the
milestone, game clock and date (*"Badge 3 · 4 h 12 min · 18 Nov 2026"*):

| Button | In the open case |
|---|---|
| D-pad Left / Right | Flip through photos. |
| A | Hold the photo up closer with its caption (B puts it back). |
| X | Delete photo (A confirms, B keeps). |
| B, D-pad Up | Close the case. |

Each snap captures the gameplay frame a few seconds *before* you opened the save menu (up to 320 px wide). Milestones
don't duplicate if you reload an older save, capped at 5 per session and 30 per game (~1.5 MB, oldest cycled out).
Stored privately in `album/<system>/<game>/` and never uploaded anywhere. Turning it Off (or turning Cozy extras →
**Progress from saves** Off) disables snapping cleanly.

## Stickers on the case

Mark your favourite boxes with five slightly tilted collector stickers: **Completed** (green tick), **100 %** (gold
seal), **Favourite** (star), **Playing now** and **Game of the year** (with your chosen year). Under **Cozy extras**, highlight **Stickers** and press A. Toggle stickers with A; on Game of the
year, adjust the year with Left/Right (defaults to release year or current year). In the box with Playful cases On,
closing the sheet presses each new sticker down with a subtle click and lifts removed ones away (any button skips).

Stickers appear on box fronts in Shelf and Cabinet, plus one mini badge at the top of the spine on the shelf (priority:
Game of the year → 100 % → Completed → Playing now → Favourite). Saved in `library.json`, synced via [Sync](sync.md) and
included in backups.

## Connections

On the info page and box back, developer, publisher, series and genre values marked with an arrow jump straight to
**your other games** sharing them. Highlight a pill with Down and press A:

- **Developer:** "More from Criterion Games" (chronological)
- **Publisher:** "More published by Electronic Arts" (chronological)
- **Series:** "Burnout series, in release order" (includes this game for context)
- **Genre:** "More racing games" (alphabetical)

Opens as a normal shelf: A plays, X opens another card, B steps right back to where you came from (merging multi-console
copies to your preferred [Versions](curator.md#versions)). Smart matching handles name variations ("Criterion" /
"Criterion Games" / "Criterion Studios", "Racing" / "racing video game") and infers series from titles when you own two
or more entries. Links only appear when you actually own another matching game. Disable anytime under Settings → Look →
[Cozy extras](settings.md#cozy-extras) → **Game connections**.

## What the card shows

- **Header:** box art, title, console, release year, player count, status and play time.
- **Pictures:** "In the game" screenshot and "Title screen" when available and Settings → Games → Box art & downloads →
  **Pictures** is set to Box art and screenshots ([Box art & downloads](extras.md#pictures)).
- **About the game:** developer, publisher, genre, series and Wikidata review scores (e.g. "Metacritic 92 · via
  Wikidata"), plus "Listed as" if database spelling differs from your filename.
- **Your game:** Highlight **Game options** to see which emulator runs the game and press **A** to change its settings.
  Open **Artwork & match** to update pictures or correct the game details. Below these rows you can see your status, star rating, play time, sessions, last played, note, visual **Save slots** on the cartridge or
  memory card ([pause menu](pause-menu-saves.md#save-slots-where-i-quit-and-before-load)), "Continue: 2 h ago",
  [Achievements](achievements.md) progress and what the game uses of the **Battery** ("About 18% an hour"; see
  [Battery in this game](pause-menu.md#battery-in-this-game)). PortMaster ports also show **Speed** (plus "Busy core?
  Press START" when detected; see [PortMaster ports](performance.md#portmaster-ports)).
- **Two versions of this game's save:** appears only when [Sync](sync.md) spots a save conflict between devices. Press A
  to pick the winner ([Two versions of a save](sync.md#two-versions-of-a-save)).
- **Similar games**, **Versions** and **Stickers:** Curator rows (each toggleable under Settings → Games → Curator).
- **Screenshots (N):** appears once you've snapped screenshots with HOME + A ("Newest: Today"); press A for this game's
  [gallery](playing.md#looking-at-your-screenshots).
- **Game manual:** appears for games [ScreenScraper](extras.md#screenscraper) has the original manual of; press A to read
  it page by page (L1/R1 turn the page, A zooms in; on a touch screen swipe sideways or tap the right or left half).
- **Description:** opening summary from English Wikipedia (or your [gamelist](library-files.md#your-gamelists) / offline
  facts fallback).
- **More by … / Other games in …:** only games **you actually own**, never a store.
- **Delete from the card** and **Hide from the shelf:** the last two rows of the card ([details below](#hide-or-delete-a-game)).

Even homebrew, ROM hacks and test ROMs not in the offline database get a full card with your status, play time and note.

## Play status

Press **Y** on a card to pick a status:

| Status | Mark on the shelf |
|---|---|
| Not started | none |
| Playing | a dot |
| Paused | two bars |
| Completed | a tick |
| Dropped | a dash |

Marks show on the right edge of spines and lead your game subtitle ("Playing, last played 2 h ago ...").

After your **second session** (at least 1 minute each) of an unmarked game, the card gently prompts "Playing? Press Y" with
Playing highlighted; picking any status (including Not started) clears the prompt.

### Your keepsake card

When you set a game to **Completed**, a keepsake card comes up over its card: the cover, the game's name and system, and
what pocket-ui knows of your play. That is the day you finished it, your total play time, your stars and your
RetroAchievements count (gold when you have them all). A line only shows when it is known, and the day needs Play
history on. Press **A** or **B** to put the card away. It only comes up when the status changes to Completed. To see it
again later, press **Y** on the game's card and then **X Keepsake**.

## My rating

Rate any game 1 to 5 stars under **Y → My rating** (all the way left clears back to "Not rated"). Feeds into
[Lens](curator.md#lens) filtering, **Best rated first** sorting, plus [Just Play](curator.md#just-play) and
[Similar games](curator.md#similar-games) taste weights (5 stars = strong boost like a Favourite, 4 = mild boost, 3 = neutral, 1 or 2 =
discourage similar picks).

## Wrong game? Choose another

Wrong metadata? Press **Details → Artwork & match → Wrong game? Choose another** to pick the closest match on that console (or **None of these**
to clear facts). Saved in `library.json` and overrides automatic checksum/serial/filename matching. *(Covers are matched
separately; see the next section.)*

## Artwork & match

On the box or info page, press **SELECT** for Details. Under **Manual & media**, open **Artwork & match**.
Choose [Wrong game? Choose another](#wrong-game-choose-another) to correct the facts. On Android,
**Choose cover…** opens the photo picker. **Reset to automatic** removes your custom cover.

Wrong or missing cover or screenshot? Select **Look up artwork again** (requires Wi-Fi). pocket-ui clears
the cached images for that game, checks its ROM checksum or PS1 and PS2 disc serial again
([PlayStation 1 and 2 discs](library-files.md#playstation-1-and-2-discs)) and fetches fresh art, updating the shelf
title and facts if the match changes. Any spine, box back, label and description from
[ScreenScraper](extras.md#screenscraper) are cleared too, and fetched fresh when ScreenScraper is on. *(Note: this also
replaces any custom PNG under that filename.)*

For systems that get pictures only from ScreenScraper, such as Sega Model 3, turn on pictures and ScreenScraper
to see **Look up artwork again**. The next ScreenScraper scan fetches the new pictures.

## Notes

Press **X** on a card to jot down an 80-character note (like "after the first boss") using the on-screen keyboard (START
saves; clear text + START removes it).

## Change several games at once

Want to give ten games the same label or mark a whole series as Completed? Pick them on the shelf and change them
together.

1. Open a game's card with **X**, go to **Cozy extras** and choose **Pick several games**. You are back on the shelf with
   that game marked, and the top line counts your picks ("3 selected").
2. Move along the shelf as usual and press **A** to mark or unmark a game. Every marked game wears a tick.
3. Press **START** for what to do with all of them:
   - **Add a label:** puts one of your labels on every marked game (make labels on a game's card under **Stickers**).
   - **Add to Favourites** or **Remove from Favourites**.
   - **Set status:** Not started, Playing, Paused, Completed or Dropped, for all of them in one go. No keepsake card pops
     up for each one.
   - **Hide from the shelf:** hides them all, with one message saying how many. Bring them back under Settings → System →
     Storage → **Hidden games** (on Android: Settings → Games → **Hidden games**).

**B** leaves picking without changing anything. **SELECT** works as always while you pick (tap for Search, hold for
Recent games). There is no way to delete several games at once, on purpose: delete a game from its own card.

Picking works in the Shelf, Split and Cabinet looks. Easy shows one game at a time and has no picking.

## Hide or delete a game

From Game details open **Cozy extras** and scroll to the last two actions.

- **Hide from the shelf:** hides the game everywhere (Home, lists, Favourites, Search, Curator, On start,
  [web companion](web-companion.md)) without deleting a single byte, great for BIOS tests, demos or spare discs. Restore
  anytime under Settings → System → Storage → **Hidden games** ([Play history](curator.md#play-history) keeps past time).
  On pocket-ui for Android, Storage holds just this list: Android looks after the storage itself.
- **Delete from the card:** names the game, previews space freed and filenames ("Frees 2.3 GB: 3 files."), then asks
  twice (A, then A again; B cancels). Removes every file belonging to the game (`.cue` + `.bin`, `.gdi`, `.m3u` discs,
  single-game folders, `.zip` or `.7z`), plus its cover art, screenshots, `gamelist.xml` entry with exclusive scraped
  media, and its [Shelf space](settings-playing.md) slot, clearing it immediately from Recent games, Continue and
  Favourites.

  **Saves and states** stay safe by default unless you flip the row above Delete to **"Delete too"** (shared PS2/GameCube
  memory cards and PS2 disc states are never deleted automatically; if [Sync](sync.md) is active, you're warned that
  deleting saves removes them on synced devices too). Deletion is permanent (no recycle bin), though play time, status and
  notes stay in `library.json` if you ever re-add the game.

  Unavailable while a game is running or in [Kids mode](kids-mode.md) (kids have no game card), and hidden where
  pocket-ui can't write to your ROM folder: pocket-ui beta for dArkOS mounts games read-only, and on Android your games
  sit in shared folders managed by other apps (delete them with your Files app there). The
  [web companion](web-companion.md) offers the exact same Delete action on each game's page.

## Where it is kept

Statuses, ratings, notes and session counts live in `/storage/.config/pocket-ui/library.json` (written safely against
power cuts with an automatic `library.json.bak` fallback, keyed by file path).

Wikipedia descriptions cache once in `/storage/.config/pocket-ui/wikipedia/` (delete the folder to re-fetch) and fill
in quietly in the background on Wi-Fi while idle (sharing the little corner dot with box art).

## Where the facts come from

- **Wikidata** (CC0 public domain): bundled offline across ~30 consoles for title, year, developer, publisher, genre,
  series, game mode, player count and Wikidata-recorded review scores (naming the reviewer).
- **Wikipedia** (CC BY-SA 4.0): fetched on demand over Wi-Fi and cached locally with attribution
  (`Text: Wikipedia, “<article>”, CC BY-SA 4.0`). Identifies itself simply as `pocket-ui-wiki/0.1` and sends nothing
  personal beyond the requested article titles.
