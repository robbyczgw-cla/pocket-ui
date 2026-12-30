# Games from your RomM server

[RomM](https://romm.app) is a self-hosted game library you run on a home server, NAS or PC. Pair your Pocket once and
your RomM games appear right on the shelf beside your local games, complete with RomM's titles, box art and descriptions.
The first time you launch one, pocket-ui downloads it; after that it lives on your SD card like any local game and plays
completely offline.

## Pair the Pocket

**From your phone or computer**, open the [web companion](web-companion.md) and go to **More → Accounts → RomM**.
Enter your server address, choose **Pair with RomM**, then **Open RomM to approve**. Check the address and code
before you approve. You can close the tab and come back to Accounts to see when the Pocket is paired.

**On the Pocket**, follow these steps.

1. Open Settings → Games → **RomM**.
2. **Server:** enter your RomM address with the on-screen keyboard, just as you type it in a browser, like
   `192.0.2.10:8080`, `romm.example.com` or `https://games.home/romm` (if you omit `http://` or `https://`, pocket-ui
   assumes `http://`). Press **START** to save.
3. **Pair with QR code:** your Pocket displays a QR code and an 8-letter code. Scan it on your phone, log in to RomM if
   prompted, and approve the Pocket. Your Pocket detects approval automatically and shows **Paired as** with your
   username. *(No camera handy? Open the `…/pair/device` address shown under the QR code and type the 8-letter code.)*
4. pocket-ui pulls your RomM catalogue and puts your games right on the shelf.

QR pairing requires RomM 5.0 or newer. Running RomM 4.8 or 4.9? Use **Pair with a code** instead: in RomM open your
profile → *Client API Tokens*, create a read-only token for your Pocket, click *Pair*, and enter the 8-digit code shown
(valid once for 5 minutes).

pocket-ui never asks for your RomM password. It stores only the token RomM issues (readable only by pocket-ui). It reads
your games, consoles, files, covers, BIOS files and username, and writes nothing but your saves (see
[Your saves on every Pocket](#your-saves-on-every-pocket)). A token from **Pair with a code** only reads.

## Playing a RomM game

RomM games look and feel just like games already on your card. Press A to launch, and a progress bar shows **Getting the
game from RomM, once** ("3 MB / 8 MB"). As soon as the download finishes, the game starts. Press **B** to cancel anytime;
the next launch picks up right where it left off.

- **Download without starting:** open a game's card (**X** on the shelf, then **Download** in Details) to download it in the background without launching the emulator. You can keep browsing the shelf while it downloads; press **A** on the row again to stop it.
- **Download a whole console or Favourites shelf:** while on a console shelf or on **Favourites**, tap **HOME** to open [Quick settings](quick-settings.md) and choose **Download this shelf**. pocket-ui shows how many games are missing, their total size and your free space, skips games already on this Pocket, and downloads the rest one by one in the background. Choose **Keep browsing** to return to the shelf while it finishes, or **Stop download** to cancel at any time. On the card of a game waiting in the queue, **A** skips just that game. Your handheld stays awake while the download runs. Starting a game pauses the download, and it goes on by itself when you are back on the shelf.
- Downloaded games land in their console folder with their server filename (`roms/gba/Game.gba`). Multi-file disc games
  (`.cue` plus tracks) download into their own folder and launch from their `.cue` or `.m3u`. The first game you download
  for a console also pulls that console's missing BIOS files from RomM.
- Existing files on your SD card are never overwritten, and duplicates with the same filename appear only once.
- Favourites, play time and saves work identically before and after downloading.
- Downloaded games stay on your card even if you unpair or your server goes offline.

## Send a game from RomM's website

On RomM 5.4 or newer you can send a game to your Pocket from your computer or phone: open the game in RomM, choose
**Install on device** and pick your Pocket. While your Pocket is on its shelf and online, it picks up the game within a
minute, downloads it into its console folder and shows **Installed from RomM · Golden Sun**. The game is on the shelf
right away, and RomM tells you it's done.

- RomM lists your Pocket as a device once it is paired by QR code. A Pocket paired before keeps working: it shows up in
  RomM after its next start with Wi-Fi.
- Nothing is downloaded while you play, while pocket-ui updates or in Kids Mode. When you start a game mid-download, the
  download pauses and continues later, right where it stopped.
- If the connection drops, the download continues on the next try. A half-downloaded game never shows up on the shelf.
- A game already on your SD card is never replaced: RomM hears that it's already installed.
- When a game can't be installed (not enough space, or a console your Pocket doesn't play), your Pocket says **Couldn't
  install from RomM** and RomM's notification tells you why.
- Older RomM servers don't have this feature. pocket-ui notices that and doesn't ask them again.

## BIOS files from RomM

Some consoles need a BIOS file to start their games, like the Sega CD, the PC Engine CD and the Saturn, and a few
PlayStation games run better with one. If your RomM server keeps BIOS files (RomM calls them firmware), your Pocket gets
them from there too:

- **With a console's first game:** the first time you download a RomM game for a console, pocket-ui also gets that
  console's BIOS files your Pocket doesn't have yet, before the game starts. If RomM has none or can't be reached, the
  game starts anyway. A game you send from RomM's website brings its console's BIOS files the same way.
- **Anytime:** Settings → Games → RomM → **Download BIOS files** gets every BIOS file RomM has for the
  consoles your Pocket plays and that isn't on your Pocket yet. The row shows the progress ("2 / 5"), and the page says
  what happened: "3 BIOS files downloaded." or "All BIOS files are already on this Pocket."

BIOS files go into the BIOS folder your emulators read (`roms/bios`; on Android the `bios` folder of your games folder),
with Dreamcast's in `bios/dc`. A file that is already there, under any mix of capital and small letters, is never
replaced, and each new file is checked against RomM's size and checksum before it goes in.

**Paired before?** If the row says **Pair again**, press A and approve the QR code once more (RomM 5.0 and newer) so
RomM lets your Pocket download BIOS files.

## Keeping the list up to date

pocket-ui refreshes your RomM library automatically shortly after booting (when online and idle), or anytime you press
**Refresh the games**. The RomM page shows how many games and consoles were found and when it last synced. Systems your
Pocket doesn't play (like PS5 or PC) stay off the shelf and are counted separately on the page.

## Big libraries: what comes onto your SD card

Two rows on the RomM page keep a big library from filling your SD card:

| Row | Choices | What it does |
|---|---|---|
| **Show games** | All, Downloaded | **All** puts every RomM game on the shelf, and each downloads the first time you start it. **Downloaded** shows only the games already on this Pocket. The row shows how many games each choice has. |
| **Box art for** | All games, Downloaded games | **All games** downloads box art, screenshots and title screens for every RomM game. **Downloaded games** gets them only for games on this Pocket. A game that isn't here gets its pictures when you open its card. |

With **Show games** on **Downloaded**, your RomM library is still one press away: in [search](playing.md#finding-a-game),
press **R2** (**All RomM**) to find every RomM game, downloaded or not. Pick one and press A to download and play it,
or X for its card. You can also switch **Show games** from the shelf: tap HOME and change **RomM games** in
[Quick settings](quick-settings.md). Both places change the same setting.

When you first pair with a RomM list of more than 2,000 games, **Box art for** starts at **Downloaded games** and the
page says so. Pairings from before keep **All** and **All**.

While **Box art for** is on **Downloaded games**, **Delete art of other games** shows how much the pictures of the games
that aren't on this Pocket take. Press A and the page asks once more with the size; press A again to delete them, or B
to keep them. Only pictures pocket-ui downloaded for those games are deleted. Covers you set yourself and the pictures of
games on this Pocket stay.

## Box art from RomM first

Picked the perfect covers in RomM already? Switch on **Box art from RomM first** on the RomM page. It starts **Off**, so
nothing changes until you switch it on.

| Row | Choices | What it does |
|---|---|---|
| **Box art from RomM first** | Off, On | **On** gives every game RomM has a cover for that cover first, before pocket-ui looks anywhere else. Games RomM doesn't have, games without a cover in RomM and covers RomM can't send get their box art the usual way, from the libretro collection and ScreenScraper. **Off** keeps the usual order. |

It works for the box art that comes by itself, for the download in Settings → Games → [Box art & downloads](extras.md)
and for **Look up artwork again** on a game's card. Box art already on your Pocket stays as it is, and so does a cover
you chose yourself. To swap a cover for RomM's, open the game's card and choose **Look up artwork again**. Only the cover
comes from RomM. Screenshots and title screens come the usual way.

## Your saves on every Pocket

Pair two handhelds with the same RomM and play a game on one, then go on where you left it on the other. Your in-game
saves of RomM games go to RomM after you quit and come back on every Pocket paired with it. The page right after
pairing says it once: **Saves sync with RomM.** Switch it under Settings → Games → RomM → **Sync saves**.

- **After you quit** a RomM game, its save goes up while you are back on the shelf ("Save sent to RomM · Golden Sun").
- **When your Pocket wakes up**, it retries waiting saves and checks your last game if it came from RomM.
  If you start a game while Wi-Fi reconnects, press **B** to skip the wait and play right away.
- **Before a RomM game starts**, pocket-ui looks for a newer save on RomM, for a few seconds at most, and the game starts
  with it ("Save from RomM · Golden Sun (RG35XX Plus)"). No answer? The game starts with the save on this Pocket.
- **Sync one game anytime:** open a downloaded RomM game's card and choose **Saves** → **Sync saves** in Details to sync that game's in-game save and Continue state right away. The row shows the result ("Up to date", "Synced: save sent to RomM", "Synced: save from RomM", or a clear message when offline).
- **A Pocket that never synced this game before** takes the save on RomM and keeps its own in Older saves.
- **Played on two Pockets before they synced?** Both saves are kept and the newer one is played on: "Golden Sun: took
  RomM's save, yours is in Older saves" or "Golden Sun: kept yours, RomM's is in Older saves". The game's card →
  Details → **Saves** → **Older saves** brings the other one back. RomM keeps earlier versions too, as many as its owner set.
- **Two different saves:** sometimes only you can tell which save is the right one, for example when an upload from
  another evening reaches RomM late. The game's card → **Saves** then shows **Two different saves**. Press **A**, pick
  **This Pocket's save** or **RomM's save** (each with its date, RomM's also with the handheld it came from) and press **A**
  again. Until you choose, you play on with the save here and nothing of this game syncs. The other save stays in Older saves.
- **Played on in Continue after your last in-game save?** If that play is newer than the save on RomM, nothing is
  replaced: you continue where you left off, and RomM's save waits in Older saves ("Golden Sun: your Continue is newer,
  RomM's save is in Older saves"). Your next in-game save goes to RomM as usual.
- **No Wi-Fi or the server is off?** You play your save as always; it goes up with the next sync, after the next game
  or when the list is read. The page says how many saves wait.
- **Your Continue syncs too.** When you quit a RomM game, the moment you quit at goes to RomM along with its save
  ("Save and Continue sent to RomM · Golden Sun"). Start the game on another Pocket that plays it with the same emulator
  core, and you land right at that moment ("Continue from RomM · Golden Sun").
- **Only your saves, not your Continue?** Switch off Settings → Games → RomM → **Sync Continue states**. Your Continue
  then stays on this Pocket, and your in-game saves still sync as before. It is on unless you switch it off.
- **Made for your Pockets.** Your Continue goes to RomM as a standard state file, marked as pocket-core's. A moment only
  loads in the very version of the core that made it, and RomM's player in the browser runs other versions, so RomM
  lists your Continue there as another emulator's state instead of opening it. States made in the browser or in other
  apps stay on RomM too: your Pocket says "Only pocket-ui Continue states sync here." and starts from your own Continue.
  Continues sent by older pocket-ui versions still come down to your Pocket.
- **Only with the same core.** A moment only works in the core that made it, so a Pocket that plays the game with
  another core (gpSP and arqGBA, or melonDS and DSperate) leaves RomM's moment alone and starts from your save as
  usual. Its own Continue stays as it is.
- **Your own Continue is kept.** If RomM's moment is newer, the one on this Pocket moves to **Previous quit** in the
  pause menu's Load. If yours is newer, nothing changes and yours goes to RomM after you play.
- **Big moments:** up to 48 MB sync, which covers every console pocket-ui plays (most are well under 1 MB; N64 and
  PSP moments are the largest). On slow Wi-Fi a big moment may not arrive in time for this start. The game then
  starts from your save here, and the download picks up where it stopped at the next start.
- Saves from RomM's own player in the browser and from other RomM apps come to your Pocket too.
- **What syncs:** the in-game save (`.srm`, `.sav`) of games pocket-ui plays itself. A DS game that still has a
  DraStic `.dsv` beside it doesn't sync. Once you have played it here and saved in the game, move the `.dsv` to another
  folder (keep it as a copy) and the game syncs from then on. Not yet: save slots, the cartridge
  clock (`.rtc`), memory cards (PlayStation 2, GameCube) and games that play in another emulator.
- **Two games of one name** (on the same console, in any folder, also hidden ones, like a translation beside the
  original or two discs both called "Disc 1"): such a game doesn't sync with RomM, so no save can go to the wrong game.
  Its card says **Not synced: the name isn't unique**. Rename one of them to sync it.
- **Pocket Sync and RomM:** while **Sync saves** is on, RomM keeps the saves of RomM games and Pocket Sync keeps all your
  other games' saves, so a save never goes two ways.
- **Paired before (pocket-ui 0.8 or older, or with a code)?** The row says **Pair again**: press A and approve the QR
  code once more (RomM 5.0 and newer) so RomM can keep your saves.

## When something goes wrong

Errors show up in plain English right on the RomM page or when a download can't start:

| What you see | What to do |
|---|---|
| Can't reach your RomM server | Check Wi-Fi, make sure the server is running and double-check the address. |
| That name wasn't found on your network | Check the spelling of the name. If your server's address starts with `http://`, its IP address works too, like `192.0.2.10:8080`. For `https://`, keep the name the certificate was made for. |
| Your server's certificate isn't trusted here | Check that the date and time are right and that you typed the name the certificate was made for. The server also has to send its whole certificate chain, and the chain has to end at an authority this system trusts. Keep `https://`: without it, your sign-in crosses the network unprotected. |
| This system has no secure download tool | The system on this card was built without curl. Install a system or pocket-ui version that includes it. |
| That address answers, but not as a RomM server | Something else answered at that address (a router or another app). Check the port. |
| RomM doesn't accept this Pocket any more | The Pocket's token was revoked in RomM. Pair it again. |
| This RomM is older than 5.0 | Use **Pair with a code** instead. |
| Not enough free space: this game needs … more | Free up space on your SD card (Settings → System → Storage), then try again. |
| The download stopped | Your connection dropped. Launch the game again to resume where it left off. |
| Can't sync saves · Pair again | Pair again in Settings → Games → RomM (QR code, RomM 5.0 and newer). |
| Couldn't reach RomM · … goes up with the next sync | Nothing is lost: the save goes after your next game or when the list is read. |
| RomM doesn't have this game any more | Run **Refresh the games**. |
| Couldn't install from RomM · … | RomM's notification says why: free up space, or pick a game for a console your Pocket plays. |
| This pairing can't download BIOS files | Press **Download BIOS files** (it says **Pair again**) and approve the QR code once more. |

## Unpair

In the web companion, choose **Sign out** on the RomM card, then **Confirm sign out**. Check the number of
pending uploads first. Signing out clears the upload queue and unfinished downloads. Changing servers or users also clears the queue.
Your downloaded games and local saves stay on the Pocket.

To renew your login, choose **Pair again** with the same server and username. This keeps your pending saves.
If the Pocket cannot verify the account, try again when the server is reachable. If uploads are waiting, let them
finish or sign out first to keep those saves only on the Pocket.

On the Pocket, go to Settings → Games → RomM → **Unpair** and press A again to confirm. Your Pocket forgets the server and token, and
undownloaded server-only games leave the shelf while anything already downloaded stays on your card. You can also revoke
the token inside RomM (*Client API Tokens*), which prompts your Pocket to pair again.
