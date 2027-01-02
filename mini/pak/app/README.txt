Install: unzip the whole zip into the card's top folder (the one with Roms/). It brings two folders: Apps/pocket-ui
mini.pak/ (the app itself) and App/pocket-ui-mini/ (the entry for OnionOS's Apps). Nothing else on the card is
changed.
Allium: start it from Allium's Apps: "pocket-ui mini". MENU on Home opens pocket-ui mini's own menu (Continue, Back to
the shelf, Settings, Device, Setup guide, and Exit to Allium). Holding MENU while the app starts still opens Allium's
list right away.
OnionOS: keep both App/ and Apps/ on the card. Open "pocket-ui mini" from Apps. Press MENU on Home and choose
Exit to OnionOS to return to its menu. Games started with the system launcher return to OnionOS's menu.
Settings that belong to Allium (Start at power on, SSH, Web file browser, FTP, Allium's theme) are not used on OnionOS.
Remove: on Allium, switch Settings > System & updates > Start at power on back to Allium first.
Delete only Apps/pocket-ui mini.pak/ and App/pocket-ui-mini/.
Keep .pocket-mini. It contains your saves, save states and settings.

On a shelf, A plays and X opens the game's card. L and R jump to the next first letter, L2 and R2 to the next system.
Up and Down show all games, favourites, completed or unplayed ones.
Home: X on a system's book shows its console; Left and Right change its look, L and R the console. R on Home opens
Quick settings (brightness, Wi-Fi, sounds, the built-in player and its look). MENU on Home opens the menu (including the
Device page for battery, storage, Wi-Fi, brightness, clock, sleep and updates, plus the Setup guide).
Setup guide: on a new card, three short pages let you pick language and look, your companion and the built-in player.
Existing installs keep their settings and skip the guide. START skips it at any time.
Search: Y on Home. Pick letters with the arrows and A, X goes to the games found, L and R choose a system.
A game's card: R puts the Completed stamp on and off, L reads your notes and the game's guides. Notes go in
.pocket-mini/notes/<SYSTEM>/<game>.txt (or .md); guides in Roms/Guides/<SYSTEM>/<game>.txt (or .md), where Allium's
in-game Guide finds them too.
Settings: Look & sound (colours, letters, text size, clock on 24 or 12 hours, companion, lived-in shelf, brightness,
sounds, language), Games & player
(built-in player, console looks, box art, ScreenScraper, RomM), Connections (Wi-Fi, SSH, Web file browser, FTP, clock)
and System & updates (sleep timer, start at power on, updates, System & storage, About).
Start at power on (Allium): Settings > System & updates > Start at power on > pocket-ui mini starts it at power on and
after every game; Allium there puts Allium's own launcher back. Allium's list comes up instead when it fails to start
twice, when MENU is held while it starts, or when the card has a file pocket-mini-off.txt in its top folder.
With it, Allium's own menus take the pocket-ui theme of Settings > Look & sound > Colours (Cocoa, Olive, Famicom,
Light, Rose, Berry, Lagoon, Honey or Firefly: theme/ in this folder, copied to Themes/) and follow when the colours change; back on Allium, your earlier
theme returns.
Set Start at power on back to Allium before you delete this folder.
Box art: your own pictures in Imgs/ always show; with Wi-Fi on, games without one get a cover from the libretro
collection (Settings > Games & player > Box art). To see pocket-ui's covers instead of the pictures in Imgs/, switch on
Settings > Games & player > pocket-ui covers only. Spines: pictures in Roms/<SYSTEM>/spines/ (same name as the game);
with Wi-Fi on, ScreenScraper brings real spines and missing covers (Settings > Games & player > ScreenScraper). Your
ScreenScraper account is optional: {"user": "...", "password": "..."} in .pocket-mini/screenscraper.json.
Wi-Fi (Mini Flip and Mini Plus): Settings > Connections > Wi-Fi shows saved networks and recent results.
If you're connected, press Y to scan for nearby networks. Otherwise, Wi-Fi scans automatically when it's on.
Use the on-screen keyboard to join new or hidden networks. Press SELECT to show or hide your password.
The network you choose gets first priority. Wait for Connected while the handheld gets an IP address.
On Allium, you can also turn SSH, Web file browser and FTP on or off under Connections.
Built-in player: Settings > Games & player > Built-in player plays games inside pocket-ui mini with the RetroArch cores
on your card. MENU opens its pause menu (save and load states, picture, look, fast forward, brightness, back to the
shelf), MENU + L2 rewinds, and MENU + R2 fast forwards. The built-in player is on by default for new installs; existing
settings files from earlier versions keep their previous choice.
On Game Boy, Game Boy Color and Game Boy Advance, press MENU and select Look. Press Left or Right to preview
Pixel Transparency, then B to resume. The player remembers the look for each system.
It keeps its own saves and slots under .pocket-mini/games-v2/ for each game, core library and profile.
If mini finds a shared save for this game, core and profile before your first private save, it asks what to do.
A copies the save and its clock file, if present, into mini and starts the game. Your original stays unchanged.
The two copies progress separately. X plays with the system launcher using its own save. B cancels.
Choose X to check your old slots. Mini never imports shared slots or loads scenes from earlier versions.
If you only have states, an old scene or a save from another core that mini cannot safely copy, Y starts fresh in mini's
own private save folder (asked once) and leaves the originals on the card untouched.
When several cores share a save folder, mini only offers a copy if it can match the launcher core to yours.
If a game cannot start, mini shows why right on screen with what Game check found missing and offers the system launcher
when that can still start the game.
If you set POCKET_MINI_DATA, use a folder on this SD card. To move from an external folder, exit mini first.
Copy its contents into a new folder such as /mnt/SDCARD/Data/mini and keep the original as a backup.
In config.sh, set export POCKET_MINI_DATA=/mnt/SDCARD/Data/mini and restart mini.
Continue: Up and Down on Home's Continue step through your last three played games with each game's preview picture and
"Where was I?" note. Press A to play or X to open the scene cards. Left and Right move between games. Press B to cancel.
In pause, SELECT opens the other games. A saves the current game before starting the next one. Only one game runs at a time.
Last scene means the private state and battery files match. Save file starts from the game's
battery save. Start makes no promise of a saved position. Mini checks the whole game and core before loading a scene.
Disc lists and games over 64 MiB use battery saves only. Restore is unavailable for them. Older private scenes without battery checks stay on the card.
Y in a text guide pins the passage at the top. Press Y in pause to read it, then Y to close.
Only verified slots can be replaced. Press A again to confirm. If leaving fails, press A to
retry or B to stay. X leaves without retrying and may lose progress. After a core stops, you
can choose Launch with system. After waking from sleep, press a fresh button to continue.
Just Play: the book with the die on Home, or SELECT on Home, picks a game for you. Right picks another. It picks
games with the Playing now sticker first, then favourites you have not started, then open games, completed ones
last, and says why in a short line. It stays inside the shelf filter you chose. Settings > Games & player > Just
Play picks > Pure chance picks from every game the same.
Saves & check: Down on a game's card. It shows the battery save, the clock file (RTC) and every copy beside them with
where it came from. Export a copy writes the save, the clock file and a manifest with sizes and checksums to
Save Exports/<system>/<game>/<date time>/ on the card, outside Roms and Saves. Copy that folder to your computer to
keep it safe from a lost card. Restore a copy brings back one of these copies after a second A. The save you have
now is exported first, so you can always go back. Restore works only for copies this app made for the same game file
and core, waits while RomM works, and never touches save states or RetroArch's own resume point. If the handheld
stops in the middle, the restore is finished or undone at the next start, before any game.
Game check: on the same page. It names the cause of the game's last failed start and checks the game file, its
core, the BIOS files in BIOS/ (size and, for well known files, checksum) and the discs and tracks a .cue or .m3u
lists. It only reads. A missing PS1 BIOS is only a note: most games start with the core's own.
Case backs: games whose save the case reads show small icons with numbers on the back, like badges, hearts,
percent or team size, above the line about the save.
Consoles: new pixel art for the consoles, and more colours on the console page (X on a system's book): GBA Arctic
White, GBA SP Flame Red and Cobalt Blue, GBC Teal.
Worn cases: cardboard boxes (GB, GBC, GBA, NES, SNES) you played 15 hours or more get softly rubbed corners and
edges, a little more from 50 hours. Sealed games and plastic cases stay as they are.
RomM: with Wi-Fi on, {"server": "http://...", "token": "..."} (or "user" and "password") in .pocket-mini/romm.json
syncs private battery saves without a separate clock file and lists its games for this card in Settings > Games & player > RomM. A
save is copied to <save>.romm-local.bak before it is ever replaced.
Log: .pocket-mini/log/ on the card. Device settings: copy config-example.sh in this folder to config.sh and change it
there; a new version unzipped on top keeps your config.sh, your settings and everything in .pocket-mini/.
