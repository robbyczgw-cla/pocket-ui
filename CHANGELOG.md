# Changelog

This log covers all notable changes and follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versions follow [Semantic Versioning](https://semver.org/). Before 1.0, a minor release may change anything.

## [Unreleased]

## [1.1.0] - 2027-01-02

### Highlights

- **Night Express theme.** Choose **Night Express** under **Settings → Look → Theme** for a mountain-train window seat where the carriage windows and brass lamp glow in Dark (the lamp goes out in Light), with a Shelf blind, suitcase and working station clock where space allows.
- **Pocket Media.** Play your own films (CRT look on **Y**) and music (read-only): built into **pocket-ui for Android** (**Settings → System → Pocket Media**) and a signed add-on (**Settings → System → Add-ons**) on **pocket-ui OS (ROCKNIX)**, **BaseOS H700** and TrimUI handhelds on pocket-ui's card (**Brick**; **Brick Pro** and **Smart Pro**, experimental).
- **Lens exclusions and browser smart shelves.** Press **X** on a filter value in **Lens** to exclude it, press **X** on the filters to save a smart shelf, or create and edit smart shelves from your phone or PC under **Web companion → Shelves**.
- **Bigger covers on 4:3 screens.** Box art gets more room in **Cabinet**, **Split** and **Easy** on 640x480, 960x720 and 1024x768 screens, **Shelf** keeps full-size covers with **Large** text on 640x480, and **Split** enlarges covers on 1280x720 too.

### New features

- **Six more GBA Living Box Backs.** Check offline in-game save progress on the back of *Wario Land 4* (USA, Europe) and the US versions of *Sonic Advance*, *Sonic Advance 2*, *Kingdom Hearts: Chain of Memories*, *Castlevania: Circle of the Moon* and *Pokémon Pinball: Ruby & Sapphire*.
- **Firefly kerosene lantern.** In **Firefly**, a kerosene lantern lights the **Cabinet** and the lower screen's desk in Dark and goes out in Light.
- **Pocket Media formats.** On Linux, the new add-on plays H.264 up to 1080p, H.265 (HEVC, 4:2:0) up to 720p (1080p on select Snapdragon models; 720p H.264 stays safest on slower handhelds) and MP3, FLAC, OGG, Opus and M4A music, explaining common format or size limits.
- **TrimUI Pocket Media note.** On TrimUI handhelds running pocket-ui's own card (**Brick**, plus **Brick Pro** and **Smart Pro**, experimental), **Pocket Media** can run without one Linux security filter used elsewhere, so only play trusted files there.
- **Play on after waking up in Pocket Media.** Press **X** in Pocket Media's list on Linux or Android to enable **Play on after waking up** (off by default); playing films and music resume shortly after waking if sound stays on the same output (stays quiet after a manual pause, if headphones disconnect or change, or on PaperPlaneOS over Bluetooth).
- **PlayStation sticks and rumble on Android.** In pocket-ui's built-in player on Android, PS1 games now start with a DualShock controller for sticks and rumble in supported games (controller or device motor); if they stay off after **Continue** (old states or SwanStation), save in-game, pick **Options → Restart game** and load that save.
- **Restart game and Linux speed buttons.** **Pause menu → Options → Restart game** restarts a game cleanly on Linux and Android (including Hardcore; not in Kids mode), and Linux adds per-console or per-game **Fast-forward button**, **Fast-forward mode** and **Rewind button** under **Pause menu → Options → Speed, rumble, fan** (or **Speed & rumble**).
- **Saturn, SNES and Mega Drive cheats.** **pocket-ui for Android** gains Saturn **Cheats** (**YabaSanshiro**), Saturn cheats apply in full from launch on Linux and Android, most SNES cheats on **bsnes** work again, and long Mega Drive codes on **PicoDrive** no longer risk a crash.
- **Spines, Shelf space, Crate and Lens.** **Real spines** fetches console logos for **Shelf**, **Shelf space** adds **Mix of favourites & recent**, **Crate** adds **L1/R1** console jumps and **Put on shelf**, new setups with games get a **Lens** row on Home (not in **Easy** or **Kids mode**), and empty Lens filters move to the bottom.
- **RomM browser pairing and save conflicts.** Pair under **Web companion → More → Accounts → RomM** (one-time codes on RomM 4.8 and 4.9 are read-only; save sync needs RomM 5.0+ by QR code), and unresolved save conflicts show **Two different saves** on the game's card and pause sync for that game.
- **Faster Pixel Transparency on a TV.** In software-rendered games, **Pixel Transparency** uses less GPU power at 2x and above with **Sharp**, and **BaseOS H700** on a TV under **Auto** keeps full GPU speed for **Pixel Transparency** and saved **Trinitron** looks (**Battery** stays first).
- **Game check and Time.** **Settings → Games → Game check** names missing emulators instead of counting them as ready, and **Time** moves to **Settings → System → Advanced → Time** on pocket-ui OS, BaseOS H700 and TrimUI (not Android or dArkOS).

### Fixes & polish

- **Emulator updates.** The built-in PSP player moves to **PPSSPP 2.0.2** (keeping custom fonts, shaders and cheats), and **armGBA** becomes **arqGBA 2.6.1** with settings carried over.
- Fixed: **pocket-ui for Android** starts and finds games on **Android 8, 9 and 10**, and granting **All files access** on a fresh install or in split screen loads your games instead of leaving the shelf empty.
- Fixed: On Android, missing-cover checks run in the background, you can pick the `bios` folder directly, more Sega CD BIOS names are recognised and **B** stops a running save import.
- Fixed: On Anbernic H700 handhelds, in-game saves, **Continue** and **Web companion** uploads work on exFAT cards again.
- Fixed: Concurrent save changes keep both copies, failed saves ask before closing, FAT/exFAT power cuts recover a complete copy when available, and **Backup & reset** on Linux (not Android) stays reversible and keeps saves written during a restore or reset.
- Fixed: **Cabinet** prepares the first shelf across multiple CPU cores, buttons respond right away after boot, and **Cabinet**'s TV and **Pocket TV** no longer freeze occasionally or flash the previous console's game.
- Fixed: On Linux handhelds, **Desk charge mode** now appears and stays on while plugged in (including with a full battery) instead of letting the screen turn off first, and returns to the shelf when unplugged.
- Fixed: Seeking in **Pocket Media** keeps your spot, waking no longer freezes playback, films on TrimUI keep playing at 0% volume, stalled video processes no longer freeze pocket-ui, and **Add-ons** keeps **B** and your row after update checks.
- Fixed: Saturn cheat codes the emulator cannot run whole are skipped and counted instead of half applied, and starting a game at 0% speaker volume on TrimUI Brick and Smart Pro (experimental) no longer pauses for two seconds.
- Fixed: On Linux handhelds with Syncthing (not Android or dArkOS), **Syncthing** locks its page until a share change applies and pauses during save restores.
- Fixed: **Large** text keeps whole lines on 640x480 and 720x720, save slots show their numbers on 1920x1080, **Lens** messages stay at the bottom, and small label glitches on first start, 3D boxes, **Updates**, **Tailscale**, **RomM** and **RetroAchievements** are cleaned up.
- **First start, browsing and reports.** First-start setup goes straight to the shelf after **How cozy should it be?**, updating to 1.1.0 shows short skippable cards of what's new, **Cabinet** Up/Down moves straight from recents to consoles, **Favourites first** adds a gap, and reports add data file system info (plus Android 11+ recent freeze details).
- Removed **Analog (CPAD) patch for the sticks** from **DSperate** (off by default, 75 games; unlicensed codes); the left stick still acts as the D-pad.

**Thank you** to **Kage影 Oni鬼** (Crate jumps, favourites mix and gap, Lens ordering), **kubrick89** (PPSSPP *WipEout Pure*, Restart game, Pocket Media seek and H700 video feedback, Desk charge mode), **DigitalPhantom** (Android 10 and freeze reports, Linux speed hotkeys, Pocket Media H.265 and lid-close, Android PS1 DualShock), **thaBadfish** (Restart game, HDMI Pixel Transparency), **Empty** (Android Saturn cheats and cheat fixes), **Marxally** (H700 exFAT uploads), **ForgedB** (4:3 cover sizing), **hadesscion** on Reddit (Cabinet first launch) and **JamesWMW** on Reddit (console spine logos).

## [1.1.0-beta.2] - 2027-01-01

### Highlights

- **More films in Pocket Media.** Update Pocket Media under **Settings → System → Add-ons → Check for updates**, then choose **Update to 1.1.1** to play H.265 (HEVC, 4:2:0) up to 720p (1080p on Snapdragon handhelds) and smoother 1080p H.264. 720p H.264 is still the safest pick on larger screens or slower handhelds, where 1080p and H.265 can stutter occasionally.
- **Android: empty shelf and Android 8 to 10 fixed.** Granting **All files access** on a fresh install no longer leaves the shelf stuck on "No games yet", and updating fixes shelves already stuck there. pocket-ui also starts and finds your games on **Android 8, 9 and 10** (verified in Android 8.0 and 10 emulators).
- **Saturn, SNES and Mega Drive cheats.** **pocket-ui for Android** adds **Cheats** for Saturn (**YabaSanshiro**), and Saturn cheats now take effect in full from the start of the game on Linux and Android. Most SNES cheats on **bsnes** (Android, and Mode 7 HD) work again, and long Mega Drive codes on **PicoDrive** no longer risk a crash.
- **Faster Pixel Transparency on a TV.** In games that use software rendering, **Pixel Transparency** uses less graphics power at 2x and above with **Sharp** (the default for this effect on Anbernic H700 and RK3326). On **BaseOS H700** on a TV under **Auto**, the graphics chip also stays at full speed for **Pixel Transparency** and saved **Trinitron** looks (**Battery** stays first).

**Before you try the beta**, make an in-game save and back up your saves. On Android, install the update over your existing app. Uninstalling first deletes private app data. Older save states may still need the emulator version that made them.

### New features

- **Restart game.** **Pause menu → Options → Restart game** resets a game from the start (keeping your in-game save and cartridge clock) in pocket-ui's player on Linux and Android, including Hardcore (not in Kids Mode). Press **A**, wait for the question, then press **A** again to confirm.
- **Fast-forward and rewind buttons on Linux.** Under **Pause menu → Options → Speed, rumble, fan** (or **Speed & rumble**), bind **Fast-forward button** (`R2`, `L2`, `L3`, `R3`, `Select + R2`, `HOME + R2`), **Fast-forward mode** (**Toggle** or **Hold**) and **Rewind button** per console or game. Turn on **Rewind** before using your rewind button.
- **Pocket Media error messages.** Unplayable files now say why (AV1, DTS, too large, H.265 needing the newer add-on, or damaged).
- **Game check names missing emulators.** **Settings → Games → Game check** no longer counts games without an emulator as ready and names what is missing.

- **Pocket Media on pocket-ui OS (ROCKNIX).** Install under **Settings → System → Add-ons** for films in `Roms/Videos` and music in `Roms/Music`.

- **Pocket Media on TrimUI.** On TrimUI cards (Brick, Brick Pro and Smart Pro), install under **Settings → System → Add-ons** for `Roms/Videos` and `Roms/Music`. On these handhelds, Pocket Media can run without a security filter used on other systems, so only play films and music from sources you trust.

### Fixes & polish

- Fixed: Buttons respond as soon as the shelf appears instead of pausing for up to a second on slower cards.
- Fixed: On Android, granting file access while pocket-ui stays on screen (split screen or after **Later**) closes the prompt and loads your games.
- Fixed: Seeking in **Pocket Media** keeps the bar where you jumped instead of snapping back, and skips while paused count from the last jump.
- Fixed: Sleeping or closing the lid during **Pocket Media** playback or pause sleeps cleanly without locking up on wake.
- Fixed: A stalled video process in **Pocket Media** no longer freezes pocket-ui, and **Add-ons** keeps **B** in the hint bar and holds your selection after update checks.
- Fixed: Saturn cheat codes the emulator cannot run whole are skipped and counted instead of half applied.
- Fixed: Starting a game at 0% speaker volume on TrimUI Brick and Smart Pro no longer pauses for two seconds.
- Fixed: After a power cut during a save, pocket-ui recovers a complete copy when one is available on FAT or exFAT.
- Fixed: **Cabinet**'s TV and **Pocket TV** no longer freeze occasionally when the handheld is busy.
- Fixed: **Syncthing** locks its page until a share change applies and pauses during save restores.
- Fixed: Small display fixes ("1 game" and "1 system" on first start, "…" on clipped 3D box text, cleaner labels on **Updates**, **Tailscale**, **RomM** and **RetroAchievements**, and **Tailscale** no longer saying missing while checking).
- Removed **Analog (CPAD) patch for the sticks** from **DSperate** (off by default, 75 games; unlicenced codes). The left stick still acts as the D-pad.

### Thanks to testers

- **thaBadfish** for suggesting an easier-to-find game restart and reporting **Pixel Transparency** slowdowns on a TV over HDMI.
- **DigitalPhantom** for the Android 10 crash report, single-button fast-forward and rewind on Linux, and the H.265 and lid-close reports in **Pocket Media**.
- **kubrick89** for suggesting **Restart game**, catching the **Pocket Media** seek jump-back and pointing out what the H700 can handle for video.
- **Empty** for asking about Saturn cheats on Android, leading to Saturn cheats on Android and the Saturn, SNES and Mega Drive fixes.

## [1.1.0-beta.1] - 2026-12-30

This is a test version. Save in-game and back up your saves before you try it. Save states made with an older emulator version may not load.

### Highlights

- **Pocket Media.** Watch your own films, pick up an episode where you left off and play your music. In **pocket-ui for Android** it is built in: turn it on under **Settings › System › Pocket Media** and choose a folder for videos and one for music. On **BaseOS H700**, install it under **Settings › System › Add-ons**. Pocket Media only reads your files and never changes them.
- **Lens can leave games out.** Press **X** on a value to exclude it, for example every sports game. Press **X** on the filters to save the search as a smart shelf. In a paired browser, the **Web companion** can make and change smart shelves too.
- **Larger box art on 4:3 screens.** Covers are bigger in **Cabinet**, **Split** and **Easy** on 640x480, 960x720 and 1024x768 screens. **Shelf** no longer shrinks them with **Large** text on 640x480, and wide covers are a little larger in **Split**'s game info. **Split** also shows larger covers on 1280x720.
- **Six more Living Box Backs.** *Wario Land 4* (USA, Europe) and the US versions of *Sonic Advance*, *Sonic Advance 2*, *Kingdom Hearts: Chain of Memories*, *Castlevania: Circle of the Moon* and *Pokémon Pinball: Ruby & Sapphire* show your progress from your in-game save.

### New features

- **Shelf space** can fill the shelf with a mix of favourites and recent games. In the Crate, **L1** and **R1** go from console to console. **Put on shelf** on a game's card brings a game back from the Crate.
- **RomM saves.** On an unresolved save conflict, the game's card says **Two different saves**. Look at both and choose the one to keep playing. That game doesn't sync until you do.
- **Console logos.** With **Real spines** on, ScreenScraper also fetches your consoles' logos for the spines in **Shelf**.

### Fixes & polish

- **PSP and Game Boy Advance.** The built-in PSP player moves to PPSSPP 2.0.2 and armGBA becomes arqGBA 2.6.1. Your own PSP fonts, shaders and cheat files stay.
- **Saves on exFAT cards.** On H700 handhelds, in-game saves, **Continue** and uploads through the Web companion work on exFAT cards again.
- **Save conflicts.** If another save of a game arrives while you play, pocket-ui keeps both. If your progress can't be saved, the game stays open and asks before it closes.
- **Backup & reset.** Anything saved while a restore or a reset runs is kept, and you can undo both.
- **Android.** You can pick the `bios` folder itself, more Sega CD BIOS file names are recognised, and **B** stops a running save import. A slow memory card no longer holds up the shelf while pocket-ui looks for missing covers. On Android 11 and newer, problem reports can include details about recent freezes.
- **Favourites first.** A gap separates your favourites from the other games in **Shelf** and **Cabinet**.
- **Faster first shelf.** **Cabinet** uses more than one processor core to prepare the first shelf, so it shows up sooner after a cold start.
- **A shorter first start.** After **How cozy should it be?** you are on your shelf. **Settings › Help & tools › Shortcuts** still lists every button.
- **Consoles first in Cabinet.** Up and Down go from your recent games straight to your consoles. Without the Curator row, Play history, Mystery Box and Rediscover stand below the last console. The first tips on the hint bar name Up and Down too.
- **Just Play says what it does.** Its line now reads "Picks a game for you and starts it."
- **Large text on small screens.** Game details, the save card, **Split**, **Cabinet** and **How you like to play** keep whole lines and one size on 640x480 and 720x720. The Lens shows **Save shelf** and **Clear** there.
- **Save slots show their numbers on 1920x1080.**
- **Messages in the Lens stand at the bottom,** clear of the page's name and the clock.
- **Cabinet's TV** no longer shows the last console's game for a moment when you move to another console.

## [1.0.2] - 2026-12-26

### Highlights

- **Cold starts.** The shelf appears fully lit from the first frame. Background work starts after the shelf appears, and checking for uploads no longer holds up the first few frames for up to a second.
- **Large collections.** The Crate draws only the spines in view. This fixes an Android crash with thousands of games and speeds up picking and swapping cases.
- **BaseOS H700 audio.** The speaker can power down after two quiet seconds, cutting down on crackle. This also helps on TrimUI Brick. USB-C audio adapters on BaseOS work without a volume button press, and PortMaster games play sound over Bluetooth, HDMI and USB-C again.
- **Console folders on BaseOS H700.** At startup, BaseOS creates missing console folders under `Roms` on TF1 for a single card or on TF2 for a separate games card.
- **ScreenScraper disc labels.** Multi-disc games use the label for each disc number. Playlists use Disc 1. Older scans get one more lookup per file for missing labels. Existing artwork, manuals, maps and game details stay in place.

### New features

- **Lens.** Hold **Y** for half a second to clear all filters. A tap still clears only the highlighted category.
- **Quick quit on Linux.** **HOME + START** on one controller works like **Quit** in the pause menu. It’s **Off** by default and unavailable in **Kids mode**. In pocket-core, open **Options → Shortcuts → Quick quit** while paused. For supported RetroArch games, set **Game options → Speed & shortcuts → Shortcut: Quick quit** on the game’s card.

### Fixes & polish

- **Setup.** Left and right on the D-pad change the preview one step per press, even when it takes a moment to load.
- **Shelf props.** Empty `shelf-props` folders no longer trigger a redraw at startup. Replacing a picture updates the shelf as soon as it loads.
- **Pocket Sync.** When RomM save sync is on, Pocket Sync waits for the current game list and keeps excluding RomM saves even if a console is missing from a refresh.
- **TrimUI Brick and Brick Pro.** Fixed blank pause previews and black screens with **Old TV**, **Bloom** and the **Ambient** frame in 3D games. Holding the power button gives a game extra time to finish saving.
- **Sleep and audio.** Fixed cases where BaseOS missed the saved volume or a wireless connection after sleep, and where BaseOS or TrimUI Brick missed a connected Bluetooth audio device.
- **N64 and PSP.** *F-Zero X* runs at 320×240 again on H700 handhelds. Ten PSP profiles, including *WipEout Pure* and *Tekken 6*, no longer force frame skipping.
- **Dreamcast on Android.** Flycast applies the recommended settings for the handheld and game. Saved preferences still come first.
- **File locks.** Starting another program no longer leaves files locked longer than needed during saves, game launches or audio recovery.
- **Menu hints.** Text keeps its translation and device names when it wraps or gets shortened, including in Pocket Sync.

**Thank you** to **Kage影 Oni鬼** for the Android Crate report and the Lens shortcut idea, **thaBadfish** for reporting the speaker crackle and missing ScreenScraper labels, **ForgedB** for Quick quit, the setup D-pad report and startup feedback, **kubrick89** for the PortMaster audio report and **hadesscion** on Reddit for spotting the missing folders on a single card.

## [1.0.1] - 2026-12-25

### Highlights

- **Web Companion accounts** · In your paired browser, open **More → Accounts** to sign in to RetroAchievements and optional ScreenScraper (if ScreenScraper is **Off**, it stays off). Credentials stay locally in `0600` files, and Web Companion never sends passwords back to the browser or into logs or diagnostics.
- **Take Player 1 to the couch (BaseOS H700)** · Connect an Anbernic H700 running BaseOS over HDMI and **TV dock mode** switches in automatically with your Bluetooth or USB controller as Player 1, larger text, TV layout, safe area and TV sleep settings. BaseOS handles HDMI audio. Unplug to restore handheld settings.
- **Read the box, then check your progress** · A scanned ScreenScraper back cover now fills the back of the **3D Box** without a title bar covering the artwork. Press **L2** (or tap the hint) to switch between the scan and your **Living Box Back** save card. Games without a scan show the card automatically.
- **Any mounted drive and full touch on Android** · **Artwork storage**, ROM scans and **Save backup** now offer any microSD card or USB drive Android has mounted. Touch works throughout setup, **Updates**, **Import existing library**, **Artwork storage**, **Pockets** and the on-screen keyboards.

### New features

- **Two new shortcuts on TrimUI Brick and Brick Pro** · Choose from 16 actions for **F1** and **F2** under **Settings → Controls → Lights & buttons**. Pick **Brightness** to cycle through five levels or **Settings** to jump straight to the settings menu from the shelf.
- **Change a core option and keep playing** · On Linux, when a core option change needs a restart, pocket-ui saves your spot, restarts the core and puts you right back in the game. If save states are off or unavailable, the change takes effect the next time you launch the game.
- **Built-in support for BaseOS system updates** · On Anbernic H700 handhelds booting from TF1, **Settings → System → Updates** can install signed system updates when available for your model over Wi-Fi or from an offline `.bosupd` file in `Roms/pocket-ui/updates/`. Install any pocket-ui update first.

### Fixes & polish

- **BaseOS H700 audio** · Muting or turning the volume down to 0% keeps the audio clock running so games do not stall.
- **TrimUI Brick mute switch** · When the FN switch is assigned to something other than **Mute**, restarting your Brick no longer unmutes it.
- **PS1 disc art** · ScreenScraper now finds disc art for multi-disc `.m3u` playlists even when each disc lives in its own folder.
- **Save states on ROCKNIX** · Save state hotkeys work again in standalone Dolphin and ARMSX2 after you leave the pause menu.
- **Second cards on BaseOS** · A `System/` folder alone no longer makes BaseOS mistake a regular games card in TF2 for a system card.
- **Copying games** · **Add games** and **Copy your game files** only suggest **File sharing** on cards that support it. On BaseOS and TrimUI, use **From your phone** over Wi-Fi or copy games directly to the card.
- **Bluetooth on BaseOS** · Disconnecting a controller successfully no longer triggers an error. Sony controllers appear as **DualShock 4** or **DualSense** unless you have given them a custom name.
- **Web Companion themes** · Theme previews show all three colour swatches again after fixing the browser Content Security Policy rule that blocked them.
- **Fresh library scans** · **Restart pocket-ui** now scans every game folder again so newly copied games show up on the shelf.

**Thank you** to kubrick89 for the browser sign-in idea, DigitalPhantom for catching the TV Player 1 mix-up, slutman for the Android storage and touch reports, thaBadfish for the PS1 disc art, Bluetooth and TF2 reports, thebrain2u for spotting the File sharing instructions and `_P_T_S_D_` on r/trimui for the Brick Pro shortcuts and restart feedback.

## [1.0.0] - 2026-12-23

### Highlights

- **Living Box Backs for 70+ games** · Turn a box around (**SELECT** in Game details, **L1**/**R1**, **Y** for Full back) to read your party, progress and play time straight from your in-game save completely offline.
- **16 new Living Box Backs classics** · Adds 9 PS1 memory card classics (*Final Fantasy VII*, *VIII*, *IX*, *Tactics*, *Crash Bandicoot 2*, *Spyro*, *Metal Gear Solid*, *Symphony of the Night*, *Resident Evil 2*) plus 7 cartridge classics including *Sonic 3 & Knuckles*, *The Legend of Zelda* (NES), *Aria of Sorrow*, *Yoshi's Island* and *Advance Wars*.
- **PlayStation 1 clear jewel cases** · PS1 games sit in clear acrylic jewel cases with a smoked-acrylic ribbed hinge on the left, covers up to 19% larger and no double black bar on NTSC ScreenScraper art.
- **Arcade Cabinet view** · Arcade shelves (`arcade`, `fbneo`, `mame`, `cps1-3`, plus `naomi`, `atomiswave`, `model2`, `model3` and `daphne` on Linux) now appear on a retro bartop Arcade Cabinet in Cabinet view.
- **CRT Phosphor & Pixel Transparency (designed for 60 fps)** · Pick **CRT Phosphor** or **Pixel Transparency** under **Pause menu → Options → Picture → Look** (set strength to **Subtle**, **Authentic** or **Strong** on the separate **Pixel Transparency** row; **MENU → Look** in pocket-ui mini 1.0).
- **Custom JSON themes & community PNG bezels** · Upload custom colour themes (`themes/<slug>/theme.json`, optional wood/wallpaper PNGs, automatic contrast check) and transparent PNG bezels (`frames/`) via **Web companion → Themes & bezels** on Linux, TrimUI Brick and Android.
- **Dual-Screen Live Map & Strategy Guide Reader** · Set **Settings → Screen & sound → While playing → Manual & notes** (or Console desk tabs) on dual-screen Linux and Android handhelds for multi-map sets, guides, chapter jumps, touch zoom, Screen off and bookmarks.
- **Auto-Dock TV mode** · Under **Settings → Screen & sound → TV dock mode** (supported outputs), plugging in applies couch text, TV layout, optional frame and safe area, external Player 1 when connected, and detected HDMI audio (ROCKNIX H700 stays on the handheld). Unplugging restores your settings.
- **Pocket TV idle showcase** · Enable **Settings → Look → Cozy extras → Pocket TV** to turn an idle shelf into a muted CRT showcase (live classic demos on Linux and TrimUI Brick; CRT artwork on Android and heavier consoles) with battery and auto-sleep guards.
- **Library import & BaseOS card move** · On BaseOS H700, put an old ROCKNIX system card in Slot 2 (read-only) and use **Move from another card**, then **Import existing library** for favourites and play history. Regular TF2 games cards stay writable for saves; Android imports from granted folders. Back up first.
- **Migration bundle & Android Save backup** · On ROCKNIX, BaseOS H700 and TrimUI Brick, export and restore a **Migration bundle** ZIP in **Web companion → Saves** (saves, favourites, history, supported settings; copy games separately). Existing saves that would be replaced are backed up first. Android uses **Save backup**.

### New features

- **BaseOS H700 Edition (New in 1.0)** · Covers 12 Anbernic H700 models with 11 images (RG35XX 2024 and Plus share one), booting from power on to the shelf in about 5 seconds (timed on our RG35XX SP) with Deep Sleep, HDMI, TF2 support and a spare microSD setup.
- **BaseOS H700 power, display & extras** · Hybrid CPU Governor keeps light games cool (one tester measured ~7%/h in a GBA game) and raises the CPU speed for demanding games, plus panel refresh matching, 44 cores, PortMaster, PICO-8 Splore and Wi-Fi or offline SD updates (USB-C audio still in testing).
- **Arcade and Neo Geo folders on Android** · Games in `arcade`, `mame`, `fbneo`, `neogeo`, `cps1`, `cps2` and `cps3` open in the installed RetroArch app with its matching MAME or FinalBurn Neo core; `Roms/fbneo`, `Roms/arcade`, `famicom` and `superfamicom` are supported too.
- **Mystery Box 5-minute discovery mode** · Under **Curator → Mystery Box** (or **Y** on **Just Play**), try an unplayed game for 5 minutes with a gentle reminder and **Favourite** / **Keep playing** / **Next Mystery Box** exit sheet (hidden in Kids Mode).
- **Per-game performance profiles** · Tuned defaults for Dreamcast (Flycast), N64 and PSP on Linux, TrimUI and Android, plus PS2 (ARMSX2 on Linux), with **Tuned for this game** notes and **Reset to recommended**. Your own choices always win.
- **Ambient LEDs & Desk charge candlelight (Linux and TrimUI)** · Under **Settings → Controls → LEDs** (or **Lights & buttons** on Brick), set **Cover & console** for cover-matched lights. Enable **Desk charge mode** and LEDs, then set **Desk charge light** to **Candlelight** (the FN switch overrides it).
- **pocket-ui mini 1.0 & open-source export** · Adds Pixel Transparency presets (**Subtle**, **Authentic**, **Strong**) and horizontal Home shelf scrolling for 15+ systems on the Miyoo Mini family, with the full `mini/` source tree in the public repo.
- **44 SD card images including RG Vita Pro pre-alpha** · Permanently added `rg35xx-h-ddr3`, `rg35xx-h-r6` and `rg35xx-h-r6-ddr3` for Anbernic H700. RG Vita Pro is a pre-alpha test build (use a spare microSD at your own risk, no warranty).

### Pre-alpha and experimental builds

- **TrimUI Smart Pro S (TG5050, pre-alpha)** · Early TG5050 / Allwinner A523 profile with DRM/GBM scan-out and framebuffer fallback, PWM fan curve, Mali-G57 defaults, audio and LEDs. Pre-alpha test build: use at your own risk, no warranty, spare microSD card only.
- **TrimUI Brick Pro (experimental)** · Enabled the physical side FN switch and default Direct-3D scanout on TrimUI Brick Pro while keeping Smart Pro cleanly separated.

### Changed

- **Game details clarity** · Renamed the **Info** rows to clearer **Overview** and **Full details** labels, and surfaced **Hide** and **Delete** right on the **Cozy extras** tile preview (**Delete** remains hidden on Android).
- **Android first-start storage setup order** · First-start setup and **Add games** now offer **Allow all files access** before **Pick a folder** and safely upgrade eligible picked folders to direct file access while migrating metadata atomically.
- **Cabinet look default** · Fresh setups now default to the **Cabinet** look.
- **Existing game lists label** · The game list importer is now called **Existing game lists** under **Settings → System → Advanced** alongside **Import existing library**.

### Fixes & polish

- **Safer save backups and moves** · Backups and the Migration bundle now keep every PSP save folder intact and preserve settings and pictures for titles like *Donkey Kong Country* and *Monkey Island*.
- **Android Save backup protection** · Save backup now moves an earlier save into `pocket-ui/earlier-saves/` before replacing it, and restores missing saves after reinstall even if file access is granted later.
- **Android ScreenScraper lookups on picked folders & archives** · Fixed spine and art lookups on Android SAF folders and single-ROM `.zip`/`.7z` archives, improved accent and `&`/`and` matching, and queued follow-up runs when sign-in or spine toggles change.
- **Rewind does most work in the background** · Rewind now does most of its work in the background to reduce slowdowns. It turns off with a notice if a game is too demanding for your handheld.
- **Layout and controllers** · Large text fits better on 3D box backs, and hints stay clear of lists on small screens. Unplugging your TV quickly now restores the right controller order. Controller detection on Android 8 and 9 is fixed.
- **TrimUI handhelds sleep by themselves** · On battery, a TrimUI on pocket-ui's card now enters real sleep 2 minutes after the dark screen (configurable under **Sleep & power → Sleep after**), waits while charging or transferring, and retries if briefly busy.
- **Pocket TV keeps its name on TrimUI** · Settings no longer calls it "Brick TV" or "Smart Pro TV".
- **TrimUI sleep, audio, Wi-Fi and Bluetooth reliability** · Added click-free volume suspend/resume hooks, watchdog timeouts around slow Wi-Fi and suspend helpers, immediate battery LED refresh on wake, and cleaner stale-lock cleanup.
- **Bezels, Pocket TV, guides and folder matching** · Failed bezel uploads keep the previous one, Pocket TV falls back to artwork if a demo can't start, large Android guides open reliably, and Sega Pico no longer aliases to `pico-8`.
- **SELECT closes search** · **SELECT** now closes search from both keyboard and results even with typed text. With RomM set to **Show games: Downloaded**, **R2** switches to **All RomM** and back.
- **No old picture when a game starts anew** · Games without save states (such as PC-98 and ports) and fresh starts no longer flash a picture from your last session; you only see it when resuming.
- **Safer sleep and audio startup on BaseOS H700** · If sleep stalls, screen, lights, sound, Wi-Fi and Bluetooth recover automatically. Audio startup no longer stalls waiting on the audio device, sleep starts sooner with Bluetooth on, and quick power off after waking is cleaner.
- **Clearer sleep and crash reports** · Report a problem records each step into sleep, dates unexpected BaseOS shutdowns accurately, and keeps the exact 1.0 build hash readable.
- **pocket-ui mini Home shelf scrolling** · Systems beyond 14 on the Home shelf now scroll smoothly horizontally with edge arrows instead of clipping off screen.

**Thank you** to thaBadfish, kubrick89, Raznovv, ChocolateBear, suburbanidiot, controlaltnerd, Sunraku and everyone who tested games, shared logs and helped bring pocket-ui to 1.0.

## [0.12.1] - 2026-12-20

### Added

- **Sega CD and Mega-CD in the built-in player** · Play `.chd`, `.iso`, `.cue`/`.bin` and multi-disc `.m3u` games from `segacd`, `megacd` or `megacdjp` on pocket-ui OS (Genesis Plus GX), TrimUI Brick/Smart Pro, Android (PicoDrive) and dArkOS when installed, using your own 128 KiB BIOS (`bios_CD_U/E/J.bin`) in `bios`.
- **3D Box Full back reading view** · Press **SELECT** in Game details to open **3D Box**, turn with **L1** or **R1**, press **Y** for the full-width back, and press **R2** to zoom in on scanned real box backs.
- **Easy + Quick setup option (Linux)** · Press **X** during layout setup for one large game at a time, shorter animations and quick resume into your last game. Hold **B** during startup to open the shelf instead.
- **PICO-8 Splore favourites (Linux)** · With official PICO-8 installed, carts favourited in Splore appear directly on the PICO-8 shelf with their own cached artwork.
- **Expanded TrimUI Brick shortcuts and FN switch** · **Settings → Controls → Lights & buttons** now offers 14 actions for **F1** and **F2** (including Rewind, Fast-forward, Switch Look, LEDs on/off, Night light, Favourites, Search and Quick settings) and temporary **FN switch** overrides for Mute, Fast-forward, Night light, LEDs off or Nothing.
- **Experimental Nodosumi Dreamcast option on TrimUI Brick** · Flycast stays the default; select **Nodosumi** under **Game options → Runs on** with separate VMUs, save slots and Continue states (experimental; may show visual glitches after resume).
- **ARMSX2 in Android Save backup** · **Settings → System → Save backup** now also mirrors **ARMSX2 (PS2)** memory cards and save states (`memcards` and `sstates`), plus shelf space, soft-patch links, controller order and per-game emulator fallbacks.

### Changed

- **Faster startup, browsing and Android second-screen refresh** · TrimUI Brick defers Wi-Fi until the first picture appears, Linux skips unchanged game folders, Cabinet caches recent spines, compiled shaders are reused from disk, and Android refreshes second-screen save previews and trophies in the background while pipelining 3D frames.
- **Lighter sleep on Anbernic H700 handhelds** · H700 models now select `s2idle` with serialized driver suspend where available to help prevent black screens on wake (this may use more battery while asleep).
- **Separated Android licence list** · **Settings → Help & tools → Licences** separates built-in cores from optional downloads, and the GPL source bundle includes all three DSperate patches.

### Fixed

- **H700 timed auto-off in `s2idle`** · Confirmed timed auto-off alarms now fire reliably on Anbernic H700 handhelds even when both kernel clocks advance together during `s2idle` sleep.
- **Sleep cancel and safe startup guards (Linux)** · Pressing power or opening the lid while preparing to sleep cancels the pending sleep request, and pocket-ui opens the shelf once after a version change or an interrupted automatic launch.
- **Android missing Sega CD BIOS and dual-screen tap safety** · A missing Sega CD BIOS names the required files without adding play time or overwriting Continue, second-screen slot confirmations wait for the tapped card's prompt, and background save mirroring pauses while playing or updating.
- **TrimUI Brick 3D, PSP and box-turn polish** · Two graphics fixes help PSP games start on the Brick, Flycast uses threaded rendering, Auto performance scales CPU speed per system, 2D fast-forward skips frames accurately, box turns are smoother, and the setup preview fits Brick and Smart Pro screens.
- **Pause input bleed and backup completeness** · Closing the pause menu in supported Linux standalone emulators no longer passes the closing button to the game; Linux backups now include display, Night light, controller and Brick shortcut settings, and resetting settings preserves soft-patch links.
- **Menus, Large text and decorations** · Game options descriptions stay clear of the selected row with Large text, wrapped hints keep lists stable, Decorations Off hides shelf decorations in every theme, and all five ScreenScraper rows fit under the status card.
- **3D Box and notice manual shortcuts** · **X** in 3D Box falls back to **More** when no photos exist, and **SELECT** on crash, unexpected shutdown or settings reset notices opens the matching manual section.
- **Dynamic speed hotkey descriptions** · **Pause menu → Options → Speed & rumble** shows the configured Fast-forward and Rewind button or chord across all 10 languages.
- **Cover batching, RomM checks and Brick PPSSPP cleanup** · Cover downloads flush progress in batches, RomM checks pending save uploads in the background, and the Brick PPSSPP build no longer includes the xBRZ filter.

**Thank you** to kubrick89 for suggesting Splore favourites on the shelf, to thaBadfish for flagging the sleep problem on the RG35XX SP, and to everyone who tested games and sent reports.

## [0.12.0] - 2026-12-18

### Added

#### Two screens (pocket-ui for Android)

- **Console desk while playing** · On dual-screen Android handhelds, **Settings → Screen & sound → While playing → Console desk** shows your first four save slots with screenshots, two-tap **Load** and overwrite protection, plus big **Fast-forward**, **Screenshot**, **Mute**, **Pause menu** and **Screen off** buttons.
- **Console desk live tabs** · Tabs on the lower screen open **Manual**, **Map**, **Box**, **Guide** and live **Trophies** while you play.
- **Lower screen Game box** · Under **Settings → Screen & sound → Lower screen → Game box**, turn the selected game's 3D case below the shelf with your finger, double tap or jump directly to **Front**, **Spine** and **Back**.
- **Lower touch search keyboard** · Searching on a built-in lower touch panel opens large thumb keys (**123**, **Shift**, **Space**, **Clear**, **Done**) below while the upper screen keeps the full game list.

#### Display looks

- **Native Pixel Transparency** · Pick **Pause menu → Options → Picture → Look → Pixel Transparency** on handheld consoles for a reflective LCD backing (GB, GBC and GBA), subtle optical pixel drop shadows and fine paper grain, paired with GBA LCD colours across Linux, TrimUI and Android (adapted from SkyWalker541's MIT-licensed shader).

#### Shelf and game details

- **Spin the box** · Hold and turn any game's 3D box on every handheld under **Game details → Manual & media → Spin the box**. Hold the stick or D-pad to turn it all the way round or tilt it, press **L1** or **R1** to jump between **Front**, **Spine** and **Back**, press **A** to inspect the back, or drag, flick and tap on a touch screen.
- **Pick several games at once** · Open a game's card, choose **Cozy extras → Pick several games**, mark games with **A** and press **START** to add a label, toggle Favourites, set a status or hide them together.
- **Completed keepsake card** · Setting a game to **Completed** opens a framed keepsake card showing the day you finished it, play time, star rating and achievements. Reopen it any time with **Y → X Keepsake**.
- **RetroAchievements on the selected case** · The selected game case shows your RetroAchievements progress (such as **12/40**) and a gold cup once every achievement is unlocked.

#### Web companion, storage and saves

- **Web companion on Android** · **Settings → Connections → Web companion** runs on Android over your Wi-Fi or Ethernet network at port **8080** while the app is open, with one-time browser code pairing for browsing, rating, notes and uploads.
- **Android Artwork storage** · **Settings → System → Artwork storage** moves downloaded covers, game pictures and manuals to your microSD card (`pocket-ui-media/`), copying and checking every file before removing originals while saves and settings stay internal.
- **Android Save backup mirror** · **Settings → System → Save backup** mirrors saves, save states, settings and standalone emulator saves (Dolphin, DuckStation, PPSSPP, NetherSX2 and Azahar) into a visible `pocket-ui/` folder with fresh-install restore.
- **Move from another card (Linux)** · **Settings → Games → Move from another card** previews and copies games, saves, BIOS files and box art from another handheld's card or a USB drive without replacing existing files.

#### Settings, audio and handhelds

- **Night volume** · Three extra quiet volume steps (50%, 25% and 10%) below step 1 on headphones, Bluetooth, TrimUI Brick, Mini V2 and Android.
- **Headphone pause** · Mutes and pauses playback automatically the moment headphones disconnect (on by default under **Settings → Screen & sound**).
- **In-game Bluetooth (Linux)** · On pocket-ui OS and the TrimUI Brick, **Pause menu → Options → Bluetooth** connects or disconnects paired headphones and controllers without leaving the game.
- **Box art from RomM first** · **Settings → Games → RomM → Box art from RomM first** prefers covers from your own RomM server before usual sources.
- **Discord & feedback** · **Settings → Help & tools → Discord & feedback** displays a sharp QR code for the pocket-ui Discord.
- **Your handheld defaults** · Anbernic RG Rotate and Retroid Pocket Classic start NES, SNES and PC Engine in crisp 8:7, 6-button models map Mega Drive **C** and **Z** automatically, and the front centre key opens the pause menu.

### Changed

- **Game details section pages** · Each section of Game details opens as a calm full page with one row per action. **L1** and **R1** switch between sections and **B** returns with the same section still selected.
- **Shelf letter tabs** · Record-store letter dividers now appear only on large shelves with 40 or more games and can be switched off anytime under **Settings → Look → Cozy extras → Letter tabs**.
- **Pocket Sync v2** · Pocket Sync uses a safer pairing and transfer protocol. Update every handheld you sync with, as older versions cannot sync with 0.12, and pair again once when a handheld asks.
- **Anbernic H700 out of experimental** · Anbernic H700 models no longer carry the experimental label in **About** or the first-start welcome.

### Fixed

- **ROCKNIX PSP `.PMF` movie freezes** · PSP games with `.PMF` videos (such as WipEout Pure and Jeanne d'Arc) no longer freeze at the end of movies on pocket-ui OS.
- **H700 and Linux HDMI unplug audio recovery** · Unplugging HDMI now reliably restores audio to the built-in speaker instead of staying stuck on a phantom headphones profile.
- **H700 built-in speaker 5% mute floor** · On Anbernic H700 built-in speakers, pressing down from 5% mutes cleanly instead of dropping below the amplifier's noise floor.
- **Dual-screen Light-theme pause panels** · Opening the pause menu on dual-screen handhelds keeps both panels uniformly dark and legible in Light and Dark themes without a bright flash.
- **Dual-screen Update tour live previews** · The **Update tour** now syncs live previews cleanly onto the lower screen while stepping through pages.
- **3D box spin and lower-screen polish** · Turning a 3D box never settles on the blank opening edge, losing the lower display surface stops the spin cleanly instead of waking at 60 Hz, and multi-touch lifts never hijack a drag or type an unintended key.
- **Lower keyboard and bulk-hide resilience** · The upper search keyboard stays available if the lower display surface disconnects, and in-flight library scans never bring back games hidden by bulk-hide.

**Thank you** to kubrick89, Bitter-Locksmith-223, controlaltnerd, thaBadfish, SkyWalker541 and all testers for the feedback, ideas and reports that shaped 0.12.

## [0.11.2] - 2026-12-16

### Added

- **Android player speed hotkeys** · **Pause menu → Options → Speed & rumble** adds configurable **Fast-forward button** (`Menu + R2`, `R2`, `L2`, `L3`, `R3`, `Select + R2`, `Off`), **Fast-forward mode** (`Toggle` or `Hold`) and **Rewind button** (`Menu + L2`, `L2`, `L3`, `R3`, `Select + L2`, `Off`), saved per console or per game with per-key inheritance.
- **Android PSP memory stick bridge** · Built-in PPSSPP mirrors external `PSP/PLUGINS` (such as FusionFix) and `PSP/TEXTURES`, enables texture replacement when custom textures are present, and syncs `PSP/SAVEDATA` atomically per save slot with automatic conflict backups.
- **External Bluetooth pause keys** · **L1** and **R1** are now available as pause key choices for external Bluetooth controllers.
- **Test buttons keycode logging** · **Test buttons** logs unknown keycodes so new controller mappings are easy to report.

### Changed

- **RomM Continue sync wording** · Settings descriptions and notices across all nine languages clarify that only same-core pocket-ui Continue states sync.
- **README Discord links** · Prominent links to the Discord community in the README.

### Fixed

- **Off-rate H700 audio drift** · Audio rate control and per-refresh pacing now track each display's real refresh rate (fixing audio crackles on 59.52 Hz panels such as the RG35XX SP on GBC and SNES) while keeping 50 Hz PAL timing steady.
- **HDMI unplug PipeWire recovery** · Automatic bounded PipeWire service recovery restores audio if PipeWire or `pipewire-pulse` stops after disconnecting HDMI or failing ALSA open.
- **NSO SNES controller ZR mapping** · Mapped `ZR` (`b15`) out of the box for NSO SNES controllers under `hid-generic`.
- **Setup Files/BIOS and share layout** · Column widths now fit the widest label, fixing Retro 640x480 Large text fit in CJK, Vietnamese and Italian.
- **Quick settings and level polling** · Holding Home across a game exit no longer opens Quick settings by mistake, and stale background polls never overwrite a newer brightness or volume press.

**Thank you** to thaBadfish, controlaltnerd, kubrick89 and Sunraku for testing and for the reports that shaped 0.11.2.

## [0.11.1] - 2026-12-15

### Added

#### Look and feel

- **Four new themes** · **Rose**, **Berry**, **Lagoon** and **Honey** join the theme list in Barlow and Retro.
- **12-hour clock** · **Settings → Screen & sound → Clock** switches between 24-hour (13:28) and 12-hour (1:28 PM) time.
- **Shelf props** · Under **Settings → Look → Cozy extras → Shelf props**, your own PNG figures stand right on your shelves. With no pictures yet, the row tells you where to put them.

#### Second screen companion (pocket-ui for Android)

- **While playing** · On dual-screen Android handhelds, **Settings → Screen & sound → While playing** offers **Off**, **Console desk** and **Manual & notes** for the lower screen during a one-screen game.
- **Companion tiles** · **Manual** (turn pages, double tap to zoom), **Map**, **Box**, **Guide** and **Trophies**, one tap away on a warm wooden desk. **Screen off** keeps the lower panel pure black until you tap it.
- **Pause stays the same** · Opening the pause menu still brings up Continue and Save Slots.

#### Shelf and game details

- **Turn the box by touch** · The 3D box turns smoothly under your finger. Hold **X** or press **R3** on the shelf to open it right away.
- **First-start hints** · The hint bar shows what each button does on a game card. All four box actions stay visible in Large text in every language.
- **Report to your phone** · **Report a problem** can send a saved report to your phone: press **Y** (**Download on phone**) and scan the QR code.

#### Compatibility and Android

- **Game profiles** · N64 and PSP games start with settings tuned for your handheld and for known games. Your own choices always win.
- **Cheat database on Android** · **Settings → Games → Box art & downloads → Cheats** downloads the full built-in cheat database for classic systems. Your own `.cht` files stay first, and Hardcore mode stays protected.
- **External N64 apps on Android** · Play N64 games in **Gopher64**, **Joey64** or **M64Plus FZ** if you have them installed.
- **Update channel** · **Settings → System → Updates** has an **Update channel** row. **Stable** is the default.

### Changed

- **Smooth 60 fps looks on H700** · SimpleTex, LCD grid, Scanlines, Old TV, Trinitron, Bloom and Smooth run at a steady 60 fps on H700 handhelds with the same picture.
- **Sharper Retro Normal text** · Retro text in Normal size is a step larger and easier to read on 640x480 and 720x720 screens. Large and every other screen look as before.
- **Similar games** · **Echoes** is now called **Similar games**.
- **One hold-repeat everywhere** · Holding a direction repeats the same way on shelves, in Settings and in overlays.
- **Crate and Cabinet** · Both follow your **Shelf space** setting, and you return to the Crate after playing a searched game.
- **Tidy folders** · Update files, shelf props and problem reports live together in `roms/pocket-ui`. The old folders keep working.
- **Android cold start** · A game's cold start shows its own cover art on black instead of a plain placeholder box.
- **Dual-screen shelves on Android** · Handheld games no longer get a TV on the upper shelf when the handheld already stands on the lower desk.
- **PS2 Fat and Firefly** · The PS2 Fat is redrawn in classic black and Satin Silver, and Firefly's spruce trees frame the lake.
- **Pet portraits** · Companion portraits load in the background, so browsing never hitches.

### Fixed

- **Silent at zero volume on H700** · At 0 % the speaker stays fully off on the shelf and in the menus, so there is no more faint hiss or ticking while you browse. Games still start and run normally at 0 %, Nintendo 64 included. Thanks to kubrick89 for the report.
- **RomM 5.5.2 sync** · Save and Continue sync from one Pocket to the next is much more reliable. Errors are reported honestly and never shown as "Up to date".
- **RomM multi-disc games** · Each disc keeps its own Continue.
- **RomM browser states** · States made in RomM's browser player or other apps never replace your Continue. Your Pocket says "RomM has states Continue can't load." and starts from your own Continue.
- **RomM Continue switch** · **Settings → Games → RomM → Sync Continue states** turns Continue sync off. In-game saves still sync as before.
- **Clamshell lids** · Opening the lid after a long sleep wakes your handheld instead of switching it off.
- **Switch off after sleeping** · **15 min** and **30 min** are offered on every handheld.
- **H700 wake timer** · H700 handhelds wake on time again after sleep.
- **Android Home** · Pressing Home while a game opens no longer freezes the shelf.
- **Android Back** · Back skips the shelf tips instead of opening Quick settings.
- **Android second screen** · Touching the second screen stops a held key from repeating.
- **Android settings reset** · Restoring defaults keeps your migrated core options, and bug reports hide Android `saf://` storage paths.
- **Phone upload** · PICO-8 files upload cleanly and hidden dotfiles are skipped.

**Thank you** to thaBadfish, kubrick89, controlaltnerd, Righteous Savant and Pixel Echo for testing and for the reports that shaped this release.

## [0.11.0] - 2026-12-13

### Added

#### Unified pixel-art consoles & Top-30 launch animations

- **60 unified pixel-art consoles** · Shelf, console page, Cabinet TV and the dual-screen console desk share one crisp pixel-art style. pocket-ui recognizes over 70 systems in total.
- **Top-30 launch animations** · Polished keyframe launches for PlayStation 1 to 3, PSP (rear UMD flip), GameCube, Wii, Wii U, NES, Famicom, Super Nintendo (PAL, Super Famicom and US) and Nintendo 64.
- **Top-30, continued** · Game Boy, Game Boy Color, Game Boy Advance, GBA SP, Nintendo DS, 3DS, Mega Drive, Master System, Game Gear, Saturn, Dreamcast, PC Engine, Xbox and Amiga.
- **More animated launch rigs** · 3DO, Atari 2600, 5200, 7800, 800 and Jaguar, Commodore 64, ColecoVision, DOS PC, Famicom Disk System, Intellivision, Neo Geo CD and PC Engine CD.
- **Even more launch rigs** · PlayStation Vita, Pokémon mini, Sega 32X, Sega CD, SG-1000, SuperGrafx, TurboGrafx-16, Vectrex, Virtual Boy and ZX Spectrum +2.
- **Live handheld displays** · Nintendo DS, 3DS, Game Boy Advance and PSP show your selected game inside their tilted glass on the dual-screen desk, with soft contact shadows.
- **Real labels & 3DS spines** · ScreenScraper fetches real cartridge and disc labels for DS, 3DS, Mega Drive and PSP UMD games, real 3DS box spines, and serial matches for DS ROMs over 64 MB.
- **Nine new console colours** · Press **Left** or **Right** on a console page: Dreamcast Sega Sports Black, GBA SP Cobalt Blue, DS Jet Black, 3DS Aqua Blue and Cosmo Black, PSP and PS3 Ceramic White, PS2 Satin Silver and Wii U Basic White.
- **NEC PC-9801** · Its own pixel artwork and hardware console page.

#### Firefly theme, 11 unified themes & Cozy Companions

- **Firefly room theme** · A glowing lake, drifting fireflies and a warm cabin from a cherry-wood shelf in Dark mode, sunrise tones with berry-red highlights in Light mode. Barlow and Retro.
- **OLED Black & 11 unified themes** · Barlow and Retro share the same 11 themes in the same order: Cocoa, Pea, OLED Black, Indigo Cube, Grey Brick, Green X, Blue Station, 80s, 90s, 2000s and Firefly.
- **Theme stays put** · Changing Style keeps your active theme.
- **Cozy Companions** · Pick a **Cat**, **Jack Russell** or **Maltese** under **Settings → Look → Cozy extras → Companion**.
- **Companions everywhere** · Shelf poses, breathing Cabinet animations, record-player frames on the desk, Desk charge mode poses and Year in Review appearances.
- **Desk charge mode** · Under **Settings → Look → Cozy extras**: a calm bedside clock while charging, OLED-safe and refreshed once a minute, with battery, cocoa mug, candle and your companion.
- **Living shelf touches** · A subtle tilt glint and playtime patina on boxes, plus cardstock divider tabs and cloth bookmarks on larger alphabetical shelves.

#### Redesigned 5-card Game Details & RetroAchievements browser

- **5-card Game Details** · A two-column layout with **Play & options**, **Saves**, **Info**, **Manual & media** and **Cozy extras**, and the 3D game box right in the header.
- **Calm section navigation** · Backing out of a subpage returns to its section, and case-sticker animations wait until the section sheet closes.
- **Per-game Achievements browser** · Press **X** on a game and open **Info → Achievements**, even before you play. Progress bar, Mastered badge and **All / Locked / Unlocked** filters.
- **Offline achievements** · The list is cached and merges your pending unlocks.
- **Dual-screen lower trophy panel** · On Android dual-screen and RG DS Plus, **Settings → Screen & sound → Lower screen** cycles **Game info**, **Achievements** and **Off**. Games without achievements show the console desk.

#### Android built-in systems, Vulkan & dual-screen upgrades

- **Sega 32X** · PicoDrive in the built-in player, 4:3 by default with a 6-button layout.
- **PC Engine CD / TurboGrafx-CD** · Beetle PCE Fast with disc swapping in the pause menu and a `syscard3.pce` check.
- **Famicom Disk System** · Nestopia with **L1 / R1** or touch **Side / Disk** controls and a `disksys.rom` check.
- **SwanStation** · An optional built-in PlayStation core with 1x to 4x scaling. PCSX ReARMed stays the default.
- **PICO-8 & DOS** · FAKE-08 (`.p8` and `.p8.png`) and DOSBox Pure run inside the built-in player.
- **Vulkan rendering** · Hardware Vulkan on Android 8.0 and newer (API 26+) with zero-copy `AHardwareBuffer` composition and a clean OpenGL ES fallback.
- **DSperate 2x to 4x** · Up to 4x 3D scaling for DS games with Vulkan.
- **Play on top or lower screen** · Choose **Play on (Top screen / Lower screen)** for single-screen games on dual-screen Android handhelds.
- **Top-lid frames & Swap screens** · Console frames on the top lid for DS, GBA and 3DS split play, and **Swap screens** right in the pause menu.

#### Multi-disc organizer, DS microphone, Web uploads & controllers

- **Organize multi-disc games** · **Settings → Help & tools → Organize multi-disc games** groups complete disc sets into `.m3u` playlists. Existing playlists stay, disc 1 saves are copied over.
- **Nintendo DS microphone** · Hold **L3** to blow into the mic, or map **Blow into mic** to any button under **Options → Controls**. pocket-ui OS and Android.
- **Live Web companion uploads** · Keep **Web companion** open to watch upload bars and MB/s speeds.
- **Retro Bluetooth controllers** · Ready mappings for Bluetooth and USB NSO SNES and NES pads and 8BitDo M30, Lite 2, Micro and Zero 2 on pocket-ui OS.
- **Pause menu button** · Pick `HOME`, `Select + Start`, `L2`, `R2`, `L3` or `R3` per controller under **Settings → Controls → Controller setup**.

### Changed

#### Save Slots

- **Clear slots** · Empty lower-screen slots show **Save here** with their number, filled ones show a thumbnail with **Load · N**.
- **Confirm before load or overwrite** · Tapping a filled slot opens a card (**Cancel** by default, **Load**, **Overwrite**) with thumbnail and time. Stale previews are refused.
- **Slot buttons** · **L1 / R1** step slots only on the Save and Load rows.

#### Settings & controls

- **Settings → Games** · Now holds **RomM**, **Shelf space** and, on Android, **Hidden games**.
- **Settings → Playing** · Now holds **Emulators** and **Photos of big moments**.
- **Settings → Controls** · Now holds **Controller setup** and **Test buttons**.
- **Honest shortcuts** · Press **X** anywhere in Settings for **Shortcuts**. Every shortcut list and the Android Controls help card show your real buttons and remaps.
- **Predictable game card** · **X** always opens Game Details, **Y** goes to play status and star rating, **START** opens **Game options** with **Runs on** first.
- **Artwork & match** · Stays together under **Manual & media**.

#### Look & first minute

- **Retro Cocoa polish** · Warmer wood, pixel-aligned value arrows, cleaner keycaps and dark-mode focus contrast at WCAG AA across all 11 Retro themes.
- **Clearer onboarding** · Plain, short texts on Welcome, Your games and empty shelves in all ten languages.

#### Speed & memory

- **ARM64 NEON** · The Cabinet evening TV glow (`tv_glow`) blends with NEON.
- **Faster cold boot** · No second library scan after boot, and Retro title and body fonts share one parse.
- **Lighter memory** · Covers decode row by row, launch shadows and bookmark ribbons are cached, and Android save checks use an index.
- **1 GB handhelds** · Each cache keeps to 12 MiB on Anbernic H700 and TrimUI Brick.

### Fixed

#### RomM sync

- **RomM 5.5.2 save channels** · RomM 5.5+ servers sync through native save channels and atomic snapshots (`POST /api/snapshots`).
- **No duplicate channels** · Fixed channel IDs prevent duplicate `default` channels and keep snapshots in order.
- **Safe conflicts** · Hardcore protection and calm handling of HTTP 409 conflicts.
- **Older RomM** · RomM 5.4 and older still sync both `default` and `autosave`, so browser-player saves come through.
- **Transfer bars** · RomM and Java transfer bars draw above Search, Series, Game Card and the recent-games switcher, and **B** cancels at once without losing focus.

#### Covers, cartridges & desk

- **Cover fitting** · Cartridge stickers and disc labels keep their aspect ratio inside rounded corners, disc hubs and title rings, so logos are never clipped.
- **Straight cartridges** · Game Boy, Game Boy Color and Game Boy Advance carts slide straight into their slots.
- **Dual-screen desk** · Firefly moon lamp and consoles are scaled right, wide 16:9 stages (Retroid Pocket Duo) are centered, and blind full-screen lower taps are gone.
- **Bright previews** · Live Look previews stay bright while menus dim.

#### Sleep, sound & displays

- **Sleep and wake audio** · Bounded ALSA recovery after suspend, reopened streams start without underruns, and UI sound closes before sleep.
- **Frame pacing after wake** · Every wake path resets game pacing, so there are no catch-up bursts.
- **Brick display off** · GPU animations and idle loops pause while the Brick screen is blank, and the save reader waits instead of polling every 150 ms.
- **HDMI without EDID** · Standard 720p or 1080p modes when a TV or adapter sends no EDID, so 16:9 TVs no longer stretch a 4:3 picture.
- **Panel after HDMI** · The handheld screen comes back reliably when HDMI is unplugged.
- **Slow Bluetooth adapters** · Chips like the RTL8821CS on H700 show **Starting Bluetooth…** or **Waiting for Bluetooth adapter…** and recover on their own.

#### TrimUI Brick & game check

- **Brick SSH handover** · Stock `dropbear` or `sshd` stops cleanly before the hardened dropbear starts.
- **Brick boot & updates** · Faster board detection at boot, and all 40 system cover mounts unmount during updates and rollbacks.
- **Disc tracks** · Multi-track `.bin`, `.img` and `.sub` files listed in `.cue`, `.ccd`, `.gdi` or `.m3u` sheets are no longer flagged as misfiled on CD systems.
- **PICO-8 carts** · `.p8.png` carts are recognized.

#### Android dual-screen & Vulkan

- **Vulkan frames** · Steady frame sync with fence hang protection.
- **Both screens covered** · The launcher waits for its surface, so both displays stay covered while a game starts.
- **Paths & rewind** · Non-UTF-8 paths and Wii document identities are kept, and rewind is guarded on cores without save states.

**Thank you** to kubrick89 for hours of testing, ideas and bug reports, and to everyone who tested 0.11.0.

## [0.10.0] - 2026-12-11

### Added

#### Manuals, guides & notes on pocket-ui OS

- **Manual & notes** appears in the pause menu for games with a manual, guide or note. **Options → Manual & notes** is always available.
- **Scanned manuals** · Turn pages with **L1/R1** and zoom with **A**.
- **Local guides** · Put `.txt`, `.md` or `.pdf` files beside the ROM or in `guides/<system>/`. Text wraps as you scroll.
- **Reading position** · Reopen a manual or guide on the exact page or line you left.
- **Notes** · Start or edit a note for each game with the on-screen keyboard.
- **Web companion** · Enable it, then scan the QR code or open `/table` on your phone. Read the manual, type notes or upload guides while you play.

#### RomM downloads & saves

- **One game** · Open a missing game's card and choose **Download** in Details or More. It goes to its console folder without launching.
- **A whole shelf** · On a console shelf or Favourites, open Quick settings (**HOME** on pocket-ui OS) and choose **Download this shelf**.
- **Before downloading**, check the missing game count, total size and free space. Games already on your handheld are skipped.
- **Background downloads** · Games arrive one at a time as you browse. The first for each console also fetches missing BIOS files from RomM.
- **Queue controls** · Press **A** on a queued game's card to skip it, or stop the whole download at any time.
- **During downloads**, your handheld stays awake. Starting a game pauses downloads until you return to the shelf.
- **Sync saves** · Pair with RomM and enable save sync. On a downloaded game's card, choose **Sync saves** in Details or the box's More menu.
- **Manual sync** updates only the selected game's in-game save and Continue state, right away.
- **Status** shows “Up to date”, “Synced: save sent to RomM” or an error if you're offline.
- **Import saves on pocket-ui OS** · Press **A** in **Settings → Games → Import saves** to copy matching in-game saves beside your ROMs.
- **Card folders** · The importer checks `saves/<system>/`, `Saves/<system>/`, core subfolders and `PSP/SAVEDATA`. Originals and existing saves stay intact.

#### Android & two screens

- **Two screens** · On the Retroid Pocket Duo, AYN Thor and Anbernic RG DDS, the pad controls the shelf above the new console desk.
- **The 3D desk** shares the shelf's era and Seasons decorations. A warm lamp lights the console, box cover and cartridge or disc.
- **Launch and quit** · Cartridges and discs slide into the console at launch and eject onto the desk when you quit.
- **Lower display** · Text scales to the panel's own pixel density. Turn the desk off under **Settings → Screen & sound → Lower screen**.
- **Single-screen games** keep the lower OLED black during play in pocket-ui's player. Press **BACK** for **Continue** and the first four save slots.
- **Nintendo DS** · DSperate and melonDS DS split the game across both displays at 60 Hz. The lower DS screen supports full stylus input.
- **DS controls** · Press the layout button to swap screens. Press **BACK** to pause and tap **Continue** to resume.
- **External emulators** such as Azahar, DraStic and melonDS forks get both displays at launch.

#### Android emulators & controls

- **GBA DS** (`gba-ds` v1.9) joins the built-in Game Boy Advance cores. Your default core stays the same.
- **Choose GBA DS** under **Settings → Games → Emulators → Game Boy Advance → Runs on**. For one game, use **Pause menu → Options → Runs on**.
- **In supported GBA games**, play on the upper display and see live maps, inventory, the Pokédex or status panels below.
- **GBA DS controls** include the pause menu, save slots, LCD grid looks and **Swap screens**. In-game saves are shared with your other GBA core.
- **WatermelonDS** is an optional external Nintendo DS app under **Settings → Games → Emulators** or a game's **Runs on**. The default remains melonDS DS.
- **Zipped DS games** · The shelf now finds `.zip` files in your Nintendo DS folder just like the folder picker. DSperate opens them directly.
- **melonDS DS** unpacks games up to 64 MB. For larger games, it asks you to extract the `.nds` file first.
- **Speed shortcuts** · Press **BACK + R2** on the pad to toggle fast-forward. Enable **Rewind** in Options, then hold **BACK + L2** to rewind.
- **Controllers that send HOME** still support **HOME + R2** and **HOME + L2** for the same actions.
- **Android frames** · Choose **Console** under **Pause menu → Options → Picture → Screen frame**. Game Boy and Game Boy Color also get **Game Boy model**.
- **Frame preview** · The live Picture preview and gameplay match pocket-ui OS. The old borderless setting becomes **Auto**.

#### Looks, colours & sound

- **Screen looks** · Open **Pause menu → Options → Picture → Look** on pocket-ui OS or Android.
- **SimpleTex** sits beside **LCD grid** for handheld games. Crisp edges, a fine grid and a subtle matte texture keep the picture bright at any scale.
- **Compatibility** · SimpleTex works with every scaling setting and screen frame, including Game Boy Advance games with **LCD colours**.
- **Trinitron** sits beside **Old TV** on supported home consoles, arcade games and computers. It recreates the bright, flat look of a studio CRT.
- **Scanlines** adapt to brightness in linear light. Luminance compensation keeps colours vivid and blacks pure on 1080p OLED panels.
- **One lightweight shader pass** combines the scanlines with a fine vertical RGB aperture grille and a subtle horizontal phosphor glow.
- **Ten console colours** · Press **Left** or **Right** on a console's page. You'll see it there, on the shelf, on the cabinet TV and at launch.
- **Handhelds** gain Arctic White for Game Boy Advance, Flame Red for Advance SP, Teal for Game Boy Color and Red for Nintendo DS.
- **Nintendo 64** adds Fire Orange, Watermelon Red and Grape Purple.
- **GameCube** adds Spice Orange, Platinum and Pearl White.
- **Regional art** · The US Super Nintendo, Famicom and TurboGrafx-16 now have their own pictures.
- **Cabinet TV** · Open **Settings → Look → Cozy extras → Played games on TV**. The default, **Where you left off**, shows your saved screenshot.
- **Playing** gives games you've played the same screenshot and live preview as unplayed games.
- **Bluetooth on pocket-ui OS** · Low latency is on by default for headphones and speakers that support codec selection.
- **Game audio** · To cut delay, pocket-ui picks the fastest available codec, favouring aptX Low Latency, aptX, SBC or SBC-XQ over LDAC and AAC.
- **Music quality** · To turn off Low latency for one device, select its name under **Settings → Connections → Bluetooth**.

#### New handhelds & systems

- **NEC PC-98** · Games in `roms/pc98` get a shelf with box art. A 5.25-inch floppy slides in at launch.
- **Other libraries** · Folders named `pc-98` or `nec-pc98` and RomM's PC-9800 Series games use the same shelf.
- **PC-98 BIOS** · Put the BIOS files for the external Neko Project II Kai core in `roms/bios/np2kai`.
- **720×720 screens** · The pocket-ui beta launched from Ports now starts on square handhelds that previously showed “not supported”.
- **Square layout** · The Powkiddy RGB30, R36S Plus, R36 Max, R36 Ultra and similar models use the roomy RG CubeXX menus.
- **RGB30** · Press **R3** to pause. We haven't tried the beta on these square handhelds yet and welcome feedback.
- **Alternate pocket-ui OS cards** · Start with the regular card. Try an alternate image only if the screen stays dark.
- **Anbernic RG35XX SP** gets two images, **DDR3** for the original screen and **v2 DDR3** for the newer one.
- **Anbernic RG CubeXX DDR3** and **RG40XX V v2** each get a dedicated image.

### Changed

#### ROM hacks & fan translations

- **Soft patches** · Put `.ips`, `.bps` or `.ups` files beside the ROM or in `patches/<Game Name>/`.
- **Each patch** keeps its own battery saves, save states, Continue points and history. Your original and other patched saves stay safe.
- **Game card** · Choose **Original (unpatched)** or any installed patch.
- **Web companion** · Upload patches from a phone or browser. It matches `.bps` and `.ups` files automatically using CRC-32.
- **Fan Edition** · A warm collector's band marks patched games without a custom cover.

#### Settings & controls

- **Settings → Connections** on pocket-ui OS puts network services back below Wi-Fi and Bluetooth.
- **Network services** include Web companion, Remote access (Secure Shell), Tailscale, Syncthing and PC streaming.
- **Settings → System** now includes **Pocket Sync** on both platforms. Android adds **Android extras** there and hides the empty Connections tab.
- **BACK on Android** opens Quick settings on Home, goes back in menus and console shelves, or pauses a game. Android 16 no longer counts one press twice.
- **Load** remembers the last slot you loaded in the pause menu, including numbered slots, **Where I quit**, **Previous quit** and **Before load**.
- **Earlier** remembers the last moment you loaded on that row. If a state disappears or you change games, Load returns to **Where I quit**.
- **ScreenScraper** · A new card tops the list in **Settings → Games → Box art & downloads**. It shows sign-in status, connection and daily requests.
- **Artwork downloads** · The highlighted card shows a live progress bar and the number of pictures found.

### Fixed

#### RomM save sync

- **Zipped games** · RomM now matches the selected ROM by hashing it inside the archive. This also works for games copied to the card before pairing.
- **Backups** · A changed file timestamp no longer breaks the match. Patched games and translations still keep separate saves.
- **Clock differences** between handhelds no longer undo new progress when the server copy hasn't changed.
- **Conflicts** · On HTTP 409, uploads never force an overwrite. Saves another device just sent to RomM stay safe.
- **Sync status** · When a newer Continue takes priority, **Sync saves** reports RomM's copy in Older saves or backups in place of “Up to date”.
- **Removed devices** · Removing a handheld in RomM now prompts you to pair again. The game is no longer reported missing.

#### Android

- **Pause menu** · Retro (Departure Mono) and Barlow stay sharp without missing strokes at 720×720 and 640×480, including on the Anbernic RG Rotate.
- **Rendering** · The menu reads Android's pixel density and draws natively at an exact 2:1 step. Overlays use linear filtering when scaled down.
- **Options** · The paused game fades closer to black behind the menu.
- **SD cards** · Full names and names with spaces work on the shelf and in **Add games**. Empty internal folders no longer take their place.
- **Recognised names** include `Wii U`, `Nintendo Wii U`, `PlayStation 2`, `Nintendo 3DS`, `Microsoft Xbox`, `GameCube` and `Game Boy Advance`.
- **First launch** · After you pick a games folder, the scan panel closes when the scan finishes.
- **3D resolution** · Dreamcast and other GLES3 cores resize correctly when you change resolution up to 3x.
- **Console desk** · Rear-slot cartridges stay below the panel's top edge as they slide into handheld consoles.
- **Split screens** · For Nintendo DS and GBA DS, the live Picture preview, 1:1 sharpness loupe and Zoom frame only the active screen.
- **GBA DS** · The core now unpacks `.zip` and `.7z` games on launch. They share the in-game save with the unpacked `.gba` file.
- **After pressing Android Home**, restarting the same game from the shelf closes the paused session first. It frees memory and releases the save lock.
- **Relaunching** no longer stalls at “Your saves for this game are still coming back from your folder.”

#### Devices & players

- **TrimUI Brick** · Pressing power right after waking puts the Brick back to sleep reliably. The “Sleep failed. Still on.” message is gone.
- **Quick suspends** · A shorter delay filters out stray presses after waking. The Brick checks the kernel's debugfs suspend counter for short sleeps.
- **Wake detection** · The watcher recognises local wake events. The suspend helper hands its lock to the background task that restores the radios.
- **Time zone** · The Brick saves your choice under **Settings → System → Time** to the card. App and device restarts no longer reset it to Asia/Shanghai.
- **Anbernic H700** · In pocket-ui's player, volume and brightness use the shelf bar in your style and theme. The black volume box is gone.
- **External and standalone emulators** on H700 show both controls in the same small box. Brightness no longer disappears.
- **PICO-8 Splore** · With official `pico8_64` in `roms/pico-8` or `roms/pico-8/aarch64`, a zero-byte trigger opens Splore.
- **Empty triggers** · Use `Splore.png`, `Splore.p8` or `zzzsplore.p8`. The “its file is empty (0 bytes)” error and broken-file warning on the card are gone.
- **Missing PICO-8** · Without `pico8_64`, Splore stays hidden and pocket-ui explains how to add PICO-8.

#### Shelf & animations

- **Nintendo DS and 3DS** · Shelf previews project each screen onto its own tilted rectangle. Both screenshots stay sharp and aligned.
- **NES** · In Cozy's Playful animation, the front-loader door swings up as one rigid piece on its rear hinge without folding in the middle.
- **Amiga** · The 3.5-inch floppy turns and slides into the right-hand drive with the metal shutter first.
- **Commodore 64** · The 5.25-inch floppy slides in with the read window first.
- **Game details** · Floppy disks and cassette tapes stay still on the box instead of spinning like CDs.

**Thank you** to controlaltnerd, kubrick89, CRWM_ and AgenteMulder for the reports and ideas.

## [0.9.1] - 2026-12-08

### Added

- **RomM: send a game to your Pocket from RomM's website:** on RomM 5.4 or newer, open a game, choose Install on device and pick your Pocket. While the shelf is open and your Pocket is online, it downloads the game into its console folder within a minute, puts it on the shelf with "Installed from RomM", and RomM tells you it's done. Nothing downloads while you play, and a download cut short continues later where it stopped. Pockets that are already paired show up in RomM after their next start, no new pairing needed.
- **BIOS files from your RomM server:** when you download a RomM game for a console for the first time, pocket-ui also gets that console's BIOS files from RomM if your handheld doesn't have them yet, before the game starts. Settings › System › Advanced › RomM › **Download BIOS files** gets every missing one at once and says how many came. Files already on your SD card are never replaced, and each new one is checked against RomM's size and checksum. Paired before? Pair again by QR code once so RomM allows it.
- **RomM: your Continue goes with you:** when you quit a RomM game, the moment you stopped at goes to RomM along with its save. Start the game on another Pocket that plays it with the same emulator core and you land right there ("Continue from RomM"). A Pocket that uses a different core for the game (gpSP and armGBA, melonDS and DSperate) leaves that moment alone and starts from your save as usual. If RomM's moment is newer, your own one stays under Load as Previous quit. Moments up to 48 MB sync, which covers every console. Without Wi-Fi it goes up after your next game.
- **Two new screen frames, Console and Picture first:** pause menu › Options › Picture › Screen frame has two new choices. **Console** puts the console the game ran on all around the game, with its name printed on it: a close look at a Game Boy, Game Boy Advance, PSP or DS on a warm desk, a dark handheld for other handhelds, and a CRT TV on a shelf for home consoles. It sizes the game to fit inside. **Picture first** keeps the game as big as Screen scaling makes it and dresses the edges in the console's colours, with its name and a power light.
- **Your own bezels:** with **Screen frame** on **Auto**, a console now uses a bezel from a set you copied into pocket-ui's `frames` folder yourself, the kind with a `.png` and a matching `.info` file per system. pocket-ui picks the file made for your exact screen size (like `gba-640x480`), else the one for your screen's shape, and uses the built-in frame for consoles the set doesn't cover. Bezels with their screen off the middle, like a Game Boy Advance bezel with the name in a band below the game, now get the game placed in their window, so the whole bezel stays on screen instead of half the name being cut off at the bottom.
- **Achievements in PS2 and RetroArch games on ROCKNIX:** sign in to RetroAchievements once in pocket-ui, and PS2 games (ARMSX2) and games that play in RetroArch use the same account and show the emulator's own pop-up. They play in softcore, so Continue and save states keep working, and signing out in pocket-ui signs them out too.
- **Xbox save states, experimental:** turn on **Save states** in an Xbox game's Options to get Save, Load and Continue where you quit. They are new in the Xbox emulator, and a save can take up to a minute. A save that doesn't finish keeps your earlier one. Keep saving in the game too. Off by default.
- **RomM: big libraries no longer fill your SD card with pictures:** Settings › System › Advanced › RomM has two new rows. **Show games** puts all your RomM games on the shelf, or only the ones downloaded to this handheld. **Box art for** gets box art and pictures for every game, or only for downloaded ones, and a game that isn't here gets its pictures when you open its card. Both rows show how many games or how much space they mean. **Delete art of other games** frees the space pictures of games that aren't here take, after asking once with the size. Your own covers and the pictures of games on this handheld stay. A new pairing with more than 2,000 games starts with box art for downloaded games and says so.
- **Android: All apps:** every app on your handheld in one list, from Quick settings (HOME on the shelf) or with X on Settings › Games › Ports & apps. The apps you opened last stand at the top; A opens one, Y puts it on the Ports & apps shelf, X searches by name, L1/R1 jump by letter. With pocket-ui as your Home app, the pad alone now reaches every app.
- **Android: Pick a folder…:** Settings › Games › Add games and the first start's Your games open Android's folder picker for a games folder pocket-ui doesn't find by itself, even without access to all files. The folder stays on your shelf after a restart, and games in a folder laid out another way (one system's folder, games loose in Download) land on the right shelf.
- **Anbernic RG Vita Pro (pre-alpha test build):** a pocket-ui OS card for the RG Vita Pro, built on ROCKNIX's own image for it. It hasn't been tried on real hardware yet. Android stays on the handheld: take the card out and it starts as before. pocket-ui knows its 1080p screen, both sticks and their lights (Settings › LEDs), the HOME key and its two card slots. Please tell us how it goes. Use it at your own risk; it comes with no warranty.
- **RomM: find every RomM game in search:** with Show games on Downloaded, press SELECT in search (All RomM) to find the RomM games that aren't on this handheld yet. A downloads and plays one, X opens its card. SELECT again searches your downloaded games only.
- **RomM games in Quick settings:** while RomM is paired, tap HOME on the shelf and set RomM games to All or Downloaded. It's the same setting as Show games on the RomM page, and the shelf updates right away.

### Changed

- **pocket-ui for Android has one view, made for the pad:** the touch-first Mobile view is gone, and the update opens straight in the handheld view with everything you had there: your games folder, language and look, favourites, case stickers, play history, saves and save states, your emulator app choices and your Android games. The launcher icon, a chosen Home app and the TV row open it as before, and the app is about 9 MB smaller.
- **Android: text the same size as on pocket-ui OS:** the handheld view now reads your screen's pixel density from Android, so letters, rows and hints come out about the same size in millimetres as on the TrimUI Brick: larger than before on the RG Rotate, the Retroid Pocket Mini, the Odin 2 Mini, the RG556 and the Retroid Pocket 5 and Flip 2, unchanged on the Odin 2 Portal's large screen. Large stays a step bigger. On a full Your games page at the first start, the BIOS notes and the line about the selected row now always stay on screen; the rows scroll when needed.
- **Theme, and the era rooms in Retro too:** Settings › Look › **Colours** is now called **Theme**, because the 80s, 90s and 2000s choices change the whole room, not just the colours. The Retro style has them as well now: its Theme row offers Cocoa, Pea, 80s, 90s and 2000s, and the room's plaster and lamp light come in Retro's chunkier pixels. Your choice is kept.
- **Sharper Nintendo DS 3D on Snapdragon handhelds:** on the Retroid Pocket Mini V2, Pocket 5, Flip 2, Pocket 6, Nova and the AYN Odin 2 family, DS games now start in DSperate and draw their 3D at twice the DS's resolution, at full speed even in Mario Kart DS's races. Pick Original or 3x under pause menu › Options › Picture › **Resolution**. Games you already played in melonDS keep playing there, so Continue picks up where you left off; in-game saves are shared by both. DSperate is updated to 4.4.1, and its saved moments carry over.
- **Picture Looks that run at full speed on H700 and RK3326 handhelds:** Smooth, Scanlines and Old TV are no longer offered on the Anbernic H700 handhelds and the R36S and other RK3326 handhelds, because their graphics chip can't draw them at full speed and games ran at about half speed. Bloom uses Sharp there, which keeps 60 fps. A Look you picked before keeps working and shows under Custom.
- **A bigger picture where whole-number scaling leaves much of the screen black:** on pocket-ui OS, a console now starts at **Aspect** with **Crisp** sharpness when **Integer** would be less than 85 % as tall as the biggest picture that fits. On a 640×480 screen a Game Boy Advance game now fills the width (640×427 instead of 480×320); WonderSwan, Master System, Virtual Boy, PICO-8 and TIC-80 also start larger there, and on 720×720 the NES, SNES, Mega Drive, Master System and Virtual Boy do too. Consoles that already look big at Integer stay as they are, a choice you saved always stays, and with a Screen frame on they keep Integer.
- **Large text is comfortably bigger, not huge:** in Large, lists and titles are now about a tenth smaller than before, and still clearly bigger than Normal. Small notes stay about as they were, and Normal is unchanged. Big screens and the square RG CubeXX and RG Rotate keep their Large as it was.
- **Quitting an Xbox game says what it does:** the wait after Quit now reads **Closing the game…** instead of **Still saving…**, since nothing is being saved there.
- **A clear page on a ROCKNIX pocket-ui doesn't support yet:** ROCKNIX releases after 20261202 use a new display system (KWin). If ROCKNIX gets updated on a card where you added pocket-ui yourself, pocket-ui now shows a short page that says so, with your games and saves safe and ROCKNIX's own menu one press away, instead of starting halfway. The installer refuses such a release and says why. pocket-ui is tested with ROCKNIX 20261202.
- **SELECT opens Search:** press SELECT on any shelf, in every look and on every handheld, and the search opens with the keyboard ready. It comes back with what you typed last time and its games: type a letter to start a new search, or press B once to clear it. Every shelf's hint bar now shows **SELECT Search** (tap it on a touch screen). **Recent games** moved to holding SELECT for half a second; Continue on Home, HOME + SELECT in a game and the TrimUI Brick's F keys still open them too. In Easy, SELECT opens Search as well.

### Fixed

- **More of the screen grows with Large text:** the L1 and R1 keys and the symbols at the top of Settings, the Wi-Fi symbol and the power menu's symbols now grow with the letters. Box art & downloads and PortMaster games use the same size as the Settings list they open from; before, they looked a size smaller, most of all on 4-inch 640×480 handhelds like the RG40XX V.
- **Easy no longer stays black at start with a big library:** with the Easy look and a large game collection (about 1,400 games on an RG35XX Plus), pocket-ui could stay on a black screen at start until it restarted into safe mode. Easy now shows your shelf right away and finds the games with a saved moment just after. Safe mode also has a new choice, **Start with the standard look**, that switches the layout from Easy to Shelf and keeps everything else.
- **Every hint bar names your handheld's pause key:** the shelf's hints in every look, Easy, Shortcuts, the pause menu's Shortcuts, the Tour and the manual now name the key that opens the pause menu on your handheld, such as MENU on the Anbernic H700 models and FN on the R36S, as the Your 4 buttons page already did.
- **Changing one button leaves the others alone:** stepping a button through its choices on a Controls page used to swap it with every button it passed on the way, so putting Stylus mode on L2 in a DS game on a handheld with sticks left the D-pad and other buttons doing the wrong things. Now only the choice you stop on swaps, once.
- **A whole 16:9 picture on a TV:** with a handheld on a TV, Home's shelf now fills the TV instead of a 4:3 area with black bars. On Anbernic handhelds the sound still plays from the handheld, as the system doesn't support HDMI sound on them yet; Home says so when you plug in.
- **Anbernic handhelds run a TV at 1280 x 720:** menus stay as quick as on the handheld's own screen, and NES and PlayStation games fill the TV's height at 3x.
- **Android: updates from inside the app install again:** on Android 9 to 13, every in-app update stopped with "This APK has a different signing key". Updates now install, and only an APK signed with a really different key is refused. A cancel now always ends the update, and a download left behind by an app closed mid-update no longer takes space.
- **Your own bezels are easier to add:** pocket-ui now also reads bezel sets from `roms/frames/`, right beside `roms/bios/`, so you can copy them over on a computer without looking for hidden folders. It also creates its own `frames` folder in `/storage/.config/pocket-ui/` for you.
- **ScreenScraper says why it waits:** with ScreenScraper On and Pictures Off, nothing downloads. Box art & downloads now says "Paused while Pictures is Off." on the ScreenScraper row, so you know to turn Pictures back on.
- **No more "Looking up 0 of 0 pictures":** in the moment before a box art run has counted your games, Box art & downloads now says "Looking up pictures…" (or "Looking up covers…").
- **No false "SD card can't save" warning:** pocket-ui no longer warns that the SD card can't save when its data folder lives in memory instead of on the card. A card that really turned read-only is still reported.
- **Curator on Home counts only what your shelves show:** "12 never played" no longer counts the games of a system you hid in Settings › Games › Systems on the shelf, and the day's pick is never one of them.
- **Smart shelf names in your language:** a smart shelf that kept the name the Lens suggested now shows it in your language on its case and spine too, not only on its heading. A name you typed stays exactly as you typed it.
- **Your year only for a year you played:** the Your year row on Home now shows only when you played that year and the handheld's clock is set, so a clock that was never set no longer offers "Your 1969". With the Lens on, the Curator stays at the top of Home. On the year's cards, a long line now gets a size smaller instead of losing its last words.
- **Notices wait for the update tour:** a message such as "Some game files can't be read" no longer covers the update tour or the Tour pages; it comes up once you close them. A low battery warning still shows at once.
- **Even rows on the Shortcuts page:** Help & tools › Shortcuts keeps the same space between every row, whether a line wraps or not.
- **RomM: your newest save is there from a game's first start:** when a RomM game downloads at its first start on this handheld, a newer save another paired handheld left on RomM now comes down before the game starts, as it already did on later starts.
- **Every feature on the update tour's last page gets its line:** "Also new" shows a short line under each feature, in every language, where only two had one on smaller screens.
- **Seasons lights you can see on small screens:** in the Shelf look on 640×480 handhelds, the string of lights now hangs just under the shelf's front edge with bigger warm bulbs, instead of a row of tiny dots on the wood.
- **Choose a look shows Seasons:** with Seasons on, the previews in Settings › Look › Choose a look and on the first start now show the season's decorations, as your shelf will.
- **Seasons: the wreath never hides behind a game:** in the Cabinet the wreath now hangs only where a game you take out of its shelf can never stand in front of it. The 80s, 90s and 2000s rooms have no such spot, so they keep the garland and the advent wreath without it.
- **Stick lights on the Anbernic RG40XX H, RG40XX V and RG CubeXX:** Off and Colour now change the lights right away, in the colour you picked. Battery is no longer offered there, as these models have no battery colours for their lights. pocket-ui leaves the power light alone, and if an earlier version turned it off, it comes back on once.
- **Whole boxes in the crate:** with Shelf space on, the crate no longer shows a box cut off at the edge of the screen when the row stands still. The cases get a little smaller so every box fits, and with many consoles the row moves on one box at a time while the next box peeks in from the right. A full box now fits on the RG CubeXX's square screen too.

## [0.9.0] - 2026-12-07

### Changed

- **GameCube and Wii continue right where you were:** Dolphin now starts straight on your moment, so the game's intro no longer plays first and looks like a fresh start. If you quit within a minute of a moment that didn't load, nothing is saved over it, and Continue takes you back to it next time (before, a quick quit replaced it with the game's start).
- **Your 4 buttons name your handheld's own keys:** the first start's last page and Settings › Help & tools › Shortcuts now name the key that opens the pause menu on your handheld: MENU on the TrimUI Brick and the Anbernic H700 models, FN on the R36S, F or R3 on RK3566 handhelds, HOME on Retroid and Odin handhelds and on Android, where Back pauses too.
- **A first start that fills the screen:** the welcome, Your games and the last page now use the whole screen on square and tall handhelds (RG CubeXX, RG Rotate, Retroid Mini V2 and Android), with pocket-ui's logo and your handheld's picture above the welcome, bigger console pictures with readable names on Your games, and the console pictures stay on the TrimUI Smart Pro in Large text too.
- **Text size on the first start:** the welcome's row is now **Text size**, Normal or Large, the same two sizes as Settings › Look › Text size; L2 switches it on every step and no longer changes Motion.
- **Android: smooth on 90, 120 and 144 Hz screens:** on a handheld with a fast screen (Retroid Pocket 6, Odin 2 Portal, RG476H and others) a 60 fps game is now shown for exactly two refreshes per frame, and pocket-ui asks Android to run the screen at the game's own rate where it can. A game the chip can't keep at full speed there no longer slows down more than it has to. Screens at 60 Hz play exactly as before.
- **armGBA plays Game Boy Advance on the TrimUI Brick, Smart Pro and Android:** the same picture and saves as mGBA with about half its work per frame, and games like Boktai get their sun sensor. Settings › Games › Emulators shows **Default · armGBA**. A game whose newest Continue (or save slot) came from gpSP or mGBA keeps starting on that core, so Continue picks up right where you were. Another core stays a pick away under Runs on: gpSP or mGBA on the Brick and Smart Pro, mGBA on Android. H700 and RK3326 handhelds keep gpSP for now.
- **Text size: Normal now reads the same on every handheld; Large for anyone who wants it bigger.** pocket-ui now knows each screen's size, so letters, rows and hints come out the same size in millimetres on a small sharp screen and a large one: larger than before on the Retroid Pocket Mini, the RG35XX family, the square RG CubeXX and RG Rotate and the 1920×1080 handhelds, unchanged on the TrimUI Brick and Smart Pro. Text size now has two steps, **Normal** (the default on every handheld, also on the RG Rotate) and **Large**; if you had picked Medium, you now have Large.
- **Clearer words when a save fails:** after a power off that couldn't save, the question says what switching off or restarting now risks (it said "Quitting now" and "Going on now"); while saves fail, **Save & quit** says "Saving fails right now. A asks before quitting." instead of promising to continue from this moment; a card that turned read-only offers **A Copy to a computer**; a game that didn't start names no Settings path beside **A Check closely**. In the pause menu the selected Earlier and Load rows keep their **‹ ›** arrows on the square and the Brick, the value a size smaller instead of cut short. German: "Nicht gespeichert. Beenden?" fits the Brick in Large text, and the glossary's words throughout (Spielstand, Spiele-SD-Karte, SD-Karte for update and cheats files, "Mehr wie dieses:").
- **B on a game's Details page goes back one step:** to the 3D box (or the info page in the Split and Easy looks) when you came from there with SELECT or **Details**, then to the shelf. A card that opens on its Details page still goes straight back to the shelf.
- **The Picture page shows your game once:** pause menu › Options › Picture no longer shows the dimmed paused game around its preview, so on square and wide screens the page reads as one picture.
- **A Picture preview you can see:** pause menu › Options › Picture shows the whole screen large, in its own shape, with a square **1:1** loupe on its corner that shows the pixels at their real size and a small frame where they come from. The preview is the same size for every console (the list scrolls when a console has more rows), and under it a short explanation of the value you picked replaces the lines about every value at once.
- **Hint bars name the keys you need:** a game's Details page now names **SELECT Box** (**SELECT Info** in the Split and Easy looks), so the way back to the 3D box or the info page is always on screen, and the info page names **SELECT Details**. The User guide shows **L1/R1 Pages**, Play History **Y Review** and Smart shelves **X Options**. Wider screens like the RG Rotate's show up to six hints where they fit (the Cabinet's top shelf adds **Up Search**, the info page **X Note**), and the TrimUI Brick fits **< > Turn over** on the box.
- **Cabinet: the way to Search on every screen:** on the top shelf the shelf count now reads **Search 1 / 6** beside its arrow up, so Up to Search shows on small screens and in Large text too, where the hint bar has room for only four keys.
- **One way to write the D-pad:** Left and Right are **< >** on every bar, Up and Down **Up/Down**. On a touch screen a **< >** hint takes a tap on each side, and the **HOME Quick settings** hint opens Quick settings when you tap it.
- **The Lens saves a shelf:** X in the Lens now says **Save shelf**, and **Y Clear** shows only where you picked something.
- **TV remote: more in More actions:** holding OK now also offers page turns with L1 and R1, the Easy shelf's Details and Favourite and the box's This game.

### Added

- **Android: Ports & apps:** games you installed as apps (ports, recompilations, games from your app store) now stand on a shelf of their own beside your consoles, each in a case made from its icon or banner, and start like any game: the case goes into the crate, then the app opens, and you come back to the same case with the game in Recent games. Emulators, frontends and streaming apps stay off; Settings › Games › **Ports & apps** puts any app on the shelf or takes one off.
- **A start that says what it does:** a start that takes longer than about 10 seconds now tells you why in one calm line. When your library is read for the first time (a big new collection, a fresh card), the boot picture stays up with "Reading your games…" until the shelf is ready, on pocket-ui OS, the TrimUI card and pocket-ui beta for dArkOS, instead of a dark screen. On cards with a GAMES drive (RG28XX, RG35XX 2024), the check after an unexpected power-off shows "Checking the card…" with a bar and the time left. A quick start looks just as before. In all 10 languages.
- **Last restart code:** after an unexpected restart, Settings › Help & tools shows a **Last restart** row with a six-character code for 30 days, for example `D140AK`. Press A to read what happened, on which version and on which day. Paste it into a bug report or our Discord and we know where to look. Report a problem includes it too.
- **Three era themes with their own room:** Settings › Look › Colours now also has **80s**, **90s** and **2000s**. Besides their colours (dark and light) they furnish the room behind the Shelf and Cabinet looks: teak wainscoting under a moulded rail with an amber lamp and a record player in the 80s den, midnight-indigo walls with a green desk lamp and a hi-fi on a 90s late evening, frosted aqua-sky walls with a lava lamp and a brushed-aluminium cabinet in the 2000s studio. The lamp's warm light falls on the wall, and the TV still matches each console's era. On Android too, in the handheld view.
- **Android: Wii U games in Cemu:** a `ROMs/wiiu` folder with `.wua`, `.wud`, `.wux` or `.wuhb` games gets its own shelf, and the games start in Cemu's Android build. Without Cemu, the shelf says where to get it.
- **More system folder names:** a GameCube folder called `GCN` is read as GameCube, on Android and on handhelds, and so are full names like `Nintendo Wii`, `Nintendo 3DS`, `Microsoft Xbox` or `Sony PlayStation 2`.
- **Seasons in your room:** Settings › Look › **Seasons** dresses the Cabinet for winter: in December a full fir garland with red bows and warm lights on the cabinet's top board, a wreath with its own small lamps on the wall and an advent wreath with candles; from 27 December a jar of sparklers takes the advent wreath's place; in January and February a quiet winter with a string of warm lights, a pine-cone candle and a snow globe. In the Shelf look a string of warm lights runs along the rows. **Lights only** keeps just the string of lights. Decorations never cover a case, the console, the TV or text, and they stay put while you scroll. Off until you choose it.
- **Soft lamp light:** Settings › Look › Cozy extras › **Soft lamp light** lets the cabinet's lamp light the wall of its compartment softly, brightest under and over its shade, in fine steps instead of rings. Off until you switch it on.
- **More handhelds on ROCKNIX (beta, not tested on these handhelds yet):** pocket-ui now knows the Anbernic RG ARC-D and RG ARC-S, the Powkiddy RGB10MAX3, RGB20 Pro and X55, the BatleXP G350, the Powkiddy RGB20S and RGB10X and the R36S EE clones. New SD cards: Retroid Pocket 5 and Flip 2 with the Visionox screen, Powkiddy X55, BatleXP G350, Powkiddy RGB20S and RGB10X; the Retroid Pocket Classic card now also starts the first Classic and the Classic 6 Rev Q. Testers welcome.
- **Your year on pocket-ui:** your year in review is now a walk along your own shelf. Your real boxes and spines stand under a warm lamp, card by card: the hours you played, the first game off the shelf, your top pick (its box comes off the shelf and turns round), your top stack, your main console with its TV warming up, how you play (night owl, early bird, weekend player), your longest session, the game you came back to, your photos of big moments, the games you finished and your RetroAchievements tally. On the last card **Y** saves two posters to share, a tall one for phones and a square one for feeds, to Screenshots › year. New players get a short version; with nothing played yet the shelf waits for you. From 15 December to 15 January it stands on Home. Everything stays on your Pocket.
- **Old computer games start with their floppy disk:** in Shelf and Cabinet a DOS game's 3.5-inch disk now slides into the PC's drive (DOS has a beige 90s PC as its picture now), an Amiga game's disk goes into the side of the Amiga 500 and a C64 game's 5.25-inch disk into the 1541 drive beside the C64, each with the click of a real drive, and a ZX Spectrum game's tape goes into the Spectrum +2's deck. The disk or tape shows the game's label or box art, or its name written on by hand like a copied disk. Before, a DOS game dropped a CD into two floppy icons and the other computers only lit up.
- **Android: Licences in Help & tools:** pocket-ui's licence and every emulator's, with where its source is and the patches made to it, as a page of the manual you can scroll with the D-pad.
- **RG DS Plus: your console on the lower screen:** the shelf stays on top exactly as on every handheld, and the lower screen now shows the game you rest on as if it stood on the table in front of you: its console, its cartridge, DS card or disc right beside it, and a strip with when you last played, how long in all, what your save knows and your save slots. Press A and the cartridge goes into the console right there while the game starts above. In a game the lower screen switches off to save battery; HOME shows your game in its console with a Continue button you can tap, and quitting brings the cartridge back out onto the table. A game's card and the recent games show that game's console below, and a tap on the lower screen opens or closes the card. DS games play on both screens as from ROCKNIX's own menu. Settings › Screen & sound › Lower screen turns it off; Kids mode keeps it dark. The RG DS Plus is still a prototype without a card on offer.
- **Android: Game buttons and rumble on every handheld:** Settings › Controls › Buttons has **Game buttons** (Auto, Xbox or Nintendo). If your handheld's own setting makes the right button send A (Retroid and Anbernic have such a switch), choose **Nintendo** and A and B are where the console had them again. Xbox, PlayStation and Nintendo controllers keep their places. Game rumble now also comes from the handheld's own motor on Anbernic and other Retroid models, not only the Odin and the Mini V2.
- **One short tour after an update:** what's new now comes as one tour of up to three pages instead of single cards: the big new choice with its picture first, then up to two more choices, then a page of what's also new. Nothing switches on by itself: every choice starts on what you have, A only goes on, Left/Right change a choice and B skips the rest.
- **Trophies on the shelf:** turn on Settings › Look › Cozy extras › **Trophies** and your RetroAchievements stand as little cups: bronze for a game's first achievement, silver for half of its set, gold for all of it. In the Cabinet a **Trophies** shelf after Continue and Favourites holds them all, grouped by console under each console's plaque; a new cup lands with a short gleam. In the Shelf look a console's cups stand after its bookend. Works offline from the numbers kept for each game. On Android too, in the handheld view. Off until you switch it on.
- **Your saves on every Pocket with RomM:** pair two handhelds with the same RomM (5.0 and newer) and the in-game saves of RomM games that pocket-ui plays itself go up to RomM after you quit and come back on the other one before the game starts ("Save from RomM · Golden Sun (RG35XX Plus)"). Played on both before they synced? Both saves are kept: one is played on and the start note says where the other one waits (on the Linux handhelds the game's card › More › **Older saves**). No Wi-Fi? You play your own save and it goes up later. It is on for new pairings with the QR code; paired before or with a code, the **Sync saves** row under Settings › Games › RomM says **Pair again**. Two games of one name on a console don't sync (the card says so). Save states, the cartridge clock, memory cards and games in other emulators don't sync yet; the manual's RomM page has the details.
- **Every message leads on:** when a game doesn't start or something needs your attention, the message now has its own hint bar. **A Check closely** opens Game check right at that game (or the page that puts it right: Storage for a full card, the clock, Updates), **SELECT More about this** opens the part of the manual that explains it, and **B Close** closes it. On a touch screen, tap a key to use it.
- **Calmer messages that look after your saves:** a game that needs a BIOS says which system needs it and Game check names the files; an SD card that can't be written any more says your saves are still safe and how to copy them to a computer; a card that slipped out and came back suggests a backup; after the battery ran out the next start says your game was saved first, and at 5 % the note says how to save now.
- **The clock before games that use it:** Pokémon, Animal Crossing and other games with a clock ask once to set it when it is clearly wrong (A sets it, B plays anyway), and after a quick load by mistake the note shows the way back.
- **RG Rotate: swivel closed to sleep:** swivel the screen closed over the buttons and your RG Rotate goes dark with the game paused and your spot saved; swivel it open and you are back where you left off. Prefer to play with the screen closed? Settings › System › Sleep & power › **Swivel closed** › Rotate picture keeps the old way.
- **Cabinet: the TV matches your console's era:** the TV on the Cabinet now fits the selected game's console. NES, Mega Drive, SNES and their friends play on a cozy 80s wood TV, PlayStation, N64, Saturn and Dreamcast on a sleek 90s black set, and PS2, GameCube, Xbox and Wii on a silver 2000s TV. Arcade, ports and computers keep the classic TV, and handheld games still show on their handheld. All three are drawn at twice the detail and stay crisp on every screen, also small ones like the RG35XX Plus.

### Fixed

- **PlayStation 2 games go straight into the game:** on ROCKNIX handhelds ARMSX2's own menu and game list no longer show before a PS2 game starts, and quitting no longer flashes ARMSX2's game list or an error window before the shelf comes back, about a second sooner.
- **A PS2, GameCube, Wii or 3DS moment that didn't load is never lost:** pocket-ui now checks that the emulator really read your moment when you continue, asks once more if it didn't, and says so in the pause menu and on the shelf when it still didn't load. The next Quit keeps that moment as **Previous quit** and as a dated copy beside your states instead of replacing it (before, a Continue that silently didn't load could be overwritten by two Quits in a row).
- **Android: achievements count in both views:** a game played from the Mobile view now shows its new "12 of 40" and its trophy cup in the handheld view as soon as you come back, not only after the next start, also for a WonderSwan Color folder called `WSC`, which the two views name differently.
- **Android: more SD cards found:** a ROMs folder on a card Android shows under a long id (ext4 or NTFS cards, seen on Odin and Thor setups) is now read like any card, a ROMs folder one folder down on a card (Retro/roms) shows up on "Your games" to pick, and a card with no games folder gets a clear line saying where the games go. A ROCKNIX card's games partition is still left to ROCKNIX.
- **Android: emulator apps start more reliably:** NetherSX2 installed under its own package name is found and offered on Runs on, and the patched app that still calls itself AetherSX2 shows as **NetherSX2 / AetherSX2**. ARMSX2 3.0 starts its games again. Pressing Home during the start animation of a game for another emulator app now cancels it, instead of that app popping up later. When an emulator app is gone or the game's file can't be read, the shelf says so, and when an emulator app closes right away, it tells you to finish that app's setup or pick another emulator.
- **Android: small things put right:** a game's box has **This game** under X (More), so its Runs on is always one press away. The card no longer shows "Battery: Loading…" that never finishes, and Hide from the shelf says the game stays in its folder. An SD card put in while pocket-ui waited in the background is read when you come back. The old-TV switch-on in a game follows Reduced motion, Restore defaults on the Emulators pages no longer mentions ROCKNIX, and a lost Shizuku permission is noticed.
- **The framed "100 %" on the shelf reads 100 %** on 640x480 and 1024x768 screens, instead of "00".
- **Game card with the D-pad:** moving between a card's rows now gives the same click and buzz as every other list; B on **Wrong game? Choose another** goes back to Status and rating instead of closing it; and SELECT for "More about this" on a message over the card no longer turns the card into its box behind the manual.
- **Updates with Wi-Fi off say so:** checking for updates with Wi-Fi turned off used to say only "No update file on the card". It now says "Not connected to Wi-Fi, and no update file on the card. Connect in Settings › Connections › Wi-Fi, or put the update file from pocketui.xyz/install on the card."
- **Games that can't be read are never silent:** copied a game as a `.rar`, stopped a copy halfway, made a typo in the file type (`.gbb`) or put a game straight into `roms` instead of its console's folder? An empty Home now says "Some game files couldn't be read. Press Y to see why in Game check." instead of only "No games yet" (Y opens Game check, the line stays after Look around, and nothing runs under the hint bar at Large text), and Game check names each file and what to do. An update file or a BIOS file in `roms` is left alone, and a picture next to a game (`Game.gb.png`) is no longer called a game with two file types.
- **Switching off waits for a confirmed save:** Power off, Restart and Restart pocket-ui now switch off only once the game's save is confirmed on the SD card (written and read back). If it couldn't be saved (a full or read-only card) or the game didn't close, the handheld stays on, the game stays paused and the pause menu asks **Keep playing** or **Switch off anyway**, instead of switching off without your progress. A game that closed without a confirmed save is named on the shelf. An empty battery still switches off.
- **Backups check every file:** a saves backup now keeps a checksum of each file, so a restore never puts back a file that changed since the backup, and archives or game images parked in a PSP save folder no longer go into it.
- **Game card: no odd strips under the title:** scrolling up and down a game's card no longer stops halfway into the row of pictures, which showed as a grey blurred bar and a tiny title screen under the game's name on the RG Rotate. The Echoes row's line now starts with **More like this:**, so you know what it is.
- **TrimUI Brick: names keep their "Pocket":** every name with "Pocket" in it keeps it on the Brick, in every language: "Pocket Monsters" (no more "Brick Monsters"), Retroid Pocket, Neo Geo Pocket, Game Boy Pocket, Pocket Sync, a paired "Pocket 2" or a RomM device called "Other Pocket".
- Cabinet: a game you have played shows where you left it on the TV or the handheld in its place, not the downloaded screenshot, and a tilted handheld's game is tilted with its screen instead of sitting straight in it.
- Starting a game is cleaner on the Game Gear (no leftover logo stripes), the GameCube (its open lid's underside no longer shows a comb of stripes), the PSP (no white glare blobs or orange patch on its front, a calm UMD bay on its back) and the Game Boy Advance SP (its closed lid is real plastic instead of a blurred patch).
- **Real spines fill their case cleanly:** the room beside a real spine now carries on the spine's own colours row by row, so a sliver of cover art or a cut line at the photo's edge no longer shows as a coloured bar beside it (Animal Crossing's GameCube spine had a green one beside its black logo band), and a logo running to the edge no longer leaves streaks. The photo itself stays whole and unstretched.

## [0.8.3] - 2026-12-04

### Changed

- **RG Rotate: low battery saved earlier, so nothing is lost:** on the RG Rotate the low-battery note now comes at 10 %, and at 5 % your game is saved and the handheld switches off cleanly (before: 5 % and 2 %). Its small battery can cut out on its own near 2 %, and that could lose unsaved progress. Every other handheld keeps 5 % and 2 %.
- **Low battery: clearer when the battery is empty:** switched on with an empty battery and no charger, pocket-ui now says "Battery empty" and asks you to connect the charger before it saves and switches off. Plugging in the charger just before the switch-off keeps the handheld on, and the time left on the Battery page counts down to the switch-off.
- **Android: PS2, PlayStation and 3DS apps set up the easy way:** before your first game in NetherSX2, DuckStation or Azahar, pocket-ui now shows a short setup card like Dolphin's, with the app's own menu names for your pad, hiding the touch buttons, landscape and the way back to the shelf; it stays on the game card. With the pause menu in other emulators switched on, pocket-ui also keeps NetherSX2, DuckStation and ARMSX2 in landscape while your game plays, so they never come up turned. ARMSX2 needs no card: it hides its touch buttons by itself while your pad is there.
- **RG Rotate and RG CubeXX: the pause menu in the middle of the screen:** on the square screen the menu and the picture of your game now stand together in the middle of the height instead of at the top with an empty half below, and the picture has your game's own shape (a Game Boy Advance game is wide, a DS game tall) without black bars around it. It keeps that size on every row, also on an empty save slot.

### Added

- **Your start picture right away, with your handheld's name:** on pocket-ui's SD card images the start picture now lights up seconds earlier, straight from the card while the system is still starting, and it names your handheld under the logo, so the start goes from the first picture to your shelf in one calm step. On the RG Rotate the picture follows the swivel, so it stands upright whether you start it open or turned.
- **Settings › Games › Emulators: every console's emulator in one list:** each console with games shows what plays it now ("Default · mGBA on pocket-core" until you choose), and A opens its Runs on to change it. A card with both `megadrive` and `genesis` folders gets a row for each. On pocket-ui for Android the list starts with the pause menu in emulator apps. START on a console page and X on a game, then START still work too. **Screenshots** moved to Settings › Screen & sound.
- **Save backup on your Android handheld's shelf too:** pocket-ui for Android now has Settings › System › Save backup in the Handheld view, not only in the Mobile view. **Export saves** puts the saves and save states of every game you play in pocket-ui into one file wherever you choose (apps like DuckStation or Dolphin keep their own), and **Import saves** brings them back, asking first before it replaces saves you already have. Handy before you remove the app or move to another handheld.
- **Continue straight from your Android launcher:** pocket-ui for Android has a **Continue** widget with your last game in its own case, one tap from play, and a long press on its icon lists your last four games. A Quick Settings tile starts the last game too, and never names it while the device is locked.
- **pocket-ui on your TV:** pocket-ui for Android now runs on Android TV and Google TV boxes with a 64-bit chip. It sits in the TV's apps row with its own banner and opens on your shelf, Cabinet and all. The arrows and OK move through every page, Back goes back, and holding OK shows **More actions** with everything the page offers on buttons a remote doesn't have, like Settings, Details and Quick settings. Pages keep clear of the TV's edges, small text is a little larger for the sofa, and the TV's remote keeps the volume. A paired controller works on every page and in every game.
- **Real spines for disc games:** with ScreenScraper on, your PlayStation 1 and 2, PSP, Saturn, Sega CD, Dreamcast, GameCube and Wii shelves now get real spines, box backs, disc labels and descriptions right alongside your cartridges. pocket-ui reads the serial straight off the disc in a blink without scanning the whole file (from `.iso`, `.bin`/`.cue`, `.chd`, `.cso`, `.pbp`, `.gdi`, `.rvz`, `.wbfs` and more), so even a file named `SLUS_209.46.chd` finds the right game. Discs without a serial are looked up by name. Art is kept only when the match is certain, so any disc ScreenScraper can't place keeps its clean painted spine.

### Fixed

- Starting a game shows the Neo Geo, Atari Lynx, WonderSwan, Neo Geo Pocket Color, Game Boy Color and Game Gear in their real colours and without the white outline, grey patches or leftover lettering, and the Neo Geo's cartridge goes into its slot; the Game Gear's and DS's screens light up inside the glass only. A PS2's or Xbox's disc is laid onto the open tray from above, and the Game Boy Advance's light is green, as on the real one.
- **pocket-ui for Android: save backups and saved copies stay whole:** a backup that was cut off while it was written (for example when the app closed during the export) is now refused as a whole, so it never replaces the saves of a game you already have. Saved copies in a folder two devices share are finished only when the folder holds exactly what this device wrote, and your settings, recents and play time reach the storage before Android sends the app to the background.
- **Backup & reset keeps every save, and a restore never leaves a half file:** Settings › System › Backup & reset now also takes your PSP game saves, Dreamcast memory cards and, on pocket-ui beta for dArkOS, the saves in its own saves folder. A restore writes each save completely to the card before it replaces the one you have, puts a PSP save back whole or not at all, and says so when a file could not be written. A cartridge clock that could not be read is kept as it is, and the save history of a game you just quit stays on the card through a power cut.
- Starting a PlayStation, Saturn or Dreamcast game: the console's open lid stands on top of the console, as on the real one, instead of looking as if it stood behind it, and it is one solid lid while it opens and shuts (it no longer splits into two plates or turns into a dotted line). Consoles with a lid, tray or door light up when it has shut, not while it still moves.
- **Switching off waits for your game to save:** when you switch off from the power menu and the game has not saved and quit yet, the handheld now stays on with your game and asks you to save first, instead of switching off anyway. An empty battery or a hot handheld still switches off safely after a short wait.
- **TrimUI Brick: a start that shows no picture finds its way back:** if pocket-ui stays dark after starting, the Brick first tries again without the graphics chip and then falls back to the safe start, instead of waiting on a black screen. A version only counts as working once it has shown its first picture.
- **Updates from the card keep your own files:** installing an update you unpacked on the card now removes only the update's own files afterwards, so saves or other files you put in the same folder stay where they are.
- **TrimUI Brick Pro: the lights go out:** the stick rings, shoulders and F key lights no longer stay lit from the start. Settings › Controls › Lights & buttons now has **Lights** on the Brick Pro too: Off (the default, also after a restart and when it wakes), a colour with its brightness, or Battery & charging, for all its lights together.
- **Android: the pause menu opens over PS2 and GameCube apps on handhelds with an overlay:** on handhelds whose own control app shows a small overlay as a game starts (the RG556's Control Center), HOME and SELECT + START now open pocket-ui's pause menu over NetherSX2, ARMSX2 and Dolphin, and its Save and Load reach the game again.
- **Android: SELECT + START on the shelf does something:** holding SELECT + START for a second in the Handheld view now asks **Restart pocket-ui?** with **Cancel**, **Restart pocket-ui** and **Report a problem**, as the Linux handhelds offer a way out. Before, nothing happened.
- **pocket-ui for Android: switching to the Mobile view keeps your setup:** Settings › System › View no longer runs the first start again in the Mobile view. Your language, look, light or dark mode and animations carry over, so you only need to pick your games folder again for Android.
- **pocket-ui for Android: pressing A through the first start stays in pocket-ui:** "Your handheld" now opens on Next, so A won't open Android's Home app question by accident. Press Up for "Start on the shelf" whenever you want it.
- **pocket-ui for Android: A on the shelf is yours again:** the "newer pocket-ui is ready" card no longer installs on A. A plays as usual, B closes the card, and you can install the update any time in Settings › System › Updates.
- **Cabinet: Up to Continue lands on your last game:** moving up or down onto the Continue shelf now picks the game you played last instead of Just Play, so A continues it. Just Play is one step left.
- **pocket-ui for Android: clear ways to reach us on untested handhelds:** on handhelds we haven't tested yet, the welcome screen now points you to Settings › Help & tools › Report a problem.
- **Wide screens show whole values in Settings:** on the RG556 and other 1920 px screens, values like "0.8.1-android.1 available" on Updates are no longer cut short with most of the row empty.
- **Look up again clears ScreenScraper's pictures too:** **Wrong pictures? Look up again** on a game's card now also removes the spine, box back, label and description ScreenScraper brought for it, and with ScreenScraper on they are fetched fresh right away, so a wrong match never sticks.
- **pocket-ui for Android: Report a problem and hidden games in the Handheld view:** Settings › Help & tools › Report a problem now shares or copies a report from the Handheld view too, as the Mobile view always could, and Settings › System › Storage › Hidden games brings back the games you hid from the shelf there.
- **pocket-ui for Android: storage texts name your device, not an SD card:** when your phone or handheld is nearly full, the notice on the shelf now says so and points to Android's storage settings. Hidden games whose file is gone say "file not found".
- **pocket-ui for Android: smoother menus and touch controls on phones:** the Mobile view's pages now scroll smoothly on slower phones too, where they could drop to a few pictures a second, and pressing the on-screen buttons in a game takes less work for the phone.
- **RG Rotate: quitting a DS game no longer ends in a crash:** quitting Mario Kart DS with a save could make the game crash after the save was already written; it now closes cleanly every time, and your save and Continue stay exactly as before.
- **pocket-ui for Android: saves coming back after a reinstall are never lost to a game you start at the same time:** while pocket-ui brings your saves back from your game folder, starting that game now waits a moment until they are in place (and asks you to try again in a moment if it takes longer), and a game that is already playing is left alone until you quit it. Before, the game could start without its save and its next save could replace the one that came back.
- **pocket-ui for Android: two games with the same file name keep their own Continue:** with `Tetris.gb` both on internal storage and on the SD card, the Handheld view's shelf, game card and Continue now show each copy's own moment and save slots instead of the first copy's for both. Nothing moves on your device: your moments stay where they are.
- **pocket-ui for Android: PlayStation 2 games open in NetherSX2 again:** a PS2 game set to play in NetherSX2 showed only its "Please insert a disc" screen. NetherSX2 now gets the game by its place in your folders when it has All files access, and when it can't open your folders the shelf says so and points to ARMSX2 on the game's Runs on page.
- **pocket-ui for Android: PlayStation games of several files open in DuckStation:** a `.cue` game with its `.bin` tracks or a `.m3u` disc list set to play in DuckStation now arrives with its place in your folders, so DuckStation finds every track. When DuckStation can't open your folders, the shelf tells you how to allow it.
- **pocket-ui for Android: a touch on the screen no longer lets go of your buttons:** on a handheld with buttons, or with a controller connected, touching the screen in a game used to drop every button you were holding and bring up the on-screen controls over the picture. Now a single touch changes nothing, a double tap brings the on-screen controls back when you want them, and on Nintendo DS every tap goes straight to the touch screen as the stylus. The pause menu's corner shows the battery again on Android, and games run a little lighter when no accessibility service like TalkBack is on.
- **pocket-ui for Android: saves stay safe when a backup is cut short:** importing a save backup with "use the backup's saves" now keeps your phone's saves until all of the backup's are in place, so closing the app or a crash halfway can no longer leave games without saves (an interrupted import finishes at the next start). Refreshing the copies in your games folder keeps the last whole copy until the new one is complete, so pulling the card or closing the app mid-copy no longer spoils the copy a reinstall brings back.
- **pocket-ui for Android: every setting you see does something:** On start, Controller setup, Kids mode, Curator's Pixel Path and Cozy extras' TV plays the game had no effect on Android, so they are no longer shown there. If Kids mode was on, it switches off and your full shelf returns; controllers pair in Android's own settings.
- **pocket-ui for Android finds your BIOS files:** the console pages, Add games and Game check now look in the `bios` (or `BIOS`) folder of every games folder, on the device and on the card, just like the player does. Before, they said "missing" even with the files in place.
- **pocket-ui for Android knows when it is offline:** it now checks your real Wi-Fi connection instead of assuming you are online, so box art downloads, RetroAchievements and game lookup know right away when you are offline.
- **pocket-ui for Android draws your handheld:** About and the first start show the Retroid handheld you have (Mini V2, Mini, Pocket 5, Pocket 6, Flip 2), and pocket-ui's own logo on other devices, instead of a Retroid Pocket Mini V2 on every device.
- **pocket-ui for Android: tapping Pause opens the pause menu and keeps it open:** with the touch controls in landscape, a tap on Pause in a game from the Handheld view could land on the menu that just opened, save the game and go straight back to it. The finger that opens the menu now only opens it.
- **pocket-ui for Android on 90, 120 and 144 Hz screens: games keep their speed and their sound:** a game made for 60 frames a second, like a SNES or Game Boy Advance game, now keeps its full speed on a screen that refreshes faster even when one of its frames takes longer than a refresh, instead of slowing down with crackling sound. A PAL game that is heavy for its handheld on pocket-ui OS keeps its speed the same way.
- **pocket-ui for Android keeps games on the fast cores of more phones:** on phones that hide their processor details from apps, the game now still runs on the big cores, as it already did on the Retroid Pocket Mini V2, so a light frame is no longer placed on a slow core where it could miss the screen's refresh.
- **pocket-ui for Android: steadier sound on phones:** when a game's sound runs dry once on a phone, pocket-ui now keeps a slightly larger sound reserve for the rest of that game, so a short hiccup no longer turns into crackling all game long. Phones that never run dry keep today's quick response.
- **pocket-ui for Android: no "shut down unexpectedly" after restarting your device:** the first start after a normal restart of the phone or handheld no longer says "The device shut down unexpectedly last time." Android switches the device off and on, so that notice only belongs to pocket-ui OS and the other handhelds pocket-ui runs.

## [0.8.2] - 2026-12-03

### Changed

- **RG556: Shadow of the Colossus runs smoother:** on pocket-ui OS for RG556 the game gets the per-game fix that ARMSX2 itself recommends, which holds it at a steady 30 fps instead of swinging between 30 and 60. The opening ran about a third faster in our test.
- **Arcade games show their real names:** FBNeo, MAME, Neo Geo and CPS sets named like `sf2ce.zip` or `dino.zip` now read "Street Fighter II': Champion Edition" and "Cadillacs and Dinosaurs" on the shelf, the spines, the game card, search and Continue, sorted by those names, once the arcade set list has been downloaded for their covers. Your gamelist's names still come first, and the files keep their names, so saves and play time stay put.
- **Running the first start again changes nothing by itself:** with Wi-Fi switched off, the Wi-Fi page starts on Continue so A keeps it off (a new device still starts on Turn on). On pocket-ui for Android, an app you chose for a system stays chosen on "Your games" even while it isn't installed, and the page says so instead of picking another app.
- **First start keeps your own cozy mix:** running the first start again with your own mix of cozy touches, "How cozy should it be?" now opens on a new **As now** row, so pressing A keeps every touch as you set it. Plain, Cozy and Everything are still one press up.
- **What's new cards keep things as they are:** every card that shows what is new after an update now starts on your current setting, so clicking through with A never switches anything on. Pick On yourself to try a feature.
- **RG Rotate and RG CubeXX: a better split in the pause menu:** on the square screen the menu's words are about half again as large and the paused game (and the save you pick under Save and Load) stands beside them at about half the screen's width, instead of a small box in the middle with an empty band below it. The line under the picture ("Played 42 min today") stays on one line in every language.
- **Shelves by series keep your consoles:** with Order set to By series, a series gets its own shelf once two or more of its games are on your Pocket, and every other game stays on its console's shelf (just Crazy Taxi stays a Dreamcast game) instead of a shared "One of a kind" shelf. Back to consoles in one press: Y on any series card (X on a series), or Settings › Look › Layout › Order. The update's "Shelves by series" card now starts on Off, so clicking through it with A keeps your consoles.
- **RG CubeXX: larger pages and keys:** on the RG CubeXX's square screen, Settings, the manual, the first start, quick settings, the pause menu and the power menu are drawn a good deal larger, and the keyboard's keys are taller, so they are easier to read and to tap.
- **Bigger TV on sharp screens:** on the RG556, the Retroid Pocket 5 and the Retroid Pocket Mini V2 the Cabinet's TV is now a good deal bigger, so the game on it is easy to make out. On every device a Game Boy Advance or PSP game's handheld now stands wider in the TV's place.
- **Bigger TV on the RG CubeXX:** in the Cabinet look the TV (and a handheld game's handheld in its place) now fills the room above the shelf much better wherever no console stands beside it, and the game box keeps more room from it at the right end of a full shelf.
- **Battery: the percent at a glance, an honest time on its page:** the power menu, the pause menu and the game card now show the charge in percent (and what a game uses an hour), and the time left lives on Settings › System › Battery, where it says what it is based on. On handhelds whose battery reports its current, like the RG556 and the Retroid Pocket Mini V2, that time now follows the draw of the last few minutes, so it catches up within about three minutes of starting a big game.
- **Cleaner release pages:** each release now lists only the downloads. The tiny files behind the optional anonymous device model and version count moved to one separate release, "pocket-ui anonymous usage counter (not a download)". What is sent stays the same, and the switch under Updates turns it off.

### Added

- **A stuck game no longer spoils Continue:** when a game hangs inside its emulator (the picture stands still and no button does anything), Quit now keeps your last good moment instead of saving the hang, and the shelf tells you so. This covers games on pocket-ui's own host (pocket-ui OS, the TrimUI Brick and Smart Pro, pocket-ui beta for dArkOS) and PS2 games on ARMSX2. Games on pocket-ui's own host, PS2, GameCube, Wii and 3DS also keep the moment before their last Quit under **Load › Previous quit** in the pause menu, one step back for any Continue that went wrong.
- **Cartridge mode:** put a single game on your second card and play it like a cartridge. Switch on Settings › System › Cartridge mode, and the handheld starts that game right away when you power on (from your last moment when it has one), and Save & power off in the pause menu saves and switches it off. Shelf in the pause menu, or holding any button at power on, takes you to your shelf instead. On pocket-ui OS for Anbernic H700, R36S and RK3566 handhelds with a second card slot; off unless you switch it on.
- **Options for Model 3 games on Supermodel:** on pocket-ui OS, Sega Model 3 games get Renderer (Legacy, New), Widescreen (Off, On, With backgrounds), Stretch and CPU clock in the pause menu and on This game, applied the next time the game starts.
- **armGBA to choose for Game Boy, Game Boy Color and Game Boy Advance:** pick **pocket-core · armGBA** under Runs on for a whole console or for one game, with the full pause menu: Continue, save slots with pictures, Earlier, cheats, achievements and fast-forward. Your in-game save comes along when you change cores, and your saved moments stay with the core that made them, so going back brings them back. gpSP, mGBA and Gambatte stay the defaults. armGBA comes with pocket-ui OS, the TrimUI Brick and Smart Pro, pocket-ui beta for dArkOS and pocket-ui for Android.

### Fixed

- **pocket-ui for Android on square screens: the paused game stays in place behind the pause menu:** on a 720x720 screen like the RG Rotate's, the darkened game behind the pause menu and Options now fills the spot where it stood in play, instead of a small copy in the top left corner.
- **Quick settings and the power menu work over a notice:** with a notice on the shelf, HOME's quick settings and the power menu now keep their own A and B. Before, A on Sleep or B to close the panel only closed the notice hidden behind them (under the update notice, A even opened Updates). The notice is still there when the panel closes.
- **pocket-ui for Android: running the first start again asks for no Home app and assigns no apps by itself:** Your handheld now opens on Next, so A no longer brings up Android's Home app question, and emulator apps found since the first start are only taken when you switch that row on in Your games.
- **TrimUI Brick: Game check and the PC Engine CD BIOS agree:** Game check no longer says all is well with only `syscard2.pce`, `syscard1.pce` or `gexpress.pce` on the Brick, where PC Engine CD games start with `syscard3.pce` alone; it names that file as missing. A notice about a missing BIOS file also no longer says "To report it, hold SELECT + START", which is for unexpected failures.
- **Lines no longer run into each other on square screens:** on the RG Rotate and the RG CubeXX (720x720) at Large text, Chinese, Japanese, Korean and Vietnamese lines keep apart on Updates, the ports steps, Add games, the What's new cards, the starter pack and Sync's conflicts page, and the Vietnamese pause line does too on 1240x1080 screens.
- **PC streaming address readable on square screens:** on the RG Rotate and the RG CubeXX (720x720) the line under the keyboard when you type your PC's address ("Leave it empty to let Moonlight look for the PC on the network.") now stands under the keys instead of over the bottom row.
- **Status lines readable on square screens in Chinese, Korean and Vietnamese:** on the RG Rotate and the RG CubeXX (720x720) the state under "Status" on the Tailscale, RetroAchievements, RomM and Sync pages no longer runs into its label at Large text (and in Vietnamese at Normal text too).
- **A message no longer sits over a wrong hint:** while a message is up on the shelf, A and B answer it, so the hint bar under it (which said "A Play") now steps aside until you close it, as it does for a short note.
- **Covers for arcade games:** FBNeo, MAME, Neo Geo and CPS sets named like `sf2ce.zip` or `mslug.zip` now get their box art, screenshots and title screens from the free picture collection under the game's full title, and ScreenScraper finds them by their set name. Arcade look-ups that ScreenScraper doesn't know stop after a few misses and never use more than half of its daily allowance for unknown games, so your other consoles still get their pictures that day.
- **Screen frames right up to the picture on square screens:** on the RG Rotate and the RG CubeXX (720x720) a Game Boy Advance game at its exact 3x size fills the whole width, and its screen frame now reaches right up to the picture instead of leaving a dark strip above and below it; the power light sits on the frame's body. The same goes for stacked Nintendo DS screens, PSP games scaled to fit, PlayStation games in the CRT frame on widescreen handhelds, and Game Boy and WonderSwan games on 1280x720 screens.
- **A ScreenScraper sign-in that didn't work says so:** when ScreenScraper doesn't accept your name or password, Settings › Games › Box art & downloads keeps saying so until you sign in again, and the shelf shows "ScreenScraper: sign-in failed" instead of "Spines: more tomorrow". Fix the name or password and sign in again, and the real spines, labels and box backs start coming; or switch ScreenScraper Off and On again to go on as a guest, and the message is gone.
- **Clearer PortMaster errors:** when a PortMaster game can't be installed, pocket-ui now says what to do instead of a raw line like "Error null": "Download didn't finish. Check Wi-Fi and try again." when the connection dropped, or "PortMaster couldn't finish. Try again." otherwise. The details go to the log for Report a problem.
- **The right clock on a fresh card:** on pocket-ui OS the first start now asks for your time zone, or takes it from your Wi-Fi country, instead of quietly keeping New York, the zone every fresh card comes with. Handhelds you already set up keep their zone and see no new question.
- **Full graphics speed from the first start:** on pocket-ui OS the first start on a fresh card no longer holds the graphics chip of the RG Rotate, the H700 and RK3566 handhelds below its normal speed until the next restart. The Retroid Pocket 5, Mini and Flip 2 keep their safe stock clock as before.
- **Keep playing while you save:** on pocket-ui OS, saving to a slot in N64, PSP and other games with big save states now happens alongside the game, so the action and the sound keep going while the save goes to the card. "Saved to slot" appears once it is safely there, and Loading right after saving loads the new save.
- **PlayStation games on DuckStation start right into the game:** DuckStation no longer opens its setup wizard on the first start. On handhelds with 1 GB of memory, like the RG35XX Plus, the PlayStation Options offer the Software renderer at 1x, the setting that runs smoothly there. Show FPS rows now read Off for any older saved value.
- **PS2, GameCube, Wii and 3DS Options:** Right on "Advanced…" opens the emulator's own menu, as A does and as on every row with a "›".
- **PS Vita on Vita3K+:** with ROCKNIX 20261201, where Vita3K+ is the PS Vita default, pocket-ui finds the running game again: its performance profile applies and Quit closes it the clean way.
- **One game at a time:** a second game no longer starts beside one still running, so a standalone emulator's resume always talks to its own game.
- **Loading right after saving:** on pocket-ui OS a Load no longer holds the game while the moment it replaces is written to the card (on the TrimUI Brick up to 14 seconds for a PSP game). That moment is still kept first, so Load → Before load always brings it back.
- **Brightness on the RG556 with pocket-ui OS:** while the RG556 runs without a backlight driver, Settings and Quick settings no longer show a brightness slider that does nothing. The software dim shortcut still works.
- **Your battery saves stay whole when another emulator takes over:** a game's save file written by another emulator in a bigger size (like gpSP's Game Boy Advance saves, played on in mGBA or armGBA) now keeps every byte past what the new emulator uses, on pocket-ui OS and on Android alike.
- **`.7z` games on the shelf on Android and the TrimUI Brick:** a Game Boy Advance, Game Boy, NES, SNES or other cartridge game packed as `.7z` now shows on the shelf of pocket-ui for Android's Handheld view and of the TrimUI Brick like a `.zip`, instead of being left out and counted under "Some game files can't be read".

## [0.8.1] - 2026-11-30

### Added

- **Game rumble for every game:** one switch turns rumble off (or on again) in all supported games at once, under Settings › Controls › Game rumble. Off wins over every game's own Rumble choice, and it reaches PlayStation 2 (ARMSX2) and GameCube and Wii (Dolphin) games as well: their pause menu Options now have the Game rumble row.
- **PSP in pocket-ui's own player on more handhelds:** PSP games on Anbernic H700 handhelds (RG35XX, RG28XX, RG34XX, RG40XX) and RK3566 handhelds now start in pocket-ui's built-in PSP player, with the pause menu, save slots and Continue, as on the bigger handhelds. Standalone PPSSPP is still one choice away in Runs on, and a game or console you already set to it keeps it. On the R36S, PSP games keep starting in standalone PPSSPP, now with pocket-ui's Options, and the built-in player is one choice away in Runs on.
- **Options for PSP games on PPSSPP:** PSP games running on PPSSPP on its own now have pocket-ui's Options in the pause menu and on the game's This game page: Resolution, Frame skip (Off, When slow, Skip 1, Skip 2), Screen scaling (Aspect, Fullscreen, Integer), Show FPS and CPU clock, kept for each game and applied the next time the game starts.
- **Options for PlayStation, N64 and Dreamcast games on their own emulators:** games on DuckStation, Mupen64Plus or Flycast (chosen under Runs on) now have pocket-ui's Options too, in the pause menu and on This game: DuckStation's Renderer, Resolution, Aspect ratio and Show FPS; Mupen64Plus's Video plugin, Resolution, Aspect ratio and Show FPS; Flycast's Resolution, Widescreen, Frame skip and Show FPS. Kept for each game, applied the next time the game starts.
- **Options for melonDS, Gopher64 and xemu games too:** melonDS for DS (Renderer, Resolution, Screen sizes, Layout, Swap screens), Gopher64 for N64 (Resolution, Integer scaling, Widescreen, CRT filter, N64 overclock) and xemu for Xbox (Resolution, Aspect ratio, Screen fit, Show FPS) now have pocket-ui's Options in the pause menu and on This game, applied the next time the game starts.
- **Options for DSperate on its own:** DS games set to DSperate (the standalone one) under Runs on get Frame skip, Integer scaling, Smooth scaling and Anti-aliasing, applied the next time the game starts.
- **Delete a game from its box:** press X on the game box for More, with Details, Note, Hide from the shelf and Delete from the card in one short list. Delete still asks twice and keeps your saves unless you choose otherwise.
- **Brightness in your games on Android:** hold START or HOME and press Vol+ or Vol- to change the brightness while you play, just like on pocket-ui OS. Back on the shelf, the brightness carries on from where you left it in the game.
- **Your Android screenshots in the gallery:** screenshots taken from the pause menu's Options now show up in Settings › Games › Screenshots under their console and game, and the game card counts them.
- **Quick manual:** a new two-minute page at the top of the manual on your handheld covers adding games, the buttons, saving and Continue, box art and updates.
- **Older saves (automatic in-game save history):** on ROCKNIX and TrimUI Brick, pocket-ui now automatically keeps older versions of in-game battery saves (`.srm` / `.sav` and paired cartridge clocks `.rtc`) in the background whenever a game overwrites them (up to 10 per game, 64 MB total, oldest removed first, local only and never synced). Open a game's card → **More** → **Older saves** to restore an earlier save after two A presses; your current save is backed up at the top of the list first so every restore can be undone. Settings → System → **Storage** shows the space used by Older saves (never cleared by Storage clean-ups).

- **Power menu with the power key alone:** in the open Sleep & power menu, a short press on Power moves to the next entry and holding it runs the selected one ("Let go to confirm"), so you can restart or switch off even when the D-pad doesn't answer. This works where pocket-ui owns the power key: pocket-ui OS, the TrimUI Brick's own card and pocket-ui beta for dArkOS.
- **MiniLoong Pocket 1 (beta):** pocket-ui installs on the MiniLoong Pocket 1 running AURKNIX, a ROCKNIX fork for it, and pocket-ui beta for dArkOS runs on it too, turned to its landscape screen. Nobody has played pocket-ui on a MiniLoong Pocket 1 yet, so the first start says so.
- **Anonymous handheld count:** pocket-ui counts handhelds anonymously: only the device model (on Android a coarse chip class and memory size) and the pocket-ui version, at most once a day, with no ID and no game data. Switch it off under Settings › System › Updates.

### Fixed

- **D-pad directions with InputPlumber:** on handhelds where ROCKNIX shows the built-in pad as an Xbox 360 controller, up, down, left and right no longer come out reversed in pocket-ui's menus and button test, and in games that take their controls from pocket-ui.
- **PortMaster games keep their files on the TrimUI Brick:** after Rockbox (and any game that links one of its folders the same way) ended, cleaning up could delete that game's own folder on the card, settings included. Cleanup now releases everything a game linked or mounted before it tidies up, and never reaches into those folders.
- **Sound in PortMaster games on the TrimUI Brick:** ports now play their music and sound effects. Before, every port started silent because pocket-ui's own sounds already held the Brick's sound chip.
- **More PortMaster games start on the TrimUI Brick:** Love2D games (like Mr. Rescue), GameMaker games that PortMaster patches on their first start (like 6 Feet Under) and games that need newer picture libraries now start. Your next game install fetches the few missing helper libraries (about 6 MB, once).
- **PortMaster games the TrimUI Brick can run:** the catalogue no longer offers games that need a desktop compositor (Westonpack) or RetroArch (like 2048 and Quake). On the Brick they could not start.
- **Accidental double-presses when deleting a game:** the Delete from the card sheet now waits half a second after opening and after the first confirm before accepting A, so a bouncing button can't delete a game by mistake. B still cancels right away.
- **Smoother PSP on the TrimUI Brick:** PPSSPP now starts with Frameskip off at 480x272 instead of skipping every second frame (measured on GTA: Chinatown Wars at full 30 fps with cleaner audio). You can still turn Frameskip on per game in Options › Emulator.
- **Game details header on the TrimUI Brick:** long game titles on the Details page no longer push the console and year line into the play status line, in both Normal and Large text.
- **Time on the TrimUI Brick's own card:** Settings › System shows Time again, so you can set your time zone and clock right on the Brick.
- **RetroArch from the Play Store on Android:** when your RetroArch can't open games from your folders, the shelf now tells you how to fix it (All files access, or RetroArch from retroarch.com) instead of a black screen.
- **More emulator apps on Android:** ARMSX2 nightly, NetherSX2-Turnip and AzaharPlus are now offered for PS2 and 3DS games.
- **PSP games at normal speed on ROCKNIX:** 30 fps PSP games no longer run too fast on ROCKNIX handhelds whose RetroArch config turns on PPSSPP frameskip or disables frame duplication. Resetting an emulator option back to its default in Options → Emulator also stays saved across restarts when RetroArch had a different setting for it.
- **Closing N64 games:** returning to the shelf after closing an N64 game now stays smooth without a brief stutter on Mali handhelds.
- **Web companion with a USB Wi-Fi adapter:** on a handheld without built-in Wi-Fi, the web companion now opens on the USB Wi-Fi adapter the Wi-Fi page connects with, so your browser at home reaches it there too.
- **Clear message when a graphics driver is missing:** when pocket-core reports that a game can't start because the handheld has no graphics driver for it yet, pocket-ui no longer retries with another emulator and tells you on the shelf that the graphics driver is missing and your game is fine, instead of suggesting a corrupt ROM.
- **First start by touch:** on "How cozy should it be?" a tap on Plain or Everything now picks it, and a second tap finishes with it. Before, only the preselected level could be taken by touch.
- **Android pause menu over other emulators:** Emulator's own menu opens the emulator's menu again (for example Dolphin's). Before, it did nothing.
- **Back to your Dolphin game on Android:** after Back to the shelf, Play on the same game brings it back in Dolphin where you left it. Before, Dolphin's game list opened over the running game.
- **Android extras after removing root:** once root is gone from the handheld, the pause menu over other emulators stops offering Save state and Load state, and Check root asks again. Before, the buttons stayed and did nothing.
- **Android extras, Take back:** taking the ADB grant back no longer switches off settings you set in Android yourself, like the developer option Stay awake. pocket-ui puts back only what it changed, as Android had it before. If Android refuses to put one back, the grant stays and the row says why. Stay awake while charging now reads On for any charger Android keeps the screen on for.
- **Continue after the app was closed in a game on Android:** when Android ended pocket-ui while a game ran (an update, a crash, the battery), the Handheld view now keeps that game on Continue with the play time it had, also after the next update; before, the game could drop off the shelf, and the hours until the next start (the device switched off included) were added to its play time. Time added that way before this version stays in the total.
- **Game rumble on Android:** Settings › Controls › Game rumble now shows on Android too, and switching it off really turns rumble off in every game you start.
- **A Tour that fits your handheld:** the Settings card and the Tour's pictures now show only rows your handheld really has, so Android and dArkOS no longer see Tailscale, SSH or Sync, and the Big text picture names the Style row as Settings does.
- **Stick lights only where they light up:** on dArkOS and on the R36S, Settings and the Tour leave out the stick light controls, since those handhelds have no stick lights for pocket-ui to drive.
- **First start on dArkOS and inside another system on TrimUI handhelds:** setup now goes from the welcome straight to your games, since Wi-Fi and the clock are set in the host system there.
- **Quick settings on dArkOS and inside another system:** the Wi-Fi and Bluetooth switches are left out where the host system runs the radios, so every switch in Quick settings does what it says.
- **Web companion on dArkOS:** the Upload tab is gone there, since the games and BIOS folders are read only in the port. Saves still download from the Saves tab, and a game's page still puts a save back.
- **Quieter on your network:** pocket-ui OS no longer sends ROCKNIX install statistics (your handheld's ID and model, once per start) and closes two network services you don't need. File sharing works as before: connect with the address shown in Add games.
- **Power key on ROCKNIX handhelds with standby switched off:** holding Power no longer freezes every button. ROCKNIX's own fake standby now stays out of the way while pocket-ui handles the power key.
- **TrimUI Brick that can't go to sleep:** when standby fails, the Brick turns its screen back on, keeps a running game in its pause menu and tells you "Sleep failed. Still on." instead of staying dark while it runs.

## [0.8.0] - 2026-11-28

### Added

- **New languages:** pocket-ui's menus now speak Simplified Chinese (简体中文), Vietnamese (Tiếng Việt) and Japanese (日本語). Pick one under Settings → System → Language or on the Welcome page; a system or phone in that language starts in it. The letters come from pocket-ui's own fonts (pixel letters in Retro), on every handheld, TrimUI Brick and pocket-ui for Android included.
- **Shelves by series:** set Settings › Look › Layout › Order to By series and Home lines up your games by series instead of by console: Zelda, Mario, Sonic, Final Fantasy and every other series of yours on its own shelf, all its games from every console in release order, each in its own console's case. Games of no series stand together under One of a kind. X on a series opens its series card: who made it, since when, how many main games there are and how many you own, the key games, and a short history for 58 of the biggest series. Works in Shelf, Split and Cabinet, fully offline. In the Shelf look a series' cover is a small stack of its games' own boxes (the best-known games first).
- **Reset battery reading:** on the R36S, R36XX and other handhelds with the RK817 power chip, Settings → System → Battery has X: Reset reading. It fixes a battery that always shows the wrong level, like 0% while it is full. The handheld switches off; switch it on again and charge it until it is full once, and the percentage is right again.
- **One shelf per console, whatever its region:** Mega Drive and Genesis, SNES and Super Famicom, NES and Famicom, PC Engine and TurboGrafx-16 and their CD add-ons (PC Engine CD and TurboGrafx-CD, Mega-CD and Sega CD) now share one shelf, even when your games sit in different folders like `megadrive` and `genesis`. Nothing moves on your SD card: saves, states, play time, favourites, covers and notes stay with each game, and every game still starts with the emulator of its folder.
- **Real spines from ScreenScraper:** switch on Settings › Games › Box art & downloads › ScreenScraper and your games stand on the shelf with their real box spines, whole, just as printed on the box. Box backs and cartridge labels download too, and game cards get a description in your language, the facts they lacked (genre, players, developer, publisher, release years, rating) and a title screen and screenshot where they had none. No account needed; sign in with a free screenscraper.fr account (X) for a higher daily limit. Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0).
- **Real game manuals from ScreenScraper:** with ScreenScraper on, games it has the original manual of get a Game manual row on their Details page. Read it page by page with L1/R1, zoom in with A and look around with the D-pad, in your language where there is one. It downloads the first time you open it and stays on your card after that.
- **Real labels and box backs:** with ScreenScraper on, SNES, N64, NES, Game Boy and GBA cartridges and more now carry their real label, in the game box and on the way into the console. Switch on Real box backs and flipping the box shows the real back first, with the description and facts below it. Too small to read on your handheld? R2 zooms in and the D-pad moves around. Real spines, Real labels, Real box backs and Real manuals each have their own row under ScreenScraper. Games without these pictures look as before.
- **Pick the console's name:** under Settings › Look › Cozy extras, choose Mega Drive or Genesis, SNES, SNES with the US console or Super Famicom, NES or Famicom, PC Engine or TurboGrafx-16. In English with an American time zone it starts as Genesis, SNES with the US console, TurboGrafx-16 and Sega CD; everywhere else as Mega Drive, SNES, PC Engine and Mega-CD.
- **Dreamcast in widescreen** (Options → Picture → Widescreen): Off, Patch or Hack. Patch uses Flycast's widescreen patch made for the game (Sonic Adventure, Crazy Taxi, Soulcalibur and many more), Hack draws every 3D game wider. Saved per console or per game, also in pocket-ui for Android and the pocket-ui beta for dArkOS.

- **Android: low battery as on the handhelds:** at 5% a line over the game warns you, and at 2% the game is saved and you are back on the shelf, ready to go on once you charge. On the charger nothing happens.
- **Android extras (Android, optional):** Settings › System › Android extras lets you give pocket-ui more of Android, step by step and only if you want. Its Pause menu in other emulators switch (turned on at Android's accessibility page, no computer, ADB, Shizuku or root needed) makes HOME or SELECT + START open pocket-ui's pause menu over games in other emulator apps like ARMSX2, Dolphin, Azahar or PPSSPP, with Back to the shelf and the emulator's own menu. On Android 13 and newer, Shizuku or root add Save state and Load state to it: on Android 14 and newer the key goes only to the emulator; on Android 13 pocket-ui checks that the emulator is in front, but in rare cases another app can get the key. A line tells you Saved once pocket-ui sees a new or changed save state file (it can't tell which game or slot). With a one-time ADB grant, Shizuku or root, pop-up notifications, Android's animations and the screen going dark while charging can be switched off for the whole device. The page shows your level, walks you through Shizuku with its code and lets you take the grant back. Nothing changes until you set it up.
- **Android: run in background, the normal way:** Settings › System › Run in background asks Android once (its own question, no USB debugging) to leave pocket-ui off battery optimisation, so it keeps working in the background, like a download with the screen off. A on On opens pocket-ui's App info to set it back.
- **Android: From the start:** in the pause menu of a game started from the Handheld view, Load has a last stop after your slots, From the start, as on the handhelds: the game begins again from power-on. Your saves, the in-game save and the cartridge clock stay, and the moment you'd continue from stays until the next Save & quit. Not in Hardcore.
- **Android: the screen stays on while something downloads:** while an update, the starter pack, a system or a RomM game downloads, the screen no longer goes dark halfway, so you see it finish.

### Changed

- **Real box pictures in the first start:** Your games has a ScreenScraper switch under Box art (Off until you switch it on, no account needed).
- **Start on the shelf (pocket-ui for Android):** right after Your games, the first start offers to make pocket-ui your Home app: your handheld starts on the shelf, and Home in a game opens its pause menu. It stays off until you switch it on, and Android asks first.
- **Shelves by series in the first start:** the look step has Order beside the layout's name: By console (as before) or By series.
- **New in this version for 0.8.0:** after the update from 0.7, a card introduces Real box pictures from ScreenScraper and what it sends (only while it is on: each game's checksum, size and file name, as a guest unless you sign in). You tick each kind on its own (Real spines, Real labels, Real box backs, Real manuals) and see a real example of each beside the list, from the free Game Boy game Tobu Tobu Girl. START turns it on with the kinds ticked; B (Not now) leaves it off, and nothing is sent before START. A second card offers Shelves by series. A new first start doesn't show them again: it asks on its own steps.
- **Android starts like pocket-ui OS:** the app opens on the pocket-ui cartridge and wordmark on black, the same picture as the handhelds' start, and the shelf fades in, instead of the app icon on brown.
- **Android: pocket-ui's own pages instead of Android dialogs:** "Read your games" (the files access the Handheld view needs) is now a pocket-ui page with A to allow and X for the Mobile view (both can be tapped, as can every step of the first start), and a game from the Handheld view that can't start takes you straight back to the shelf, which says why.
- **Android: wake up into your game:** press the power button in a game and press it again: the game goes on where you were, as on pocket-ui OS, instead of waiting in the pause menu. Without a PIN, pattern or password on the lock screen it comes back straight away. A pause menu you had open stays open.
- **Android: your volume, pocket-ui's bar:** on Android handhelds the volume buttons now show pocket-ui's own level bar at the top, on the shelf and in a game, instead of Android's volume panel, as on pocket-ui OS. On the shelf, HOME or START held with a volume button sets the brightness.
- **Smoother N64 on the TrimUI Brick:** Mupen64Plus-Next now draws on two CPU cores at the N64's own 320×240 and no longer copies every picture back into console memory, so busy scenes run much smoother and the black frame around the picture stays clean. Prefer the sharper 640×480? Set Native Resolution Factor to 2x in Options › Emulator.
- **Uploads find the right folder:** the web companion and Send from your phone no longer ask "Mega Drive or Genesis?". A game goes into the main folder (`megadrive`, `snes`, `nes`, `pcengine`), or into the other one when only that is on your card. In the web companion an `.md` or `.sfc` file no longer asks about the hacks folder either.

- **Cleaner game names:** release numbers from old scene sets no longer show in front of a name ("0902 - MegaMan & Bass" and "1572-Super Metroid" read "MegaMan & Bass" and "Super Metroid"), and neither do versions like "4.5.3" at the end or underscores. Titles with numbers keep them ("1943 - The Battle of Midway", "2048", "007 - GoldenEye"). Your files keep their names, so saves and states stay where they are.
- **No more quiet emulator switches:** when the emulator you picked under Runs on, or the usual one, isn't on your handheld, the game still starts and a short line says what plays instead, for example "gpSP isn't available here, so this game plays with mGBA." This covers Saturn without a Saturn BIOS (the line also says that a Saturn BIOS in `roms/bios` brings pocket-core and its full pause menu), PICO-8 carts without the official player, Game Boy Advance on H700 without gpSP and a saved Mode 7 HD without bsnes-hd. pocket-core shows the line over the game's first seconds; for RetroArch and the other emulators a card on the shelf says it once per session.

### Fixed

- **Android game playback:** the built-in PSP, N64, Dreamcast and Saturn players draw hardware-rendered pictures directly from GPU textures. Pause, save previews and screenshots still use the game picture. The Android player applies its CPU placement before PPSSPP's first frame so its emulation thread can inherit the placement.

- **Android pause menu pictures in shape:** NES games (Nestopia) no longer show a squashed picture in the pause menu: the game and slot pictures keep the shape the game is shown at.
- **Android short note over the game:** the lines of the short note over the game (for example after a PSP moment that couldn't be loaded) are separate sentences again instead of running together.
- **Multi-disc games with their discs in a folder:** a `.m3u` that lists its discs in a folder beside it (`Game/Disc 1.iso`) is one game on the shelf; the discs no longer show up as games of their own.
- **3DS games in Azahar on Android:** Azahar closes at once if a game comes before its first-start setup. When a game is back that soon, a note says to open Azahar once and finish its setup.
- **Android games in other emulator apps:** when Android couldn't open the emulator app, or pocket-ui couldn't write to the device's storage, you are back on the shelf with a note that says why instead of a shelf that waits.
- **Game manuals by touch:** on a touch screen, swipe sideways or tap the right or left half of the page to turn it. The buttons work as before.
- **Pause menu selection in the light appearance:** the selected row's pill has a dark rim, so it stands out on the light page.
- **Android pause menu in the light appearance:** in a game from the Handheld view with the light appearance, the words in the dark picture window (From the start, Empty, No picture, None yet) and the line under it were nearly invisible, and in the Barlow style so were the menu's rows. They now read clearly; the dark appearance is unchanged.
- **PS2 on Android with ARMSX2 from Google Play:** pocket-ui now finds ARMSX2 from the Play Store as well as the GitHub build, so a PS2 game starts in it. Before, it went to NetherSX2 when that was installed too, which said there was no disc.
- **Console boot screen on Android:** the Game Boy, Game Boy Color and Game Boy Advance boot files (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`) in `ROMs/bios` now reach the player, so Settings → Playing → Console boot screen shows the Nintendo logo there too. Before, the player turned them away and the game started without it.
- **Dreamcast BIOS on Android:** in the Handheld view, Dreamcast now finds `dc_boot.bin` and `dc_flash.bin` in `ROMs/bios` and in `ROMs/bios/dc`, where ROCKNIX keeps them, so a ROCKNIX card or folder copied to your Android handheld plays Dreamcast with its BIOS. Without one, Dreamcast still plays with Flycast's built-in replacement, as before.
- **Saturn and 3DS controls work again after a controller change:** when YabaSanshiro's or Azahar's saved controls belong to another controller than the one the game gets (on the Retroid Pocket Mini V2 and other handhelds where ROCKNIX passes the built-in pad on as a DualSense, or after a card moved from another handheld), no button worked in the game, Start neither. pocket-ui now moves those files into a `pocket-ui-controls-<time>` folder beside them before the start, ROCKNIX writes fresh ones, and the shelf says "Controls for Saturn were reset to match this controller." Controls you changed for the controller you play with stay.
- **Game check finds a game you have twice in other versions:** Same game twice now also lists another region or revision of a game, the old scene sets' numbered names ("0457-Chrono Trigger (US)" beside "Chrono Trigger (USA)"), "Zelda, The" beside "The Zelda", a zip beside the unpacked game and one game under two file names (by its checksum). Press A to hide the extra version. The version you have saves, save states, play time or a star for always stays, and two versions you played both stay; otherwise Europe or World stays before USA, then the newest revision. It also looks across both folders of a shared shelf: Sonic in genesis and in megadrive, or a game in snes and in sfc, is the same game twice. Hacks, fan translations, betas and Japanese releases stay games of their own, as do copies in a folder of their own.
- **Big games from Android phones:** large disc images (like a 1.6 GB PS2 game) now send from Chrome and other Android browsers, over the web companion's Upload tab and over Send from your phone. Files travel in pieces, a short Wi-Fi drop no longer ends the upload, and the page says what really happened if one fails: the connection dropped, the phone couldn't read the file, or the Pocket closed the page.
- **Big save states from Android phones:** putting a save or save state back in the web companion now sends in pieces too, so large states (like a PS2 state) go from Chrome on Android. A game that starts on the Pocket still ends it with nothing changed.
- **Volume on the RG35XX and other H700 handhelds (pocket-ui OS):** the speaker volume steps are even now: half volume is about 15 dB louder than before, full volume stays the same.
- **Dreamcast resolution on Android:** Options → Picture → Resolution 2x now takes effect in the Handheld view; before, Dreamcast games always drew at 640×480.
- **Mode 7 HD on every pocket-ui OS card:** the install packages, the card files and the updates now bring bsnes-hd along, as the manual promised, so HD and HD widescreen also work where the system has no bsnes-hd of its own.
- **Official PICO-8 found again:** an empty `aarch64` folder in `roms/pico-8` no longer hides `pico8_64` one level up, so carts start in the official PICO-8 instead of FAKE-08.
- **Manual:** the Systems table now lists the TrimUI Brick and Smart Pro cores (PicoDrive for Mega Drive, Master System and Game Gear, gpSP for Game Boy Advance, Yabause for Saturn) and the emulators of the smaller chips (H700, RK3566, RK3326: gpSP for Game Boy Advance on H700 and RK3326, RetroArch for N64 and Dreamcast, standalone PPSSPP for PSP, PlayStation 2 only on RK3566).

## [0.7.2] - 2026-11-25

### Fixed

- **Xbox games run on hakuX on pocket-ui OS** (Retroid Pocket Mini V2, Pocket 5 and other handhelds with Snapdragon 865 or 8 Gen 2): the update now brings the hakuX emulator (0.38.0, hakuX-lr by portare-ch) and sets it up on the first start, also after a fresh install.
- **A missing emulator gets a clear message:** if hakuX is missing, pocket-ui says so and tells you to install an update, instead of quietly starting a different emulator. On handhelds that are not strong enough for Xbox games, pocket-ui says so instead of starting the game. You can still choose xemu yourself under Runs on.
- **Retroid Pocket Mini V2 shows the right battery state:** it no longer shows "Charging" without a charger connected, and at a nearly empty battery it saves and switches off safely instead of trusting a wrong charging status.

## [0.7.1] - 2026-11-25

### Added

- **See what sleep uses:** Settings → Battery now shows what the last sleep used, such as "Last sleep: 3% in 7 h 40 min". It covers both deep sleep and screen-off idle time, and stays hidden if the charger was plugged in or sleep lasted under 30 minutes. Time asleep no longer counts toward a system's battery use.
- **Japanese and Chinese game names as written:** kana and kanji in game names are now drawn with pocket-ui's own fonts (the pixel font Fusion Pixel in Retro, Noto Sans SC in Barlow) on pocket-ui OS and TrimUI Brick, instead of being spelled out in Latin letters or left out (TrimUI Brick) or drawn in the system font. Handwritten tape labels print such names instead of cutting them to their digits.
- **pocket-ui beta for dArkOS: RetroArch games get the HOME shortcuts too:** HOME + R1 saves, HOME + L1 loads, HOME + R2 toggles fast-forward, hold HOME + L2 to rewind, HOME + A saves a screenshot into Screenshots and HOME + Y shows the FPS. HOME is the same key as in pocket-ui (F, or R3 and FN on the R36S family). Shortcuts you switch off stay off, and dArkOS's own RetroArch settings stay untouched.
- **Choose your own cover on Android** (pocket-ui for Android, Handheld view): a game's card now has **Choose cover…**, which opens Android's photo picker. Your picture becomes the game's box art right away, on the shelf, the case and the spine, and stays after a restart. **Reset to automatic** brings back the usual cover. PNG or JPEG up to 8 MB, no storage permission needed.
- **In-game volume indicator on Anbernic H700 handhelds** (RG35XX family, RG40XX, RG CubeXX, RG34XX, RG28XX): changing the volume during play now shows a small on-screen bar, matching ROCKNIX.
- **Experimental Anbernic RG Rotate detection:** pocket-ui now recognises the RG Rotate; rotating the screen turns the display accordingly and never puts the handheld to sleep.

### Changed

- **Battery time left that matches your handheld:** pocket-ui learns how your battery actually drains and bases "About … left" on that, on the Battery page and in the pause menu alike, instead of assuming every percent lasts equally long. On an RG35XX Plus at 40%, it estimated about 6 h where the old formula showed under 2 h 30 min, and the battery really lasted 6 h 10 min.
- **Smoother shelf scrolling on TrimUI Brick and R36S** (and all handhelds): shelf preparation now waits until the D-pad is released, and shelf wood grain is painted once per column instead of per pixel.

### Fixed

- **R36S beta card:** a wrong 0% battery reading no longer switches the handheld off every minute or two while the battery is still charged.
- **Small square screens on Android** (pocket-ui for Android): on a 720x720 handheld at Android's usual density the pages now fit. The folder page's button no longer covers its text, Licences and Report a problem show their whole text, and lists show four rows instead of two.
- **Square screens keep the system's turn** (pocket-ui for Android): with a built-in pad the app used to ask Android for landscape, which on a square panel turned the picture a quarter turn against the buttons. On a square screen the app, the Handheld view and games now follow the system's own rotation.
- **TrimUI Brick now switches off safely at low battery** (pocket-ui's own card): at 2 % on battery the game is saved and the Brick switches off, instead of running on until the battery is completely empty and the game in progress is lost.
- **Battery on the charger reads right** (seen on the RG35XX Plus): a handheld on the charger that says it is not charging (full, or a charge that stopped early) now shows Full or Plugged in, and those hours no longer count as time on battery in the battery estimates.
- **Korean numbers use a decimal point:** values such as watts and gigabytes read "2.3 W" in Korean instead of "2,3 W".
- Game Boy Advance, Super Nintendo and Game Boy boxes on the shelf now show their cover's colour on the spine, under the system's band at the top. Before, every one of them had the same white or grey spine, so a whole row looked white or grey.
- **Full speaker loudness on Anbernic H700 handhelds** (RG35XX family, RG40XX, RG CubeXX, RG34XX, RG28XX): pocket-ui OS now reaches the same speaker loudness at max volume as ROCKNIX.
- **R36S second card detection and refreshed card files:** the R36S beta card now recognises a wider range of second SD cards, including ext4 cards and stock cards with leftover ROCKNIX `roms/` folders, and confirmed app updates refresh installed image files on the card (including `games-card.sh`).
- **pocket-ui beta for dArkOS on RK3326 (R36S, R36XX and similar):** pocket-ui now draws to the screen without the step where it hung at startup on the R36XX: frames are written to the framebuffer directly instead of through a memory mapping and mode changes. Also a bounded framebuffer handoff with a longer startup wait, `FBIOBLANK` skipped on RK3326, and bounded display-bridge cleanup. Thanks to MasMan for reporting and testing.
- **Fresh update check on opening Updates** (ROCKNIX, TrimUI Brick, dArkOS): opening Settings → System → Updates now fetches the release list right away instead of showing an older cached version until the next automatic check.


## [0.7.0] - 2026-11-24

### Added

- **Korean menus:** pocket-ui now speaks Korean (한국어), drawn with its own Korean fonts. Pick it under Settings → System → Language or on the Welcome page; a Korean system or phone starts in it. On every handheld, TrimUI Brick and pocket-ui for Android included.
- **Korean game names stay Korean:** hangul is now drawn with pocket-ui's own Korean fonts (the pixel font Galmuri in Retro, Noto Sans KR in Barlow) on every handheld, TrimUI Brick and the Android app included, instead of being spelled out in Latin letters ("Jeldaui Jeonseol").
- **RetroArch games now share pocket-ui's HOME shortcuts** (pocket-ui OS): HOME + R1 saves, HOME + L1 loads, HOME + R2 toggles fast-forward, hold HOME + L2 to rewind, HOME + A saves a screenshot straight into Screenshots, and HOME + Y toggles the FPS counter. Any shortcut you switch off under Options → Shortcuts stays off in RetroArch too, and HOME + A no longer pauses RetroArch on RG35XX and Retroid handhelds.
- **In-game shortcut list for RetroArch:** Pause menu → Options → **Shortcuts** now shows every active HOME combo right inside a RetroArch game, in all six languages.
- **One-time Dolphin setup card** (pocket-ui for Android, Handheld view): because Dolphin doesn't read settings from pocket-ui, a quick card before your first GameCube or Wii game walks you through mapping your built-in pad as GameCube Controller 1, hiding touch buttons, locking landscape and returning to your shelf. Stays handy on the game card afterwards.
- **`.7z` games now play directly in pocket-core:** unpacks LZMA, LZMA2 and PPMd archives on launch, matches covers and titles by checksum, and clearly explains if an archive has multiple games, a password or corruption (instead of falling back to RetroArch). Available on ROCKNIX, TrimUI Brick, dArkOS and Android.

- **PortMaster games without Wi-Fi** (pocket-ui OS): on the RG28XX, RG35XX 2024, R36S or with Wi-Fi off, download games and their runtimes from portmaster.games on a computer, copy them into `ports/autoinstall` on the SD card, and install them from Settings › Games › Box art & downloads › PortMaster games (**From the card**). They show up under Ports with controls and the pause menu; files that need a missing runtime or are built for another handheld stay on the card with the reason.

### Changed

- **The pause menu shows your game:** on Continue, Options and Save & quit the right side of the pause menu now shows the paused game in the same window Save and Load use, with how long you played it today ("Paused here · played 42 min today"). It used to stay dark there. On every handheld and in pocket-ui for Android's Handheld view.
- **A calmer, cleaner update bar:** software updates now show one steady progress bar and status line across the whole download, with percentage and estimated time left ("Downloading the update… 42% · About 2 min left"). No more flashing "Connecting to the update server" between chunks, no backwards jumps, and dropped connections clearly show "Connection lost, trying again (2/3)". Available on ROCKNIX, TrimUI Brick and dArkOS.
- **Delete a single game right from its card:** games now have a dedicated **Delete from the card** row right after Stickers and Screenshots (with **Hide from the shelf** right beside it) instead of tucking both at the bottom under "Hide or delete". It names the game and space freed, asks twice, keeps saves and states unless you opt in, and cleans up every disc, cover, gamelist entry, scraped media, Shelf space slot, Recent games, Continue and Favourites. Also available on the web companion; disabled mid-game, in Kids mode, and on dArkOS and Android where pocket-ui can't delete games.
- **Smoother PSP out of the box on TrimUI Brick and Smart Pro:** PPSSPP now defaults to Frameskip 1 at native PSP resolution on its fastest CPU mode. Any override you set in Options › Emulator still wins.
- **Nintendo DS: tap to swap screens.** A quick tap on the layout button (R2 on stickless handhelds) flips top and bottom screens (or toggles top-only / bottom-only), while holding it cycles layouts as before. Works with DSperate and melonDS on Linux and Android.

### Fixed

- **PortMaster no longer stands on the Ports shelf as a game:** its own menu (which needs a network) was listed beside your ports once PortMaster was set up. pocket-ui installs and starts ports itself, so it is left out on every handheld.
- **R36S game starts get more memory and card time:** very large libraries use less RAM, and shelf readers pause when you start a game. RetroArch gets two minutes to load before the idle timer starts. The Power button still puts the handheld to sleep.
- **SD cards for the Retroids keep the GRUB checked on a real device:** the cards are built from that GRUB version (Debian 2.12-9+deb13u2), pinned by its checksum, instead of whatever Debian has newest that day.
- **Pocket 5 and Flip 2 cards name their own handheld:** the source code offer (SOURCE-OFFER.txt) and the GRUB settings file on these SD cards named the Retroid Pocket Mini V2 and its image. Every card now names its own model and image, and the image check refuses a card that names another model.
- **Report a problem with a second card:** the report now also goes into the `reports` folder of the games card in the second slot, so a computer can read it (with a card read in place, `roms/reports` was on the internal storage), and the message says where to find it.
- **Handhelds without Wi-Fi (R36S, RG28XX, RG35XX 2024) no longer show a Bluetooth row** in Settings and Quick settings unless a Bluetooth adapter is really there (a USB stick plugged in before switching on counts).
- **Cleaner power menu:** the selected entry has one highlight instead of two, and Anbernic and R36S handhelds no longer offer "Restart to boot menu" or Android hints they don't have.
- **Readable button letters in the hint bar:** the B and A keys have darker caps, so their letters stay clear on 640×480 screens.
- **Holding the power button opens the power menu even when a second input device echoes the key**, instead of going to sleep.
- **The R36S first start calls it a beta** instead of saying pocket-ui hasn't been tested on it.
- **RetroArch pause-menu Save and Load now work reliably on ROCKNIX:** pocket-ui enables RetroArch's command listener before launch and warns clearly if a save file or load request isn't confirmed.
- **Web companion mobile polish:** the top tab bar wraps cleanly onto two rows on narrow phones instead of clipping tabs or hiding Stats and More; the update pill shows once instead of repeating; German download buttons now read "Herunterladen" instead of "Laden"; Stats weekly charts show clear seven-day labels, single-line play-time tiles and full console names.
- **Snappier huge game libraries:** Settings › Games › Shelf space no longer freezes on 60,000-game cards (picking "My favourites" previously stalled for minutes), and Crate, Home, game titles and cover lookups are much faster too.
- **Smooth shelf switches on huge cards:** opening a system with tens of thousands of games no longer stalls while its shelf is laid out, the Cabinet prepares the shelves above and below while you look at one, and covers are found without asking the card again for every game that has none. Biggest gain on large exFAT cards such as the R36S's second card.
- **Reliable safe-mode recovery:** pocket-ui now reaches safe mode even if a crash loop lasts several minutes per boot: only a clean 10-minute run resets the crash counter (previously 2 minutes).
- **Lighter software rendering on dArkOS and TrimUI Brick (without GPU):** reuses frame buffers instead of reallocating them on every frame.
- **Pocket Sync wording on TrimUI Brick and Smart Pro:** now says "Pocket" instead of "Brick" across pairing and device rows, since Pocket Sync pairs any pocket-ui handheld or phone.
- **TrimUI Brick & Smart Pro first-start text:** restored the full layout description line and the subtitles beneath choices explaining MENU in-game and where to change layouts later.
- **Test buttons on digital triggers:** L2 and R2 now light up properly on handhelds with digital trigger buttons like the RG353M and other dArkOS devices.
- **Feelable menu haptics on pocket-ui beta for dArkOS:** handhelds with a rumble motor (like the RG353M) now fire a crisp full-power tick you can actually feel, while motorless handhelds (R36S family) hide the Haptics row altogether.
- **Clearer emulator crash messages (pocket-ui OS):** when a core crashes while loading a game, the card now says the emulator crashed and suggests next steps instead of blaming a missing core.
- **Neo Geo `neogeo.zip` detection:** games missing `neogeo.zip` now name that exact file, and pocket-ui checks beside the game, in `roms/neogeo` and in `roms/bios`.
- **ScummVM on pocket-ui beta for dArkOS:** bundled engine files, themes and a writable save folder now work cleanly, keeping pocket-ui's own ScummVM config separate without touching the read-only BIOS `scummvm.ini`.
- **Pocket Sync live game-card status:** saves arriving from another Pocket now update the game's box immediately with your progress and "Not here yet" (instead of "Not played yet"), including on pocket-ui for Android.
- **Wi-Fi no longer gets stuck on "Connecting" after a crash:** if a previous session crashed mid-save, pocket-ui now clears the stale lock instead of blocking Wi-Fi and settings changes until reboot.
- **TrimUI Brick layout & overlap fixes:** flipping 3D boxes (including GBA and PSP on 640×480 screens) no longer overlaps titles or hints; tall Cabinet cases keep their shelf boards and nameplates; PC Engine HuCards stay clear of the hint bar; first-start layout names fit cleanly in Large text and cozy-level descriptions display in full.
- **Cleaner DS return animation:** when quitting a Nintendo DS game, the case slides cleanly behind the console without clipping through it.
- **Shelf space fixes:** Easy layout now shows only shelved games instead of the full card, and Home's Crate appears as a real cardboard box on the shelf in Shelf layout.
- **pocket-ui for Android phone polish:** Handheld view and the pause menu stay clear of camera cutouts; QHD+ phones and tablets (>1200 lines) scale sharply from a 1080-line layout so text isn't tiny; bottom Home toasts temporarily step aside from hint keys instead of cutting them in half.
- **Faster evening Cabinet browsing:** with Evening TV glow enabled after dark, scrolling on RG35XX Plus drops from 13 ms to 10.6 ms per move.
- **pocket-ui beta for dArkOS 3D & Dreamcast fixes:** Dreamcast save states and Save & quit work again instead of closing without saving (regression in 0.6.0), and PSP, N64 and Dreamcast games once again honour dArkOS's RetroArch settings (like Dreamcast 640×480 output and memory cards).
- **Zero-stutter Cabinet scrolling between handhelds:** handheld shadows are now cached instead of redrawn on every step (slowest moves on RG35XX Plus dropped from 38 ms to 11 ms).
- Handheld cartridges use the handheld clicks, Jaguar and Neo Geo AES use cartridge sounds, and the PSP door plays its own sound once when it opens and once when it closes.
- A front loading NES now has separate recorded sounds for sliding in the game, pressing it down and closing the door. Motorized trays and the two kinds of plastic disc case have their own opening and closing recordings.

## [0.6.0] - 2026-11-20

### Added

- **Photos of big moments** (Settings → Screen & sound, off unless you switch it on): when a game's own save shows a big step (a new badge, a boss's remains, a Star Spirit, a gold cup), pocket-ui keeps a small photo of the game's picture at that moment with the date and a short note, and opening the game's case shows them like instant photos.
- **Handhelds switch on like the real ones** (Cozy extras → Handheld switch-on and Power lights): a handheld's display lights up and goes dark as the original's did, and the power light of its screen frame shows your battery (the Game Boy's red light dims at "Battery low", the GBA's and SP's green one turns red) and blinks when a state is saved.
- **"How cozy should it be?"** at the first start: one page after the look sets the cozy touches together, Plain, Cozy or Everything; each one stays in Settings.
- **The old TV switches on and off.** A game on a TV console comes on with a bright dot, a line, the empty blue AV channel and a moment of snow with its hiss, then the picture pulls together; after Quit it closes to a line and a dot that glows a moment (Settings → Look → Cozy extras → Old-TV switch-on / Old-TV switch-off). On the TrimUI Brick's software picture too.
- **Evening TV glow** (Cozy extras, on): after dark, while the cabinet's TV is on, the room dims a little and the TV's warm light falls on the boards and nearby cases.
- **Ritual sounds from real hardware**: the cartridge, card, disc lid and CRT switch-on are recordings of real consoles (Freesound, CC0; sources in assets/ui-sounds/SOURCES.md). Handheld cartridges slide and seat with their own sound; the way back is heard (TV off, lid, cartridge or UMD door, case).
- **Neo Geo, Lynx and WonderSwan** take their games into the real slot; the Neo Geo AES has its own big cartridge.
- **Console boot screen** also for Dreamcast, Saturn, Mega-CD and PC Engine CD (your own BIOS files in `roms/bios`; the Mega-CD picks its region's by the disc's name), and on Android's Handheld view. With the switch-on, the screen stays dark until the logo lights.
- **Games from your RomM server** (Settings → Games → RomM): pair with a QR code (RomM 5.0+) or a code (4.8/4.9); RomM's games stand on the shelf with their names, covers and descriptions and download at their first start. The Pocket never asks for your RomM password.
- **Mode 7 for the Super Nintendo** (Options → Picture → Mode 7): Original, HD (2x on SM8250, 3x on SM8550) or HD widescreen; HD uses bsnes-hd on the card, Original keeps Snes9x. Android: Original and HD.
- Android: **a first start made for Android**: games folders of other apps found, emulator apps for systems pocket-ui doesn't play offered, missing BIOS shown with its folder, 4 steps with a pad; a new install opens in the Handheld view, with or without a pad.
- **Pocket Sync** (Settings → Connections → Pocket Sync, off until you switch it on): your Pockets keep their saves the same, Pocket to Pocket, over the home Wi-Fi or your Tailscale (a Pocket at work finds the one at home there), with no computer, account or cloud. Pair two Pockets once with a six-digit code; after every game the new saves go to the others, and a Pocket that wakes fetches what they saved. Any number of Pockets, none of them a server. Played the same game on two Pockets? Nothing is overwritten: you choose on the page of two versions, and it is asked once. Each paired Pocket shows how it stands (synced 3 min ago, not reachable since 14:05) and its last saves; the shelf says what came ("New save from TrimUI Brick · Golden Sun") and the game's card when it was last synced. On ROCKNIX, the TrimUI Brick and dArkOS.
- **Pocket Sync in pocket-ui for Android** (Handheld view, Settings → Connections → Pocket Sync, off until you switch it on): your Android handheld keeps its saves the same as your other Pockets, Pocket to Pocket, over the home Wi-Fi or your Tailscale (a Pocket at work finds the one at home there). It syncs while the app is open: when it starts or comes back, and after every game. Two versions of a save show on the game's page, as on the card.


- **DSperate for Nintendo DS:** faster software emulation on Brick, Smart Pro, H700 and Rockchip handhelds, with pocket-ui's pause menu and the same remappable stylus and layout actions. Runs on lets you choose the core for a game or console. In-game saves are shared with melonDS; each core keeps its own moments, so existing melonDS moments stay available by choosing melonDS. Android and the Snapdragon handhelds keep melonDS as their default.

- **Nintendo DS without a touchscreen:** Controls offers remappable Stylus mode and Screen layout actions, saved for one game or the console on Linux and Android. On handhelds without sticks, L2 switches the D-pad to the pointer and A touches; R2 changes the layout. The layout cycle also includes the bottom screen alone.

- **Shelf space** (Settings → Games, Off unless you switch it on): only 10, 20 or 50 games on the shelf, the rest in a crate under it, cardboard boxes on the floor, one per console. Switching it on asks whether the games you played last or your favourites go on the shelf. Crate on Home opens the boxes; A takes a game out, and with the shelf full you pick the one that goes into the crate for it: the old case goes into its box, the new one takes its place. Into the crate on a game's card frees its place. Off puts every game back.

### Changed

- **Faster shelf on the Anbernic H700:** a held D-pad in the Shelf look 48 → 54.5 fps (RG35XX Plus, 1200 games); the first game box after a start 274–311 → 40–43 ms.
- **A flatter hint bar at the bottom edge.** The bar with the button hints is lower and flatter (keys a bit smaller, the letters as large as before) and sits right at the bottom of the screen; the shelf and every list get the room it gave back.

### Fixed

- **Translations.** Italian: Picture › Look's Smooth is "Smussato" (it was "Morbido" like Soft), the pause menu's Earlier is "Precedenti" (it read "Prima" like Load's Before load), and Add games and the save-state lines are Italian now. The Easy look has its name in Spanish and Portuguese (Fácil), French (Simple) and Italian (Facile). French says "Ventilateur" for the fan and "tu" in the DS emulator note too. Hold to toggle reads right in Italian and short in Spanish; Manual says it is in English in Portuguese and Italian; German says "Weiter, wo ich aufgehört habe".
- **Split on the TrimUI Brick and Smart Pro:** the panel on the right shows the console over a system's game count again and a game's cover a quarter of the screen high, as on the 640x480 handhelds (it was a thin strip with a tiny cover and no console). Easy's big case on the Brick is its full size again.
- **The TrimUI Brick in the proportions of the 640x480 handhelds:** the game switcher's pictures are as large on its screen as there, Split's list leaves the panel beside it more room, and a game card's facts reach down to the hints.
- **Smaller text fixes.** A PortMaster game that can't start no longer sends you to "Ports" to reinstall it (there is no way there): it names its card (X) for missing files and Settings › Games › Box art & downloads › PortMaster games. An empty sticker shelf names the card's row as it is called, Stickers. The manual says Game start animation (not Animations), and its first page names all six menu languages.
- **History on the TrimUI Brick and Smart Pro:** the week's, month's and year's chart is as tall on the screen as on the 640x480 handhelds (it was a flat strip), its day names no longer touch the words under them, and a list of facts beside the games breaks between its items instead of leaving a lone dot.
- Saves are kept when a load and its rollback both fail (pocket-ui OS).
- Earlier: each moment keeps its own time zone offset.
- A console's settings are written before a game's own override is removed.
- Android: "Before load" stays when a load is refused; saves are kept when a copy fails or an export is incomplete.
- **The line under a game's name: no dot at a line's end.** Where it took three lines, a line broken between its parts ended with " ·" ("Super Nintendo ·"), while a line broken in two did not. Now neither does.
- **No fan, no fan rows.** On the handhelds without a fan (the H700, Rockchip and R36S handhelds, RG DS Plus) Settings › Playing › Performance & fan opened three rows that only said "No fan". The page is now **Performance** with only the processor's row there, as on the Brick, and the pause menu's group is **Speed & rumble** there and on Android. Its line under Options now says what is in it ("Fast-forward, rewind, earlier states, the frame rate, rumble and performance.") instead of "Settings you rarely need.".
- **Android: the starter pack downloads.** In the Handheld view, Get the starter pack failed at once with "No such file or directory": it asked for a program Android doesn't have. It now downloads through Android's own HTTPS, like the box art, continues an interrupted game and stops on B. The empty shelf no longer points to a phone page and file sharing there; it says to copy games into the ROMs folder (over USB or with a file manager).
- **The hint bar shows what the view needs most.** On a console's shelf and in Favourites a game's bar now shows Y Star / Unstar (START Settings made way there; Home's bar still has it). On the 3D case in Shelf and Cabinet the bar shows SELECT Page, the way to stickers, versions and hide or delete, instead of START This game, which the card's page shows.
- **Shelf look: the line under a game's name is whole again.** Since the larger box it ended with "…" for played games ("Super Nintendo, last played 3 days ago, 6 h …" in Favourites on the TrimUI Brick, "Last played just now, under a …" in Android's Handheld view). It now takes a second line where the name above leaves room, and where even two lines are too narrow it says the same in short: "Super Nintendo · Completed · 3 days ago · 6 h".
- **The game's status in its own language.** The line under a game's name said "completed", "playing now", "paused" or "dropped" in English in every other language ("Nintendo 64, completed, zuletzt gespielt …"); it is translated now.
- **The console stands on the shelf as a game goes in.** In the Shelf layout the console comes up onto the shelf's board, as the cases stand on it; on some screens (640x480) it hung a little over the board. Starting a game whose case lies on a stack (Lived-in shelf), the case no longer shows a second time standing over the row.
- **Lived-in shelf: a lying case you select no longer floats.** It slides out of its stack sideways, like a book, and stays on the case or the board it lay on; the rest of the stack stays as it is. Before, it rose like a standing case and hung over the stack.

## [0.5.1] - 2026-11-18

### Added

- **Android games in the Handheld view.** Settings › Games › Android games lists the apps on your device: A puts a game on its own Android shelf beside your consoles, with its icon on the case, and A on the shelf starts it. When you leave the game you are back on its case. It is the same list as the Mobile view's, so a game marked in one view is there in the other.
- **Your achievements on the case.** A game whose save pocket-ui can't read shows your RetroAchievements where the line from the save would stand: "34 of 60 achievements · 56%" on the box's back, beside Continue and on Where was I?. Only when you are signed in and have unlocked at least one; the line from the save always comes first. The numbers are kept for offline and renewed on Wi-Fi after you play. The same in Android's Handheld view.
- **Lived-in shelf** (Settings → Look, Off unless you switch it on): in the Shelf layout a row of games looks like a shelf at home. Now and then a case leans on its neighbour, the last few of a long row lie on a small stack with their spines to you (small cases on big ones), and the spaces differ a little. Every game stands the same way at every start; Home's row of systems stays straight, and a row that fits the shelf standing never has to scroll for a stack. The leaning and lying cases are drawn ahead after a row opens, so scrolling stays smooth.
- **Cabinet: the console beside the TV.** Left of the TV on the top board stands the console the selected game is played on, in the colour chosen on its console page, and it changes with the shelf. Its place is the same on every shelf; the cases keep clear of it, and it is left out where the widest case would lose its room. Handheld games add nothing (their handheld stands in the TV's place), nor computers, arcade or fantasy consoles. The TV's shadow round a console or handheld now has its shape instead of a grey block.
- **The case knows Banjo-Kazooie** (USA): "5 Jiggies · 123 notes · game clock 1:02" from your save, as the game select counts them.
- **The case knows Metroid Fusion** (USA): "8% items · game clock 2:07", the same line as Metroid: Zero Mission's, counted as the ending counts.
- **The case knows GoldenEye 007** (USA): the hardest difficulty done and the furthest mission at it, as the folder select says ("Mission 2.i: Surface · Secret Agent"), or "007" once that mode is open.
- **Game Boy Advance SP and PSP light up at the power-on.** The SP's display on its open lid lights like the other handhelds'. The PSP turns back to its front after the UMD door shuts and its display lights before the game comes up (the start is at most a second longer).
- **Sharper 3D on the Snapdragon handhelds**: Options → Picture has a **Resolution** row for Nintendo 64, PSP, Dreamcast and PlayStation games, the same row PS2, GameCube, Wii and Xbox games have, kept for the console or one game and used the next time the game starts. On the Retroid Pocket Mini V2 and its Snapdragon 865 and 8 Gen 2 siblings, N64, PSP and Dreamcast now start at 2x (N64 drew at its own 320 × 240 before), with 3x to choose for N64 and PSP and 2x for the PlayStation; only what ran at full speed on the Mini V2 is offered. The H700 and Rockchip handhelds are unchanged.
- **Settings: which rows open a page and which change in place.** A row that opens a page ends in a clear **›** on every row; a row that changes right in the list never does, and the selected one shows **‹ value ›** with the hint **‹ › Change**. Every such row now changes with Left/Right (A still works as before): Continue where I quit, Console boot screen, Remind me where I was, Zoom in the pause menu, Haptics, the Wi-Fi and Bluetooth rows of the quick settings, and the switches on the Tailscale, Bluetooth and Sync pages. Left on Screen frames goes back now instead of on.
- **Zoom in the pause menu** moved from Look to **Playing**, after Over the game.
- **The pause menu marks its pages too.** On its first page, Options, Achievements, Players, Pixel Path and Zoom end in a clear **›** and A's hint says **Open**; Continue, Save, Load and Quit don't, as they act right there. Under Options, Cheats keeps its **›** when it shows how many are on ("2 on ›"). The same on Android's pause menu for a game from the Handheld view.
- **Zoom in Options** moved from second place, right under Picture, to after Speed, rumble, fan, as a help you reach when you need it.
- Shelf look: the selected game's box is shown 1.4 times as large where the room over the shelf allows it (a system's page of cartridge boxes on the TrimUI Brick, 640x480 and the other 4:3 screens). Home with its DVD-size cases keeps nearly the old size, so the boxes stay true to each other. A line under the name that doesn't fit now ends with "…" instead of losing its end without a mark. A line that takes two lines breaks at its comma where both parts fit, so Rediscover's reason stays whole on its own line ("Game Boy Advance," over "heute vor einem Jahr gespielt").
- **Cabinet: the frame stays put.** The top board and the TV on it stand at the same place on every shelf; moving from system to system only the shelves move (they jumped with each shelf's height before). A handheld game (Game Boy, GBA, Game Gear, Neo Geo Pocket, DS, PSP …) shows on its handheld in the TV's place, the game on its little display.
- **German: one name per look.** The Cabinet look is "Schrank" and the Easy look "Einfach" everywhere in German (the row said "Vitrine" and "Easy", the descriptions "Schrank" and "Einfach"); a Spanish and a French description now use the looks' own names too.
- Android: Options → Picture → Resolution for Nintendo 64, PSP, Dreamcast and PlayStation games on the Snapdragon handhelds (Retroid Pocket Mini V2, Mini, 5, Flip 2, 6, AYN Odin 2), the same row and starting values as pocket-ui OS: 2x for N64, PSP and Dreamcast, Original for PlayStation. The game's Options also have Earlier states (Off for N64, PSP, DS and Dreamcast, whose states are big, as on the handhelds) and Restore defaults now.
- **dArkOS: the volume and brightness bar over a game.** Changing the volume or brightness with the keys during a game shows the same short bar as on the other handhelds, at the top of the screen. "Battery low", the save warnings, the first game's note and Over the game's FPS line show over the game there too (they were missing). The same on a TrimUI Brick whose GPU path is off.

### Changed

- **Games start faster on H700 handhelds.** Before a game starts, pocket-ui now warms every library the graphics driver loads, not a fixed list. On the RG35XX Plus a cold start spends 88 ms instead of 310 ms setting up the display, and A to the first game picture takes 505 ms instead of 657 ms.
- **A smoother Cabinet on the TrimUI Brick.** The page is cleared once a frame instead of twice, solid walls and boards are painted eight pixels at a time, the frame's changed rows are found on three cores, and the hint bar only fades when the selection rests (it cost about 4 ms in the heaviest frames).
- Android: every core is in the APK (PSP, DS, N64 and Dreamcast too); nothing is downloaded any more. Cores downloaded with an older version are removed at the next start; saves, states, core options and BIOS files stay.
- Android: the player runs one core frame per display refresh, as on the handhelds, so a SNES game on a 60 Hz screen no longer repeats and doubles pictures. N64 games use GLideN64's threaded renderer as on the handhelds: on the Retroid Pocket Mini V2, Super Mario 64 and Mario Kart 64 repeat or double 2–4 pictures in 10 seconds instead of about 15 a second.

### Fixed

- **640x480 and 720-wide screens: the volume bar and the achievement card over a game are whole again.** On the Rockchip handhelds under ROCKNIX (RG353, RG351MP, R36S and the others with these screens), and for brightness also on the Anbernic H700 handhelds, the bar was wider than the screen and lost both ends, and a long achievement title made its card run off both sides. The bar now has the size it has on the shelf there, and the card's title is shortened to fit.
- **Lists use the screen down to their explanation.** The pause menu's Options kept room for five lines of explanation under every list, so on the TrimUI Brick it showed five rows over a third of an empty screen; Settings' categories kept two lines when one was enough. Each page now keeps the room its longest explanation takes and shows more rows (Options on the Brick: all seven).
- **Settings: a row's explanation stands beside the hints** in two lines before it takes the room over them, as on the other pages, so a category shows more rows (Look on the TrimUI Brick: six instead of five).
- French: an explanation at the bottom of a page keeps its no-break spaces ("Complet :"), so ":" never starts a line.
- **L1, R1, MENU, START and the other keys read on a bright screen.** In the dark appearance their keys were a light cap with thin dark letters, which the Brick's bright panel turned into blank white keys (Retro) or pale grey ones; they now have light letters on a darker cap, at least 4.5:1, in every set of colours.
- **dArkOS: PSP games save from inside the game again.** A game's own save on the memory stick could fail while Save & quit and the slots worked; the saves now go to `psp/ppsspp/PSP/SAVEDATA` on the card, where dArkOS's own PSP emulator keeps them, so a game saved in either continues in the other. Existing files are never deleted.
- **No more "The device shut down unexpectedly last time." after a normal power off** on dArkOS and the TrimUI Brick. Power off, Restart, switching off after sleeping and the low-battery switch-off now count as a normal end, and on dArkOS so does going back to EmulationStation and switching off from there. The message stays for a freeze, a power cut or the power button held down. A power off also waits for settings and lists that were still being written to the card.
- Android (Handheld view): a new version is offered reliably. The card on the shelf comes a few seconds after pocket-ui opens (it took over a minute, and only with no button pressed, so on the Retroid Pocket Mini V2 it never came before the app was closed again), and again when you come back after an hour or more. A card put up while pocket-ui was in the background counted as seen and never came back once Android closed the app; now a version counts as said only after you closed its card. Settings → System → **Updates** is there too: your version, **Check again** with its result (up to date, the new version with its notes, or why it couldn't look), install with **A**, and the automatic check's switch.
- A game started from the search opens its scene on its real cover, not on the plain stand-in front for its first frames.
- Easy: the big case starts below the top line on every screen, so a long line (Large text, German) no longer runs into the cover.
- Cabinet: the game of an open case never stands over the TV (it did after Save & quit at a shelf's right end).
- Android: the explanation under a row of a game's Options is always shown whole (it ended in "…" after two lines, so "Takes effect the next time the game starts." was cut off). It wraps as on the handhelds, and the list scrolls above it.
- Android: updates and downloads work with a VPN on (Tailscale, WireGuard, ad blockers). The update check looked for the Wi-Fi under the VPN, which such a VPN doesn't allow, and said "Couldn't reach the update server". It's still Wi-Fi or Ethernet only, never mobile data.
- Android: Mega Drive Continue restores the colours of the saved scene instead of showing a black picture. Existing moments stay compatible.
- Console cards translate their game count together with the last-played label and preserve the game's name. Android's start-error title and player screen-reader arrows follow the selected language.
- Public Android builds: the linked Tailscale feature-preview help uses a documentation address after export; the strict native scan keeps rejecting tailnet samples.

## [0.5.0] - 2026-11-17

### Removed

- Android: the starters for Switch emulators (Eden, Citron) and the tip about console keys are gone, and the Switch is no system of the library any more: its files and folder are skipped quietly, with no shelf, no card and no line in the Game check.
- Experimental Steam Deck and dual-screen support (archived before removal), MTP controls, the unused Store page, system-update actions, Up next, custom labels, the pause-menu memory-card switch and the idle slideshow on Linux and Android. Package downloads, game info and case-back memory cards stay. Rounded migrates to Barlow while keeping other saved choices.
- **The controls card.** A console's first game starts with the one A again, on the handhelds, the Brick, dArkOS, the Android player and its handheld view: no card over the start, no press or twelve-second wait before the game. The game card's **Controls** row (R2 on Android's game card) and the pause menu's **Controls card** line are gone too; Options → Controls now starts with the stick and what each button presses, and ends with Controller setup. A phone game's card says in one line which buttons are its keys (A is OK, SELECT and START the soft keys).
- **Style: Barlow or Retro.** The Pixel style is gone; if you had it, pocket-ui starts in Barlow (not Retro, whose colours and
  frames are a look of their own). Retro Pixelify keeps the Pixelify letters.

### Added

- **Console boot screen** (Settings → Playing, off by default): a fresh start of a Game Boy, Game Boy Color, Game Boy Advance or PlayStation game runs through the console's own boot screen (the Nintendo logo, the PlayStation start-up) when your own BIOS file is in `roms/bios` (`gb_bios.bin`, `gbc_bios.bin`, `gba_bios.bin`, a `scph….bin`). Never when a moment is continued; with Continue where I quit Off and On start → Last game, the Pocket boots straight into the last game through its logo. Without the file the game starts as before and a note names the file. No BIOS files are shipped.
- **Your own cheat files on the handhelds**: a `.cht` file with the game's name, next to the game, in a `cheats` folder there or in RetroArch's `cheats/<system>/` folder, is listed first on Options → Cheats (marked [Your file]), then the database's cheats. A file that is too big, unreadable or empty is explained on the page.
- **Web companion on your home Wi-Fi**: switched on, it now works on the Pocket's Wi-Fi too, not only over Tailscale. Open the address the page shows (`http://192.168…`, or its `.local` name) on a phone or computer on the same Wi-Fi and pair it once with the six-digit code or the QR code; it stays paired. Your own Tailscale devices still get in without a code. Off by default, as before.
- **Android, handheld view: updates on the shelf.** When a newer pocket-ui for Android is out, the shelf says so once; A downloads it and Android asks before it installs (B cancels). Off with the Mobile view's Settings → Updates → Check for updates automatically.
- **Android: Sealed new games**, as on the handhelds: games you never played stand in their shop film in the handheld view, and the film tears off at the first start. Games played in the Mobile view count as played.
- **Português (Brasil)**: a fourth language of the interface, next to English, Deutsch and Español (Settings → System → Language, the first start's Welcome page, and the Android app's). Every menu, hint, message and note over a game is in Brazilian Portuguese ("você", the words Brazilian gamers use: save, save state, slot, cheats); it starts by itself when the system language is Portuguese. The time zone list and search know Portuguese city names ("Nova York", "Belém"); the manual stays English, as in German and Spanish.
- **Italiano**: a new language of the interface (Settings → System → Language, the first start's Welcome page, and the Android app's). Every menu, hint, message and note over a game is in friendly gamer Italian ("tu", with save, slot and cheat as Italian players say them); it starts by itself when the system language is Italian. The time zone list and search know Italian city names ("Roma", "Zurigo", "Città del Messico"); the manual stays English, as in the other languages. The first start's language pills shrink to stay on the screen with six names.
- **The case knows Metroid: Zero Mission** (USA, Europe): "62% items · game clock 4:31" from your save, counted as the
  ending counts, Hard's smaller tanks included, with the slim bar under it.
- **A Link to the Past's pendants and crystals** under its line, drawn from your own game file as its pause menu draws
  them, on a dark plate like the menu's window.
- **The case knows Super Mario 64**: "62 of 120 stars" from your save, counted as the file select counts them, with a
  slim bar under it.
- **The case knows Ocarina of Time**: "2 of 3 spiritual stones · 5 hearts", later "4 of 6 medallions · 14 hearts",
  from your save.
- **The case knows Paper Mario**: "3 of 7 Star Spirits · Mario Lv. 9 · game clock 12:03", as its file select shows it.
- **The case knows Mario Kart 64**: "7 of 16 gold cups" from your Grand Prix trophies.
- **The case knows Star Fox 64**: "9 medals · 2 in Expert" from your save.
- **The case knows Diddy Kong Racing**: "34 of 47 golden balloons" from your save.
- **The case knows Final Fantasy III (VI)**: "Terra Lv. 32 · game clock 18:44", the leader of your party, from your save.
- **The case knows EarthBound**: "Ness Lv. 23 · 3 friends" from your save.
- **The case knows Link's Awakening DX**: "5 of 8 instruments · 9 hearts" from your save.
- **The case knows The Minish Cap**: "3 of 4 elements · 11 hearts" from your save.
- **The case knows Majora's Mask**: "2 of 4 remains · 9 hearts" from your save, the owl save first.
- **The case knows Oracle of Ages and Oracle of Seasons**: "5 of 8 essences · 10 hearts" from your save.
- **The case knows Super Mario All-Stars + Super Mario World**: its Super Mario World's "43 of 96 exits", as in Super Mario
  World alone.
- **Pokémon Gold, Silver and Crystal show your team** under their line: the party menu's little icons in its colours and
  the trainer card's Johto badges, drawn from your own game file.
- **The case shows your team.** Under "where you are" on the box's back, the card and "Where was I?": your Pokémon
  team's little icons and your badges (Ruby, Sapphire, Emerald, FireRed, LeafGreen), drawn from your own game file as
  the game draws them, and a slim bar or marks for Super Metroid, Super Mario World and A Link to the Past.
- **The case knows where you are.** Turn a game's box over and the first line under "Your game" says where you are in it,
  read from your own save: "8 badges · Charizard Lv. 45 · game clock 31:12" in Pokémon Red to Emerald, FireRed and LeafGreen,
  "62% items · game clock 4:31" in Super Metroid, "43 of 96 exits" in Super Mario World, "2 of 3 pendants · 9 hearts" in A Link
  to the Past (English, German, Spanish, French and Italian releases). The same line stands beside Continue and on
  "Where was I?". No setting, no account, no Wi-Fi; a hack, a translation or a damaged save shows no line, never a wrong
  one ([Where you are in the game](docs/user/library.md#where-you-are-in-the-game)).
- Android, handheld view: **one decision for how a game starts**, shared with the Mobile view (`play_route`). "Runs on" there shows the real ways: pocket-ui's own player, a core to download (PSP, DS, N64, Saturn, Dreamcast: a Download row with its size, and A on such a game opens it instead of failing), or an emulator app on the phone (PPSSPP, Dolphin, Azahar, ARMSX2, RetroArch ...), chosen for a console or one game; the choice is Mobile's "Plays with" and holds in both views. PS2, GameCube, Wii, 3DS and Xbox folders show their games and start in the first app that takes them (or say which app is missing). Another app reads a game by a read-only content URI, nothing is copied.
- **Consoles in other colours.** The Game Boy Advance comes in Milky Blue and Pink, the Game Boy Color in Dandelion, the
  Nintendo 64 in Ice Blue and Jungle Green and the GameCube in Jet Black, from photos of the real ones. On the console page, **Left** and **Right** change the colour (the line under the picture
  names it); it shows everywhere: the shelf, the page, the cabinet's TV and the moment a game goes in and comes out.
  It is kept across restarts and takes no row in Settings.

- **My shelf as a picture.** Settings → Games → Screenshots has a new first row that makes one picture of your shelf to post on
  Reddit or Discord: your cases with their box art and stickers, the trophy and the plant, and a small pocket-ui mark. It is a
  square 1440 × 1440 picture in the colours of your page, good with five games and with a full shelf, saved with your
  screenshots and on the web companion's Library page, where you can save it to your phone.
- **Stickers are pressed onto the case.** In the game box, when you close the card's Stickers sheet, each sticker you put on comes down onto the case a little large and crooked, is pressed in, springs once and sits, with a quiet click; each one you took off lifts away. Short (under half a second), only with Playful cases, any button ends it. The sheet is on the card's page (SELECT in the box): when you put a sticker on or take one off there, closing the sheet takes you back to the box to see it land; before, it stayed on the page and the press was never seen.

- Android: the **Screen frame** in the player is Linux's now. Console draws the frame Linux's Auto picks for the console (the
  Game Boy, Game Boy Color, Game Boy Advance and PSP shells, the DS with its hinge, a monitor surround for the home consoles), CRT
  TV the old tube TV in its cabinet, by the same code and in the same pictures; before, both were a flat painted border. The
  frame stays inside the safe area and off the touch buttons, upright and turned, on every phone, foldable and tablet format.
- Cozy with Motion Full: Save in the pause menu shows itself. A copy of the picture you just saved flies out of the big
  preview, which stays as it is, and shrinks into its slot, the slot lights up as it lands with a quiet card click; about half a second, any button ends it, and the save is
  written the moment you press A.
- Cozy with Motion Full: a game that doesn't start comes back out of the console like a medium ejected, the case goes back on
  the shelf, and one friendly sentence says what is missing and what to do (a missing emulator, a missing BIOS file, a
  damaged or missing game file, a port without its files). Any button ends the picture and shows the sentence.

- A handheld's game starts like a handheld (Cozy, Motion Full, Old-TV switch-on on; Linux and Android): once the game is in,
  the console's power light comes on (where its picture has one) and its display lights up in a muted tone (nothing else
  gets bright), then the rest of the screen goes dark round it and the game's picture comes up out of the dark. Before, it
  faded to black and the display lit up from dark. Game Boy, Game Boy Color, GBA, Game Gear, DS, 3DS, Lynx, Neo Geo Pocket,
  WonderSwan, Pokémon mini and Vita light their display on the console's picture, the PSP only on its plain picture (its
  animated one shows its back); the other handhelds (Virtual Boy, Supervision …) only go dark round it. The window comes
  40 ms sooner than the fade it replaces, and the picture comes up in 200 ms where the tube took 300; any button skips it.
  Consoles on a TV are unchanged. On the TrimUI Brick the display now lights up too (only the power light came on there);
  its game's picture comes in at once after the dark, as before, without the 200 ms.
- Arcade games (MAME, FinalBurn Neo, CPS, NAOMI and the other arcade folders) now have a picture: an upright arcade
  cabinet on their card, their cases and when a game starts, where its screen lights up. Before, their card was plain and
  the game went into the crate.

- Android: **RetroAchievements** in pocket-ui's own player, as on the handhelds. Sign in once under Settings →
  RetroAchievements (your password is sent once and never kept); then a small card comes up for each unlock, the pause menu
  has an **Achievements** row with the game's list, unlocks without a network are kept and sent the next time, and a game with
  every achievement unlocked gets the golden "100 %" sticker by itself, which counts for the trophy on the shelf. Games opened
  straight from your folder, zipped games and ISO, CUE and M3U discs are recognised; a CHD disc isn't (the list says so).

- Android preview: **Settings → Licences** lists pocket-ui's licence and every emulator (the optional downloads too) with its
  licence, upstream commit and patches. The APK carries a written source offer and all licence texts and patches; the release
  gets the same offer. The build stops if a core lacks its licence, source or patches.

- Android: as the home screen, pocket-ui now reaches your other apps. **Apps** on the Games page (R2) opens a drawer
  with the Play Store, Settings and your Android games as quiet cards; hold one (Y) to put a game on its own
  **Android** shelf beside the consoles, where it starts like any game.

- Cozy on handhelds now has a way back after Quit: a TV picture closes to a line and dot, a handheld display goes dark,
  and the cartridge or disc returns to its case. Cabinet, Shelf, Easy and Kids Mode accept input immediately; any button
  or touch skips the effect. Quick and Motion Reduced/Off go straight to the shelf.

- Android preview: PSP (including its system files), DS, N64 and Dreamcast use optional signed packages, keeping the
  small cores through PS1 and Saturn in the APK. First start offers “More systems?” with no systems preselected; Extras
  offers the same downloads later. Downloads use unmetered Wi-Fi, keep partial files on cancellation, and resume
  when chosen again. A missing system offers its download size before Play. Until the download channel is public these systems read "Coming soon" instead, without a download or an error.

- Android: Settings → Updates downloads signed APK updates over Wi-Fi, with progress and B to cancel. Android confirms installation and closes the app; open it again to see the installed version. Settings and saves stay. The Android channel and release files are prepared locally; publishing remains separate.

- Android preview: pocket-ui can be the home screen of an Android handheld (Android asks at the Home button). L2/R2,
  also as analog triggers, and L3/R3 now reach games, and R2 on a game card opens its Controls as its hint says. On a
  square screen (720x720) the pause menu takes its two columns, so Save & quit no longer falls off the bottom. A search
  without hits says so while the keyboard is up.
- Android preview: PlayStation games start in the app's own player (PCSX ReARMed). A `.cue` with its tracks, `.chd`, `.pbp`, `.iso` and an `.m3u` for several discs are one game each; the first start copies all of a game's files with one bar, later starts don't wait. A BIOS is optional: one such as `scph5501.bin` in a `bios` folder among your folders is used, without one the game starts with the player's built-in stand-in and the first start says so. Options → Disc changes the disc.
- Android preview: PlayStation 2, GameCube and Wii, 3DS and Xbox games start straight into the game in their emulator app (ARMSX2 or NetherSX2, Dolphin, Azahar, hakuX), and closing the game there comes back to pocket-ui. Xbox discs (`.iso` in an `xbox` folder) and 3DS homebrew (`.3dsx`) are on the shelf. Without the app, Play says which app it is and where to get it, and nothing counts as played.
- Android preview: Settings → Save backup. Export saves writes every game's saves and save states into one file where you choose; Import saves brings them back, also after the app was installed again, and asks before a game that already has saves here would get the backup's.
- Android: the pause menu's heading shows a long game name and its status line whole (wrapped, a step smaller only when the buttons need the room) instead of cutting them with "…"; the name stays as it is in every language.
- Settings → Connections → Sync shows a paused folder on its row ("Paused") and says whether pocket-ui paused it for a game or not. X resumes it when you choose to (GameCube & Wii saves: both folders); nothing is resumed by itself, not while a game runs, and not while Syncthing isn't answering.
- The UI status file also reports update job phases, current-file progress, cancellation boundaries, notice suppression and existing recovery/known-good evidence. Update jobs and notice scheduling now use typed in-memory states; installed marker formats and power-cut ordering stay compatible.
- Android preview: Retro with saved Cocoa/Pea colours, complete selected names, read-only box art and folder aliases from other cards, same-game cheat sidecars on supported bundled cores, and protected recovery after a failed Load rollback. Android updates remain signed APK installations.
- Settings → Games → Box art & downloads brings box art, Pictures, PortMaster games, optional TrimUI Cheats and Starter pack together. The last first-start page points there. Cheats in the pause menu offers the same explicit Get row; installed codes work offline and can be removed or updated without losing each game's saved switches. Optional downloads stop with B and keep checked resumable checkpoints; cards and regular updates omit the cheat pack.


- **Cards from other systems work as they are.** Next to the usual folders, pocket-ui reads a folder with the name another system gives ("Game Boy Advance (GBA)", "GBA", "Sega Genesis", "Nintendo Game Boy Advance"), in place and without a rename. Box art already on the card (`images`, `Imgs`, `.media`, `covers`, a gamelist's pictures, ES-DE's `downloaded_media`) is used before anything is downloaded, boxes before mixes before screenshots; nothing on the card is written.
- Brick: a short press of the power button puts the Brick to sleep: the game is saved, the Brick really sleeps, and the
  power button wakes it into the pause menu, the game paused where it was. Wi-Fi and Bluetooth come back by themselves a few
  seconds later. Switch back to screen-off in Settings → System → Sleep & power.

### Changed

- **Settings in eight categories.** Controls & sound is split in two. **Screen & sound** has **Brightness** and **Volume** as rows of their own (the same values as the quick settings on HOME), Screen colour and Night light (from Look), **Menu sounds** (it was called Sounds) and Case sounds. **Controls** has Buttons, Controller setup, Test buttons, Haptics and LEDs (on the Brick: Lights & buttons). Look gains Zoom in the pause menu (under Text size) and **Game start animation** (it was Animations, in Playing). In German, Playing is now „Im Spiel“. Each category has its own symbol: the controller for Controls, the speaker for Screen & sound, a play button for Playing. No setting changes value.
- **"Where was I?" is off until you switch it on.** The card after a long break no longer shows by itself: Settings →
  Playing → **Remind me where I was** is Off on a new Pocket and on one that had never changed it, on the Android app and
  its handheld view too. Switch it On and it works as before. The "where you are" lines on the shelf and the box's back are
  not affected.
- Tailscale and Remote access (SSH) are back in Settings → Connections.

- TrimUI Brick: an update no longer unpacks what has not changed. The new program folder is compared with the one that runs; whole folders (time zones, licences, sources, start pictures) and big files that are byte for byte the same are moved over instead of written again, and a version that does not start gets them back with the old one as before. Going from 0.3.2 to 0.4.0 this writes 33 MB to the card instead of 68 MB. It begins with the update after the one that brings this.
- **The Linux edition is called pocket-ui OS** now (it was "pocket-ui for Linux"): for players it is a system of its own on the card, not a program for Linux. README and the Android store text use the new name.
- **A calmer shelf.** While covers, pictures and descriptions load in the background the shelf shows a small dot beside the
  clock, no longer "Covers 41 of 184 · Descriptions 16 of 198". On the way into a game the title, the hint bar and the shelf
  dim together in every look, the console comes up from below the hint bar instead of over it, and it stands on a soft
  shadow. The spines of the systems shelf all use the short names (GBC, GBA, PS3, 3DS, Master System, Dreamcast), and a note
  like "(experimental)" stays on the system's own page and the game card. In the pause menu a game that hasn't been measured
  yet shows just the battery's percent instead of "not enough play to tell yet". A system whose list gives no full name
  is named "Super Nintendo", not "snes", wherever a system is named.
  A game you start before its checksum has been read gets its proper name while it runs, so on the way back its title no longer
  changes on the shelf ("Donkey Kong 1 - Country" to "Donkey Kong Country").

- Android: **Nintendo DS** is no longer marked "Experimental" (case, Play and Continue line, Controls, Plays with, store text). Three
  games ran 180 seconds each without a sound dropout, and Continue brought the picture and the sound back. N64, PSP, Saturn and
  Dreamcast keep the label.

- **Just Play and Surprise me are one button.** On Home, A on **Just Play** still starts a game at once; X now shows the game
  first, on its card with a line saying why ("Never played · you like platformers"), and Right on that card brings another.
  Surprise me in the Curator list is gone (on Android, its first row of the Curator tab, too; there X on the Just Play row of
  Quick settings shows the card). Just Play has its own switch, Settings → Games → Curator → Just Play on Home. It no longer
  follows the Lens switch; if you had the Lens off, Just Play stays off until you switch it on.
- **Connections brings the ways to connect together.** Wi-Fi, Bluetooth, Tailscale, Remote access (SSH), Sync, Web companion and PC streaming are in Settings → Connections. The old "For tinkerers" page is gone.
- **Curator's depth is for the Enthusiast profile.** A new Pocket starts without the Lens and smart shelves, Echoes and Merge
  versions; Just Play on Home is the one way to "pick me something". Settings → Games → Curator and the profile Enthusiast
  switch them on. A Pocket that was set up before keeps them as they were (on, unless you had switched them off).
- **"Easy to read" is now "Big text"** (German "Große Schrift", Spanish "Texto grande"): the Tour card, the first start's
  row and the manual. The look keeps its name, Easy.

### Removed

- **Four looks instead of six: Minimal and Cards are gone.** Shelf, Easy, Split and Cabinet stay. If you had Minimal or
  Cards, pocket-ui starts in Split, the look closest to them, with the same quick game start, and says so once.
- **Over the game: Pixel Path is for enthusiasts now.** Its level comes with Settings → Games → Curator → Pixel Path in
  the pause menu (the Enthusiast profile turns it on). Everyone else has Off, FPS and FPS + sensors, on the Settings row
  and on HOME + Y; a Pixel Path chosen before shows the FPS line.
- Android preview: four looks (Shelf, Easy, Split, Cabinet); Minimal or Cards from an earlier build open as Split. The
  tab bar has four tabs; Curator comes back as a fifth with Settings → Curator tab.

### Fixed

- **Settings: the row of category symbols stays put.** On small screens (the RG28XX, while charging) a long category name moved onto a line of its own, and the symbols and every entry slid down when you paged with Left/Right or L1/R1. Now each screen uses one layout for every category: a long name is shortened beside its symbol ("Screen", "Help"), or, where even that doesn't fit, every category shows its name on the line above.
- **Android: the pages fit a Retroid Pocket Mini V2 (1240x1080) at 2 and 2.5 dp, at Android's larger font size and in German.** A console's name on the shelf page read "Game…" (the shelf buttons now move along behind a title that is too long for them), the Settings tab read "Einstellung…" (a near-square screen puts its icons over the words, as a phone upright does), "PlayStation Portable · Experimental" was cut in the list and the game card (a step or two smaller; a list row that still cannot hold it drops "Experimental", which the selected game's panel beside the list keeps saying), and the words of Plays with, Licences and the first page without games ran out of room (a step or two smaller, and Plays with takes the room Licences and Save backup already had). Screens that fit render as before.
- **Android: the first start fits square and 4:3 screens.** On a 4:3 or square window (a fold open, a desktop window, a small square phone) the language step tore words ("Deuts / ch", "Franç / ais") or cut them to "E …" and "D …", and Continue read "Fortset…"; the step bar was a row of hairlines. Now the list goes one to a row, the words keep their column or Back and Continue run across the whole width, and only then is the type a little smaller; no word is torn and no language name is cut, in all six languages. Screens that fit look as before; the Odin's handheld view is not touched.
- **The menu click comes with the move again on the ROCKNIX handhelds** (most noticeable on the Anbernic RG35XX family): after a short pause (reading a page, a second or two), the next move's click came up to a second after the picture had moved, so the menus felt slow there. The sound now stays ready for a minute after your last press.
- **A Neo Geo Pocket game starts like a GBA game**: the cartridge goes into the top of the handheld, label to its back, and the power light and the display come on (it was a flat cartridge dropped on the screen). GBA Video, GP32, Mega Duck and Palm games no longer start on a TV, and Supervision, Game & Watch, Gamate, Arduboy, DSiWare and PSP Minis games go into a handheld instead of the crate of games.
- **The PSP's UMD is the right way up**: its shell is straight at the top and rounded at the bottom, as a real UMD looks with its label upright (it was drawn round end up, the wrong way), and it slides into the cover rounded end first with its title readable.
- **Chrono Trigger's game clock on the case**: it was read from the wrong bytes, so a game at 18:44 said "game clock 4:04". The case now shows the clock as the game's own menu does.
- **A system list that can't be read at all no longer leaves an empty shelf without a word.** When `es_systems.cfg` is missing, not readable, has no system in it, or every entry is damaged, pocket-ui uses its built-in list (the standard folders under `/storage/roms`), so games in their usual folders still show. A note on the shelf says the list can't be read, an empty shelf says why instead of "No games yet", and Game check names the file and what to do. Add games and Game check use the same list as the shelf. A settings file that can't be read (and has no backup) is said at the start too, instead of silently starting from the standard settings.
- A Pocket lying dark could light its screen by itself when nobody touched it: stick movements from a moment when pocket-ui wasn't reading (a test tool had paused it) counted once it went on. Now a stick wakes the screen only when it is pushed out now, a stick resting slightly off centre never keeps the Pocket awake, and a controller's motion sensors and touchpad are never read.
- Sealed new games no longer wraps the Curator and Just Play boxes in film.
- Large text on the 1280×720 and 1024×768 screens (and German, Spanish and Portuguese words, which run longer): text no longer ends under the hint bar or runs into its neighbour on Pixel Path, the status-and-rating sheet, Performance & fan (and a port's), Sync, the year and month review, Kids mode, the empty Home, paired browsers, the Wi-Fi sign-in page and the clock picker. Where a page has too much for the screen, the note goes first.
- **Starting a game on a short screen (1024x768: Brick, Smart Pro):** the console is as small beside the case as the cases are, so it no
  longer stands over the title and the case.
- **Starting a game in the Shelf look:** the case that went into the console goes back to its place in the row instead of staying up
  in the air over the shelf as a bare grey spine.
- **Starting an NES game:** the cartridge flies to the console's door in front of it and in full colour, no longer dark behind its lid.
- German and Spanish: Settings → Connections → PC streaming said "No PC paire…" in English when the row was too narrow (Large text, small screens). The value is now short ("Kein PC", "Ningún PC") and a value that is still too long is cut in your language.
- German and Spanish: a busy line with two or three moving dots ("Looking at your games...", "Sending..", "Switching
  file sharing...") is translated like the one with one dot; it showed in English two times in three.
- **TrimUI Smart Pro:** the menus are fast and sharp. Its 1280×720 screen is now painted directly, as the Brick's, instead
  of a larger picture shrunk to fit: a frame on Home takes about 5 ms instead of over 100 on this kind of processor, the
  Retro letters are sharp, and text is the size it was meant to be. Pages that ran into the button hints on 720 lines fit.
- Quitting a game on Cozy (Motion Full): the way back no longer jumps. The picture that switches off like an old TV is now the
  last picture of the game as it stood on the screen, screen frame and black borders included, so the frame no longer
  vanishes at once and the game no longer stands a moment smaller or elsewhere before it pulls together to the line. A
  handheld's display going dark takes its frame with it.
- Cozy: the sound of a case opening now comes when the case visibly opens, about 0.2 s after A, not at the press. Before, it
  was 0.17 to 0.27 s early on every console (most noticeable on the PSP, which comes up and turns round first).
- **Stickers no longer cover the name on a case without box art.** On the printed title card the stickers (the Game of the year ticket, the stars and ticks) move to the nearest free place beside or below the name and the console, or stay off the case when there is none; before, "2001" could lie across the title. The same on the Shelf, the Cabinet, the game box, the picture of your shelf and on Android.
- The Atari 800 is named "Atari 800" on a small title card and a spine (it read "8-bit family"); a name that would be left as a number or a family keeps its maker.
- Android: with the system list missing on the website or the network failing, a download for PSP, DS, N64 or Dreamcast says in plain words that the extra systems can't be downloaded yet (or that the server isn't answering, or to check Wi-Fi) instead of "HTTP 404" or a host name; the systems already in the app are not affected.
- Android: the store listing and the user guide no longer call Nintendo DS experimental or say that every game is copied into private storage; Saturn is listed as bundled and experimental, PSP, N64 and Dreamcast as experimental downloads.

- Android on phones, folding phones and tablets: a game's card kept its five buttons in one row, so on a 411 dp phone they
  read "Favo…", "Turn ov…", "Stick…", "Contr…" (every language, worse at larger text); they now stand in two rows when their
  words need it. Names in Settings rows ("Buscar actualizaciones automáticamente"), the facts of a game ("Herausgeber",
  "Desarrollador"), the sentence in Search, the words of Saves, Licences and Report a problem and the empty pages go a step
  smaller or onto a second line before a word is cut, also on a 720p phone held across. The touch pad's buttons no longer
  lie on each other on a 300 dp-wide phone (N64's Z over R, the face buttons over the D-pad) or on a 304 dp-high one held
  across (Start over B), and the N64's R pill stands clear of its C-up button. On a phone held across, the search keyboard no
  longer covers the search field and the library's side panel no longer writes the game's name over its system line.

- Android: a game's start looks as on the handhelds. The console stands low in the middle of the screen at the handhelds' size, the cartridge or disc comes down into it from above, and the game's picture comes up to 0.3 s sooner after the fade.
- Android: on the way back from a game the case's place on the shelf stays an empty gap, as on the handhelds, until the case comes home into it: before, a black field with the selection's frame showed there. The frame and the shadow under the case now come with it. The window of a big game's first copy no longer comes up over the start's picture; it waits until the picture is over.
- Android N64 keeps its normal audio latency during continuous music. The extra cold-start reserve is disabled because it could remain above 380 ms; short startup and loading audio gaps remain a known limit.
- Android: the actual Saturn/Dreamcast touch painter now shares the Controls-card table, restoring missing face buttons and correct trigger bits.

- Android: size the Saturn cold-start reserve at 132 ms and return it through measured quiet intervals with a short crossfade. N64 and Dreamcast use normal latency without an additional reserve; startup/load gaps remain a known limit.

- Android: Continue works for PSP games. PPSSPP reports a 128 MiB state size until its picture is up, and Continue refused the
  40 MiB state it had saved at quit ("wrong size"); it is now handed over padded to the size asked, as Flycast's already was.
  A damaged, cut-off or foreign state is still refused. Linux gets the same fix for a PSP state that grew past a size step.
- Android: an automatic update check no longer opens Updates instead of starting the game when you press Play. Downloads and installations you have started still need to finish or be cancelled first.

- Developer deployments keep bundled player cores, so GBA on H700 keeps its gpSP default after switching from a public release to a main build.

- Android preview: on a handheld the app no longer turns upright when the device lies on its side. With a controller it stays in landscape.
- Anbernic H700: the speaker no longer stays silent with "muted" in Quick settings after headphones were unplugged or the
  volume was turned all the way down and up again; it also stayed after a restart. A handheld already stuck like this
  gets its sound back on the first start of this version.
- Host sleep monitors and inhibitors end with pocket-ui and close unrelated inherited file descriptors, including after an abrupt exit. Deterministic snapshot lighting now follows the injected fixture clock.

- Brick: Controls and Lights & buttons explain that F1/F2 choose global shortcuts, not game-button bindings. Pressing
  an F key during Controller setup now explains where to change it instead of waiting until capture times out.
- Brick: the mute slider's Does nothing choice now reaches the hardware watcher and volume restore. Existing choices
  are kept, including an older choice saved beside the storage folder.
- SD image uploads require a hash-bound check receipt for every image and its notes, plus a matching release receipt. Existing checked builds can be certified from their original logs and checksums without rebuilding; missing, changed or unchecked files are refused before upload.

- The Ports installer repairs missing or damaged files even when the version is unchanged. A GAMES card interrupted during first-start cleanup keeps its completed split; first-start seed files remain available until their copy is synced.

- **SD card images keep room in STORAGE.** The 0.3.1 programs no longer fitted next to a second copy of the licence texts in the image's 32 MiB STORAGE, and the image build stopped. The licence texts are on the card once (`pocket-ui-info/licences` on the FAT partition); `/storage/pocket-ui/licences` is a link to them. The image check now fails a card with less than 512 KiB of STORAGE left, and the release check works out from the release programs whether they still fit.

- TrimUI Brick: the sound no longer drops out for a moment in the seconds after a wake, while Wi-Fi comes back: the system's
  log messages held it up.

## [0.4.2] - 2026-11-14

### Added

- **Português (Brasil).** pocket-ui speaks Brazilian Portuguese: Settings → System → Language, or right at the first start.
  A device set to Portuguese starts in it by itself.
- **Extra dim.** Too bright in a dark room even at the lowest setting? Turn Brightness down past 5 % and the picture gets
  darker in three more steps (Extra dim 1, 2 and 3), on the shelf, in the menus and in games.

### Fixed

- **Java phone games (J2ME):** the first start of a phone game no longer sits on a black screen and then says "make sure you
  have Java". pocket-ui downloads Java once (about 200 MB) and shows how far it is; B stops it, and without Wi-Fi it tells
  you so instead of failing.
- **Java phone games fill the screen.** Each game starts at its own screen size (176×208, 240×320, 360×640 …) and is shown as
  large as fits, sharp where it doubles; A is the main key (OK, fire) instead of 9.
- **RetroAchievements:** no more fake "Warning: Unknown Emulator" unlock card (with sound) a few seconds into every game.
- **A "&" in a system name no longer empties your library.** A broken entry in the system list is skipped and named in the
  Game check; every other system stays on the shelf.
- **TrimUI Smart Pro:** the menus run smoothly. Its 1280×720 screen is painted directly, as the Brick's: a frame on Home
  takes about 5 ms instead of over 100, the Retro letters are sharp, and pages that ran into the button hints fit.
- **Anbernic RG CubeXX:** the last screenshot in the list is no longer covered by the message line, the power menu shows
  "Sleep" whole at Large text, and "Other games in …" is fully translated in German and Spanish.
- **Continue on Cozy:** an open case plays the whole insert scene too, and its moment waits, still, until the game is in; A
  while the case is still turning starts the scene as well (on H700 handhelds the scene was cut short or skipped).
- **Wi-Fi:** a saved network that lost its password (after setting Wi-Fi up in EmulationStation) asks for the password
  instead of saying "couldn't connect"; you no longer have to forget the network first. The web companion's page says that it needs Tailscale.
- **Remote access (SSH) on a developer device** really starts SSH again after a restart, and the page shows whether it runs.
- German and Spanish: Settings → Connections → PC streaming no longer says "No PC paire…" in English at Large text; it
  reads "Kein PC" / "Ningún PC".
- German and Spanish: "Looking at your games…", "Sending…" and the other loading lines no longer flip to English while
  their dots move.

## [0.4.1] - 2026-11-13

### Fixed

- **Anbernic RG CubeXX:** pocket-ui installs on it now (it was refused). Its square 720×720 screen is laid out on a
  1440×1440 canvas and halved like every other H700 model, so pages fit and the Retro letters stay sharp; the old
  1280×1280 path was too slow for this processor. Experimental: measured on an RG35XX Plus (same chip), not yet played on a CubeXX.
- H700 on ROCKNIX: middle speaker volume levels are audible again. The system volume was applied twice,
  once by PipeWire and once by the speaker DAC. The DAC now only limits the maximum; 100% and silence at 0%
  keep their previous levels. A speaker level inherited from the old curve is corrected automatically on the first start.

### Changed

- Tailscale and Remote access (SSH) are back in Settings → Connections. Sync and PC streaming stay in Settings → Help & tools → For tinkerers.

## [0.4.0] - 2026-11-12

### Added

- **Eject: Quit has a way back.** In the Cozy looks a game now leaves the way it came: a TV picture closes to a line and a dot, a handheld's display goes dark, and the cartridge or disc returns to its case, which closes. Cabinet, Shelf, Easy and Kids Mode accept input at once; any button or a touch skips the effect. Quick and Motion Reduced/Off go straight to the shelf. No new setting.
- **New insertion scenes.** The NES's door lifts and its cartridge slides in and is pressed down; the Game Boy Color, the Master System, the Game Gear and the PC Engine take their cartridges; the PSP turns round for its UMD; the 3DS gets its scene. A case that goes home no longer fades: it turns over in perspective with its edge, a disc case opens its cover in perspective, and a cartridge that turns round shows its edge.
- **Smoother TV switch-on.** The picture opens out of a growing line instead of a step; a Game Boy, GBA or DS game lights its display up (no tube, no tube sound). Same 300 ms.
- **Smoother animations all round.** A console comes up from wholly under the screen, a top-loader's lid is a slab whose edge shows while it opens and shuts, and the way back after Save & quit hands the game's picture over in place instead of jumping.
- **Arcade games have a picture.** MAME, FinalBurn Neo, CPS, NAOMI and the other arcade folders show an upright arcade cabinet on their card, in their case and when the game starts, where its screen lights up. Before, their card was plain and the game went into the crate.
- **A controls card you can read in three seconds.** One picture on every handheld: the buttons in their places with the console's own names (the PlayStation's shapes drawn), faint outlines for buttons the console lacks, and the pause menu key large under it. The Mega Drive, Master System and Game Gear have their names before the first game; a console nobody knows yet gets a short card: "Play with the D-pad and the buttons."
- **Updates:** the UI status file also reports update phases, progress and recovery state; update jobs and notice scheduling use typed states (installed marker formats and power-cut order unchanged).
- **TrimUI Brick: the power button sleeps.** A short press saves the game and really sleeps; the power button wakes it into the pause menu with the game paused where it was. Wi-Fi and Bluetooth come back a few seconds later. Settings → System → Sleep & power switches back to screen off.

### Changed

- **Just Play and Surprise me are one button.** On Home, A on Just Play still starts a game at once; X shows the pick first, on its card with a line saying why ("Never played · you like platformers"), and Right brings another. Just Play has its own switch: Settings → Games → Curator → Just Play on Home.
- **A page "For tinkerers" under Settings → Help & tools.** Tailscale, Sync, Remote access (SSH) and PC streaming moved there; Connections and Games keep Wi-Fi, Bluetooth and the Web companion.
- **The Curator's depth is for the Enthusiast profile.** A new Pocket starts without the Lens, smart shelves, Echoes and Merge versions; Settings → Games → Curator or the Enthusiast profile turns them on. A Pocket set up before keeps what it had.
- **"Easy to read" is now "Big text"** (German "Große Schrift", Spanish "Texto grande"). The Easy look keeps its name.
- **TrimUI Brick is no longer a Beta.** The card and the release notes say "TrimUI Brick".
- A downgrade is never offered to an unstamped development build.

### Removed

- **Four looks instead of six: Minimal and Cards are gone.** Shelf, Easy, Split and Cabinet stay. If you had Minimal or Cards, pocket-ui starts in Split and says so once.
- **The Pixel style is gone.** Style is Barlow or Retro; if you had Pixel, pocket-ui starts in Barlow. Retro Pixelify keeps the Pixelify letters.
- **Over the game, Pixel Path is for enthusiasts.** Its level comes with Settings → Games → Curator → Pixel Path; everyone else has Off, FPS and FPS + sensors.
- Experimental Steam Deck and dual-screen support, the MTP controls, the unused Store page, system-update actions, Up next, custom labels, the pause-menu memory-card switch and the idle slideshow.

### Fixed

- A PSP state that grew past a size step is handed over padded to the size asked, so Continue no longer refuses it ("wrong size"). A damaged, cut-off or foreign state is still refused.
- TrimUI Brick: the sound no longer drops out for a moment in the seconds after a wake while Wi-Fi comes back, and a game's sound survives the output reopening; the native PCM stays stopped until the first sound is queued and while the pause menu is open; a game's audio is closed before the display goes dark.
- TrimUI Brick: a dark panel whose brightness note was lost is recovered.
- TrimUI Brick: PlayStation games start right away again. The very first start of a PS1 game could hang while the player set up its memory card on the card's FAT file system (also in 0.3.2); the player's file reads and writes are buffered now.
- Developer deployments keep the bundled player cores, so GBA on the H700 keeps its gpSP default after switching from a release to a main build.
- Notice snapshots, Spanish "Help & tools" line at Large text and the Settings paths in German and Spanish follow the row and category names.

## [0.3.2] - 2026-11-10

### Added

- **Retro has new letters: Departure Mono.** Even, square pixel letters, sharp on every screen. Whoever has Retro on gets them with this version. The rounder Pixelify letters stay one step away: Settings → Look → Style → Retro Pixelify.
- **PortMaster games on TrimUI.** Settings → Games → Extras → PortMaster games offers PortMaster as an explicit one-time download (about 110 MB of pinned archives, Wi-Fi, at least 700 MiB free while installing; pinned Python and PortMaster archives, checked by size and SHA-256, unpacked safely on the FAT32 card), then the same Browse/Install/Remove lists as on ROCKNIX. Ports start from the Ports shelf through a private chroot with GNU Bash (source in the TrimUI sources zip), hand the display to the pause menu (Continue, Options, Quit; Performance and Quick settings), stop every process of their session on quit, screen off or a UI crash, and never download during a game. The runtime stays beside `app/` across updates; X then A removes it and keeps games, their files and settings.
- **Extras:** Settings → Games → Extras brings Box art, Pictures, PortMaster games, optional TrimUI Cheats and the Starter pack together; the last first-start page and an empty Ports shelf point there. Optional downloads share one cancellable lane: B stops, checked checkpoints resume, nothing downloads while a game runs.
- **TrimUI cheats are an optional download.** Extras → Cheats, or Cheats in the pause menu when the database is missing, offers **Get · 30 MB** (the pinned libretro cheat database, 31 367 177 bytes, Wi-Fi); opening a page downloads nothing. The row shows progress, checking and saving, "Cheats need Wi-Fi once to download" when offline; B stops safely and the next try resumes. Downloads are checked (size, SHA-256, usable contents) before use; the TrimUI worker keeps network output in RAM and writes the card in paced checkpoints. A database already on the card stays usable offline and survives app updates; removing it keeps each game's cheat switches. The TrimUI card and the regular update no longer include the pack (28.4 MB less on the first update); games without cheats still say so, without a download.
- **TrimUI Brick Pro, experimental.** The shared TrimUI card detects a Brick Pro and uses the Brick screen, the Smart Pro's analog input, and F1/F2 as their own keys (the old L3/R3 save/load shortcuts only on a confirmed Brick). Standby pauses the stock input daemon. Slider and light controls stay off there. About says "experimental"; Report a problem adds the input devices and the end of the start log.
- Menu sounds and haptic ticks come from one place per page: recent games, a card's status picker, console pages, quick settings and the power menu, Date and time, Sleep & power, Updates, Starter and every first-start step now tick and click like the rest (haptics stay off by default).
- TrimUI Brick: Controls and Lights & buttons explain that F1/F2 choose global shortcuts, not game-button bindings; pressing an F key during Controller setup says where to change it.
- Updates download from GitHub first and fall back to pocketui.xyz: the Brick always, ROCKNIX handhelds through a signed preference (the list still names the website first for versions up to 0.2.5, which know no other source).
- Settings → Connections → Sync shows a paused folder on its row ("Paused") and says whether pocket-ui paused it for a game. X resumes it when you choose to (GameCube & Wii saves: both folders); nothing is resumed while a game runs or while Syncthing isn't answering.
- `web/`: the source of the browser demo at pocketui.xyz/try (pocket-ui built for WebAssembly with its own menu sounds).

### Changed

- The release programs are about 2 MB smaller (full link-time optimisation, same speed in the measured start, frame and audio runs).

### Fixed

- The first start no longer sends you to "put them on the SD card in its roms folder" on a handheld whose card a computer cannot read. It says Wi-Fi or a second SD card, and that Windows' "format the disk" question is answered with Cancel. The GAMES-drive cards and the Brick keep the card-in-the-computer sentence (Brick: its Roms folder), also on Add games.
- Extras: every row's explanation is painted whole above the hint pill (Box art's ended in "…" on the Brick; Pictures and PortMaster in German and Spanish at 640×480).
- Anbernic H700: the speaker should no longer stay silent with "muted" in Quick settings after headphones were unplugged or the volume was turned all the way down and up again; a handheld already stuck like this should get its sound back on the first start of this version.
- A game started while the device's audio output is stopped by a full mute no longer stalls: the first wait for the output is limited to two seconds, inaudible sound is dropped, and when the output runs again fresh sound fades back in instead of replaying the muted backlog.
- A button let go on another page no longer acts there: START or SELECT let go over the power menu no longer opens Settings or Recent games behind it, and a held direction only repeats while the page it was pressed on is in front.
- Failed saves and loads are reported honestly: a failed exit save is not acknowledged as done, a load without its "Before load" copy is refused, an Auto save only rotates into "Earlier" once it is really written, and the notices appear in English, German and Spanish. Shortcuts pressed while suspended are dropped, touch is masked while the screen is dark, and standalone resume progress is bound to its launch.
- German and Spanish: game and console names are never translated. Cases, covers, spines, details headers, search rows, related games, the chooser and fitted captions carry the name as the literal text while the interface words around it are translated ("Search" the game versus "Suchen" the menu; "Game Boy Color" no longer becomes "Spiel Boy…").
- Cards: neighbouring console names stay whole in large Retro, printed game names fit the title band, subtitles and Spanish system facts stay inside their columns.
- Achievements: the complete progress counts have their own line; the full point total stays visible in Retro.
- Manual: focused links keep readable contrast in Retro and both appearances.
- Date and time: B from a region's cities returns to that region; with network time synced, A explains it and the bar names A.
- Notices (low space, newer pocket-ui, "New in this version") and touch on the Cabinet's cases wait for a shelf with nothing over it.
- TrimUI Brick: the mute slider's "Does nothing" choice reaches the hardware watcher and the volume restore; an older choice saved beside the storage folder is kept.
- ROCKNIX: the Ports installer repairs missing or damaged files even when the version is unchanged; a GAMES card interrupted during first-start cleanup keeps its completed split, and first-start seed files stay until their copy is synced.
- A save-sync pause held for a game is resumed at the next start, with retries after short failures (never guessing ownership of an unrecorded pause).

## [0.3.1] - 2026-11-08

### Added

- An optional Game Boy Advance SP look in Settings → Look → Cozy extras → GBA console. The choice is saved and changes the console pictures throughout the app; the classic GBA remains the default. At launch the SP opens, then the cartridge turns label-side down and slides into its initially empty bottom slot.

- **Updates tell you, quietly**: Settings → System → Updates has a switch, "Check for updates automatically" (On). When on, pocket-ui looks at most once a day (and once after it starts), only with Wi-Fi, never during a game, and a small dot on System and Updates says a newer version is there, next to the once-per-version note on the shelf. "Install pocket-ui …" now asks first ("Install now" or "Later") and suggests the charger when the battery is under 20 %. Off asks the server nothing at all.
- **Cards from other systems work as they are.** Next to the usual folders, pocket-ui reads a folder with the name another system gives ("Game Boy Advance (GBA)", "GBA", "Sega Genesis", "Nintendo Game Boy Advance"), in place and without a rename. Box art already on the card (`images`, `Imgs`, `.media`, `covers`, a gamelist's pictures, the media folders other frontends keep) is used before anything is downloaded, boxes before mixes before screenshots; nothing on the card is written.
- **TrimUI Smart Pro, experimental (feedback welcome):** one TrimUI card for the Brick and the Smart Pro. It finds which
  of the two it is and sets itself up for it: 1280×720, both sticks for menus and games, no Brick-only keys or lights.
  About says "experimental", and Report a problem includes what helps us most there (the input devices and the start log).
  The card zip is now `pocket-ui-trimui-card-<version>.zip`. On a Smart Pro S the card says it doesn't run there yet.
- **TrimUI Brick: cheats work.** The libretro cheat database is on the card and in the update (a pinned subset with its notices), the Cheats page in the pause menu lists a game's cheats, and a game without any says so instead of showing an empty page. Tried on a real Brick with GBA (gpSP and mGBA), SNES and Game Boy Color games: cheats on, Continue, Save and Load, Quit.

### Changed

- TrimUI Brick: the Normal text size is one step larger (hint bar 21 → 25 px, body 28 → 31 px, Settings explanations 30 → 32); H700 and ROCKNIX handhelds are unchanged.
- TrimUI Brick: the interface draws more smoothly (scrolling 34 → 43 frames per second in the measured journey); idle CPU is the same.
- An empty Bluetooth list says to put the device in pairing mode and search; sparse libraries show a note instead of an empty place.

### Fixed

- Brick: the start picture no longer stays running in the background for ten minutes after the Brick switches on.
- Starting a PlayStation, Saturn, Dreamcast or GameCube game in Cozy looks like the real thing: the disc's case opens and the disc is lifted off its tray instead of sliding out of a closed case, it is carried flat, label up, and lowered onto the spindle (it no longer floats upright and flips over), it is thin and printed to the rim (PlayStation, Saturn) instead of a black-ringed puck, the Saturn's and Dreamcast's discs are as wide as the real ones next to their consoles, and the Saturn's lid is black underneath too. The open lid of the PlayStation, Saturn and Dreamcast comes up out of the console's rear wall instead of floating above it like a second disc. The PSP, whose UMD goes in a door at its back, no longer shows a disc dropping on its screen: its start lights it up until it has its own animation.
- A game's long name is shown whole beside or under its cover in the Shelf, Cabinet, Cards, Split and Easy looks: "The Legend of Zelda" big and "Ocarina of Time" smaller under it, up to three lines, instead of "The Legend of Zelda - …" cut after two. The line under the name ("Not played yet") no longer moves while you scroll.
- Names on the spines of the Shelf and the Cabinet are whole or tell the game apart instead of "Conker's B…", "Mario Kar…" (three of them) and "The Legend…" (twice): a smaller size step, no leading "The", "Ocarina of Time" for "The Legend of Zelda - Ocarina of Time", "Kong Country 3" for "Donkey Kong Country 3 - Dixie Kong's Double Trouble!"; "…" only when nothing else fits.
- Names in the search results are whole or tell the game apart instead of "The Legend of Zelda: Link's Aw…": a size step smaller, no leading "The", then "Link's Awakening DX" for "The Legend of Zelda: Link's Awakening DX" (so it never reads like the plain Link's Awakening); "…" only when nothing else fits.
- ROCKNIX installs and updates keep the previous programs available if interrupted, including a rebuilt package with
  the same version and an older installation with loose program files. The package installer finishes writing the
  programs and boot launcher to the card before switching to them.
- Text that was cut off now fits, in English, German and Spanish, Barlow and Retro, normal and large text: the LED hint, the Port files heading, Wi-Fi "other ways", Sleep, the info page's facts and notes, the player-assignment hint, the welcome heading, empty-search hints, N64 controls (R2/C), the start-price heading, system and console names (in lists, on console pages, on narrow Curator cards), the "more games in this series" heading, Tailscale help, the first start's device paragraph and Safe mode's "Switch off". On the Brick additionally: Home facts and hints, Info rating and saves labels, Credits, the password keyboard's privacy note, "Entrar", Extras without Wi-Fi, Pixel Path, Performance, Sleep.
- Long game names are whole in the details header too (up to three lines; cover, year and facts stay put); the NES info header keeps its year beside a long console name, with or without the favourite mark.
- Cartridges go into their console label-away (also Game Boy, Game Boy Color and DS), with their real back sides; a console's open lid stands up out of its rear wall.
- Retro: the letters C and c are open, Z has its diagonal and the 5 a flat top in the bundled Pixelify Sans.
- Just Play's card in the Cards look (and its panel in Split) no longer prints its short line ("One press") over its name at Large text in Retro or in German and Spanish: the line wraps or gets smaller instead of ending in "…".
- Cabinet: the line under a game's name and its subtitle stay clear of the "Continue" word beside it, also on the Brick's 1024x768 screen.
- Brick: the system no longer writes every log message to a slow hidden serial port. That held up the sound for a moment while Wi-Fi reconnected, and other Brick systems traced rare freezes to it.

## [0.3.0] - 2026-11-07

### Added

- **Retro style**: Settings → Look → Style → Retro turns every menu into an old handheld's: pixel letters everywhere,
  chunky pixel frames, a flat selection bar with a small cursor, little colour icons for the Settings categories and the
  pause menu, short blips as menu sounds, and two colour sets of its own, Cocoa and Pea (dark and light). The shelf, the
  box art and Continue stay as they are. Numbers use clear LCD-style digits and the pause menu, Save and Load, Options and
  game notes fit at every size. The Font row is now called Style. After the update a "New in pocket-ui 0.3.0"
  card offers it: A ("Try Retro") switches it on, B leaves the style as it was.
- **TrimUI Brick**: pocket-ui runs on the TrimUI Brick from a microSD card of its own. Unzip the card download onto an
  empty card, put it in, switch on; the Brick's stock firmware is not touched, and with your usual card back the Brick is what
  it was. The shelf, pause menu and settings fit its 1024x768 screen; Wi-Fi, Bluetooth pads and headphones, Kids Mode, games
  from your phone, Tailscale and Sync are there, F1 and F2 are quick save and load, and the mute slider and lights work.
  Updates come over Wi-Fi and replace only pocket-ui's own folder: your games, saves and settings stay, a new version that
  doesn't start goes back to the one before, and a power cut during an update is recovered at the next start. Tested on one Brick so far; tell us what you find.
- **A shorter first start**: your language, Wi-Fi, your games, how they stand. The time zone is guessed while the Wi-Fi
  page is up and only asked when there is no clear guess; Box art is one switch on "Your games", which says what it found;
  the look comes last, shown with your own games: the layouts to choose from, with Style (Barlow, Pixel, Rounded, Retro),
  Colours and Appearance under them and the previews changing as you go, Retro's Cocoa and Pea included. "How do you like to
  play?", the feature cards and the separate Extras page are no longer in the first start (Settings → Help & tools has
  them). "For a child…" is a row on the first page; Kids Mode's steps come after the games, never with an empty shelf. Help &
  tools has **First-start setup** to run it again. The time zone is asked once (Skip counts), Wi-Fi opened from the phone
  page leads back to it, the time zone search knows German and Spanish city names (wien, viena), games you send during the
  setup stand in the look, and the first shelf has no "new games" toast for them. "Your games" names each console.
- **Controller setup**: each controller gets its own layout, kept for its identity through reconnects and player changes
  (Settings → Playing → Buttons → Controller setup, also Pause → Options → Controls). It captures analogue triggers and
  swaps a button that is already in use. SN30 Pro, Pro 2, Xbox, DualSense and Switch Pro are recognised with their SDL
  layouts, including brake/gas trigger axes and right sticks on Z/RZ. Disconnected players keep their seats; ROCKNIX's SDL
  Dolphin and ARMSX2 get the same layouts through separate virtual player pads. Azahar keeps its own controller setup (its
  buttons are bound to the built-in pad), and a game starts even when the virtual pads can't be made.
- **Test buttons** (Settings → Help & tools): every button, trigger and stick of each connected controller lights up while
  pressed, with what the last press does in menus and in games after your layout; hold HOME for 2 seconds (or B and START)
  to leave. In Retro the hints before the first press stay inside their panel.
- **A newer pocket-ui is said once on the shelf**: "pocket-ui 0.3.0 is ready. Your games and settings stay." A opens
  Settings → System → Updates, B closes it. Once per version, a little after the start and only with Wi-Fi, never over a
  game, a page, the first start or in Kids Mode. It only reads the signed update list the Updates page reads;
  `{"off": true}` in `update-hint.json` stops it.
- Wi-Fi: a saved network has a menu with Connect and Forget.

### Changed

- **One control scheme everywhere** (`docs/UI-SCHEME.md`): Up/Down move through every row, Left/Right change the focused
  one, A opens or confirms, and B goes back one step and does nothing else. The first start follows it too: B goes back a
  stage (before, it skipped forward), and every way on is a row you can reach with the D-pad: Scan again, Continue or
  Continue offline, For a child, Looks right / Choose another zone. Shortcut keys (X, Y, L1, L2, START) are named when there
  is room and are never the only way to anything. START still skips the rest of the first start, L2 switches Easy to read.
- **Every menu is reachable with the D-pad.** A new test walks every Settings page and setup page with the D-pad and fails on
  a row it cannot reach. It found Settings → Look, where Up/Down only turned the layouts: Appearance, Motion and Animations
  under them are rows now, B cancels a look you were trying out, and the hint bar names the keys of the row in focus. The
  hint bars name only keys that do something there: no A where nothing is waiting or there is one choice, Left/Right on
  rows that take them, and no arrows on values you can only read.
- **Where was I?** waits for a button: the deadline of about four seconds is gone. The press that dismisses it starts play
  and does nothing else.
- Faster Quit and sleep saves in pocket-ui's own player: automatic moments are compressed before the durable write. Older
  raw saves still load; manual slots keep their format. Downgrading to 0.2.x starts from the in-game save without
  overwriting the compressed moment. Linux, Deck and Android share the format.
- Still menus sleep between visible changes. Long selected names and Split previews make one pass and settle; toasts,
  notices and the second-screen window stop requesting frames while still. Menu audio closes after browsing stops.
- A game still loading after three seconds shows "Loading the game…" with a spinner, on every Linux device.
- Update downloads can use signed alternate servers, stop after 30 seconds without progress, and show connection and
  verification phases. A slow but steady download (a system update, weak Wi-Fi) is no longer cut off after five minutes.
- Updates come from pocketui.xyz by default for every pocket-ui version, with GitHub as a signed backup.
- Runs on starts with a "Default (…)" entry, the way back to the default emulator for a game or a console.
- Settings → Look lists the layout first, then the style; Help & tools has First-start setup and Test buttons.

### Fixed

- **Sound at the start of a game**: the first moments of a game's sound are no longer cut off while the output connects,
  and a game restored from a Continue moment plays its opening sound whole. PAL games such as PlayStation titles keep their
  sound after Resume too, including after pausing again and again.
- Controllers: the built-in buttons of the supported handhelds keep their measured layout when a USB or Bluetooth pad
  reports the same identity; a controller that drops out during a game gets its player back.
- Switch off after sleeping only switches off with the game saved just before: a save that fails, or a game in RetroArch
  (no moment for Continue), keeps the Pocket asleep instead of closing the game. On the Odin 2 Mini the screen output comes
  on first, so the save can run.
- Games that stop answering Pause, Quit or SIGTERM close through an independent guard, including stalls during loading,
  Continue and teardown; the previous saved moment stays. A game waiting behind a switched-off screen is no longer taken
  for a stalled one. Jeanne d'Arc defaults to standalone PPSSPP on ROCKNIX to avoid its libretro build's opening-movie hang;
  explicit emulator choices still win.
- Saves are harder to lose. A Continue moment that the card left damaged gives way to the moment before it, with a note,
  instead of being thrown away together with it at the next Quit. A moment that doesn't fit on a full card is said over the
  game and on the shelf. An in-game save the card can't read at the start is never written over.
- A power cut right after an update can no longer leave empty programs behind: the new version is written to the SD card
  before pocket-ui switches to it, and checks that its game player starts before it keeps itself; otherwise the previous
  version comes back.
- Updates check the SD card first and say how much room is missing instead of failing with "Check Wi-Fi"; a download too
  slow for its time says so, a wrong clock is named as the reason a secure connection fails, and a part left by a power cut
  that turns out bad is loaded once more on its own.
- 3DS: Save & quit no longer waits 16 seconds after the save for Azahar to be forced shut. Its window comes to the front for
  the close, and the wait for a signal Azahar ignores is gone.
- First start and screens: the welcome and "Your games" keep clear of the hint bar on a 1024x768 screen (the Brick), the
  Spanish welcome fits small screens with large text, and Add games keeps the selected tile in view on short screens.
  "Report a problem" and search no longer fail on logs or game names with unusual letters. A saved Wi-Fi network that a
  fresh scan doesn't see no longer disconnects the current one.
- German and Spanish wording fixes from the 0.2 review.

## [0.2.5] - 2026-11-07

### Fixed

- Pokémon Ruby, Sapphire and Emerald on gpSP keep time while the game is closed, including after loading an older moment.
- Start over keeps the cartridge clock in Pokémon Gold, Silver and Crystal on Gambatte.
- A crash after a game has shown a picture keeps pocket-core and Continue. A failed start may try the system emulator once; the next start tries pocket-core again, and existing moments prevent an automatic switch.

## [0.2.4] - 2026-11-06

### Fixed

- Continue moments skipped after an emulator or game-file change, or refused by a core, stay in a free slot past the next Save & quit. With every slot full, they wait safely for a free one.

- H700 GBA games without a Continue moment keep using mGBA when their newest save slot belongs to mGBA, so existing slots still load.

- Ordinary games no longer launch periodic PipeWire diagnostic helpers; measurements start them only when requested.

## [0.2.3] - 2026-11-06

### Fixed

- On H700 with the affected ROCKNIX audio configuration, system volume also controls the speaker DAC,
  with a reduced maximum and physical mute at zero. Headphones keep their Line Out path; external mixer
  changes and final mute are preserved. Gain changes ramp without per-step processes; volume overlays and hidden
  shelf redraws are suppressed during H700 games. Battery retains normal game speed instead of halving the CPU
  limit. Hardware loudness and timing validation remains pending.

## [0.2.2] - 2026-11-06

### Fixed

- Game audio uses prepared high-rate filters with ARM64 NEON. When a frame is late, queued samples stay audible
  and only the missing tail is filled with silence. The first stream opens with the configured cycle buffer.
- Anbernic H700 audio uses a 1024-frame graph cycle, a 48 ms software queue and a 64 ms PCM buffer for more
  scheduling margin. Audio diagnostics distinguish queue waits, output errors and unavailable measurements.

## [0.2.1] - 2026-11-06

### Fixed

- Game Boy Advance on Anbernic H700 handhelds uses gpSP in pocket-ui's own player, keeping the pause menu, picture slots and Continue. Existing mGBA Continue moments and saved emulator choices stay with their core. Games use full CPU speed under Auto and restore the previous profile on exit.

## [0.2.0] - 2026-11-05

### Added

- **Zoom** (pocket-ui's own host): the frozen picture of the game 2x larger, 3x with A, moved with the D-pad, B goes back. It uses the picture the menu already shows behind it, so the game does no extra work, and it fits every screen size. It is a row of Pause → Options (next to Picture and Controls) and stays off the pause menu's first page unless Easy to read is on or Settings → Sound & feel → **Zoom in the pause menu** is. Options → Shortcuts → **Zoom** adds HOME + X, off by default: the picture larger at once, B back into the game.
- **Hold to toggle** on Options → Controls: pick a console button (run, for example) and one press holds it down for the game, the next lets go. Saved per console or per game like the other Controls lines, for every player; nothing stays held across a pause.
- **Easy to read**, the last card in the Tour (after its six basics): Large text and Reduced motion in one switch (the same two settings as Text size and Motion, which stay in their rows).
- **Where was I?** Back to a game after more than two weeks, a quiet card on the picture of your moment says when you played it last ("Last played 3 weeks ago"), how long you have played it, and your note from the game card if you wrote one, while the moment loads. It never asks anything. On pocket-ui's own host the game waits at your moment for about four seconds, silent and still, so you can read it and miss nothing; any button plays at once. Easy shows it plainly, Kids Mode not at all. Settings → Playing → **Remind me where I was** switches it off.
- **The controls card**: a drawing of the Pocket's buttons with what each one is on the console (SNES Y X B A, GBA A B L R, PlayStation Cross Circle Square Triangle with L1 L2 R1 R2, the Nintendo 64's A, B, Z and C buttons on the right stick), your own changes from Options → Controls marked, and the HOME keys (menu, save, load) under it. It comes once at the first start of a console (any button goes on to the game), as the **Controls** row on a game's card, and as the first line of Options → Controls in the pause menu. The names are the emulators' own (read from their button lists) or, for a console that ran before, from its first game; German and Spanish follow.
- **Steam Deck: the package is 0.2 now** (bundle and Flatpak from `deploy/steamdeck/`, one-line install in docs/STEAMDECK.md), built for its 1280×800 screen: every 0.2 page above is rendered and checked at that size. The controls card prints the Deck's own letters and draws its back buttons; the shipped Steam Input layout (**pocket-ui** under Controller settings) makes L4/R4 repeat the bumpers and L5/R5 the HOME key, so the Steam button and the "..." menu stay Steam's, and the trackpads work as a mouse and a scroll wheel in the menus (the touch screen the same way). Games pocket-ui plays itself continue where you quit, with open cases and "Where was I?" — their moments and the BIOS files now live in pocket-ui's data on the Deck (the launcher links your EmuDeck/RetroDECK BIOS in), and RetroDECK libraries are found like EmuDeck ones. The Deck's power button suspends as before, but the running game's moment is written first, as sleep does on the handhelds. Not run on a Deck yet: the list of what its first session must confirm is in docs/STEAMDECK.md.

### Fixed

- PSP: system dialogs like saving now show on a fresh card. pocket-core copies PPSSPP's missing atlas, VFPU tables and fonts from ROCKNIX into `roms/bios/PPSSPP` before a PSP game starts, and never replaces a file you already have there. The replaceable files copy without waiting for an SD flush, avoiding a long first-start pause; later starts repair missing or short seeded files.
- Options: Restore defaults and Keep for this console wait for pending changes before deleting overrides, so a slow card cannot bring back the old game settings.
- Options → Controls describes the controls card in fewer words.
- Polish before 0.2: the pause menu's game name is a plain title, no longer a band that looked like a second selection; the save warning under it is one short line, so the rows keep their spacing at 1024x768; the controls card's shoulder buttons are small labelled pills instead of wide empty-looking fields, and the D-pad and left stick labels share one size; the Easy look names a game's genre in German and Spanish ("Action" instead of "Action game"); "Surprise me" fits on its case at 1024x768; the "Added to Favourites" toast on Home sits at the bottom instead of over the game's name; the Picture page's "Whole screen" caption is never cut; the empty Tools page says it plainly, without a folder path.
- Controls card: continuing an existing game starts immediately; the once-per-console mark survives interrupted writes, and the first-start card always continues after twelve seconds or a button press.
- The return reminder skips on an early press, releases a failed picture or resume immediately, and never holds a fresh start because an old preview remains. Pause, sleep and screen off end its launch hold; ordinary launches keep their original safety limit.
- Playing's category summary includes the reminder and correctly omits performance on Steam Deck.
- The Tour's cards show the way to a setting whole: on 1024x768 with Large text the German "Easy to read" card cut its two-setting path after three lines and ran into the hint bar. The type of the path now steps down (28, 24, 21 px) and, last, the choices get lower, before anything is cut; the Spanish description of that card fits its two lines.
- SD card images give their handheld a name of its own on the network (`pocket-mini-v2`, `pocket-rg35xx-plus`, `pocket-rg35xx-sp`, `pocket-rg28xx`, `pocket-odin2-mini`, ...) instead of one shared name, so two handhelds on one network or Tailscale can be told apart.
- Cabinet on 1024x768 and 1280x800 screens: the chosen case is shown at a proper size again, with the TV beside it. A tall shelf (SNES, PlayStation 2) had left a 40-line chip and no TV; now the shelf is drawn smaller on these two sizes and the title sits a little higher, so the case, the TV and the whole spine titles all fit.
- **PSP: Quit after Load no longer hangs.** PPSSPP could wait for a frame while pocket-core waited for it to pause, so the exit save never finished (Wild Arms XF, Crisis Core). pocket-core now watches the exit save: if the core has not answered after 20 seconds, the game closes using the newest moment already on the card, and a newer in-game save is still protected when you continue. Those two games also start with GPU read-backs skipped, which avoids the wait; a read-backs choice you made yourself is kept.

### Changed

- The Xbox core (hakuX) now comes from the [hakuX-Linux](https://github.com/robbyczgw-cla/hakuX-Linux) fork, branch `linux-1.3.0` (commit `035ec48`): hakuX 1.3.0 with the Linux/libretro port by portare-ch and our fixes. Source, build recipe and checksums: [docs/XBOX.md](docs/XBOX.md), `hakux/SOURCE.txt`.
- **The hint bar never shows a key without its word**: at most four hints (Easy three), and where they don't fit whole hints go, the least needed first (A, B, HOME and START last). Home shows HOME for the quick settings; Easy shows A, HOME and START; the pause menu keeps START (the way to the quick settings) and drops SELECT first on a narrow screen.
- **One rule for messages**: a short confirmation is a toast that stays 2 s at the least and longer with its length; what went wrong ("Could not save: is the SD card full?", a game that did not start) is a card that stays until A, B or a tap closes it ("Press A to close."), over every page of the shelf.
- **Pause menu → Options has no Save changes page any more.** A change applies to the game and is kept at once, as everywhere else. **Keep for** (this game, this console) says where; **Restore defaults** asks for a second A. Files you saved before keep working. Runs on keeps its own Save changes.
- **Options → Picture has a Look row** (second, after Screen scaling) instead of Screen sharpness and Screen effect: **Clean · Smooth · Soft · Bloom · LCD grid · Custom** on handhelds and **Clean · Smooth · Soft · Bloom · Scanlines · Old TV · Custom** on TV consoles, arcade and computers. Each Look sets sharpness and effect together; **Custom** opens **Sharpness** and **Effect** below it, with every effect. The effect **CRT** is now called **Old TV**, **Soft glow** **Bloom** and **Smooth pixels** **Smooth**. The line at the bottom explains the Look you chose, not the whole row. The same rows are on a game's card (This game).
- Nothing you saved changes: the Look is worked out from the saved sharpness and effect when the page opens (Soft with an effect, or a grid on a PlayStation, shows as Custom with its rows open), no new setting is written, no picture changes, and Restore defaults and every console's start are as before. Choosing the LCD grid Look on the Game Boy Advance also turns LCD colours on.
- Screen frames are unchanged. The manual's Picture chapter and the German and Spanish texts follow; Pixel Path names the effects the same way.
- Game sound is converted to 48 kHz with a windowed-sinc filter instead of linear interpolation: the mirror images of high notes that the old conversion folded back into the audible range are gone (strongest foreign line under -90 dB, was -5 to -60 dB at 32 kHz cores), and the highs stay level up to 0.45 of the core's rate. About 1 ms more delay, no audible CPU cost. `POCKET_CORE_RESAMPLER=linear` brings the old one back.
- First start: "Your N games are on the shelf." counts only games you put on the card, not the entries a handheld brings itself (the Steam list of the Odin 2 Mini).
- The starter pack, search and the Settings page say "already here", "your games folder" and "this handheld" instead of "your SD card", which was wrong on a handheld with internal storage.
- The pause menu says why a row is grey: "No save in slot 1 yet" on Load, "keeps a moment every 5 min of play" on Earlier. The battery line says "Full" on the charger with a full battery, not "Charging".
- The Tour (and Choose for yourself) starts with Continue where I quit, Continue your last game, Motion and the menu sounds; the Curator's cards come last.
- The first page of the manual no longer names a single device.
- On Home, one line says what the Curator and Just Play are the first time the highlight reaches them.
- One selection in every list: Settings, quick settings, Options and the other pages mark the selected row with one sheet of paper across the row (it was a paper pill running into a grey band). Over a game the system's colour is a short stripe at its start.
- The arrows in lists are drawn, not the letters ">" and "‹ ›". An entry that opens a page shows its arrow on every row (quieter when not selected), so pages and switches are told apart at a glance; the hint says **A Open** or **A Change** (was "Switch").
- Shelf look: the selected case rises higher out of the row and a strip of light marks where it stood, so it stands out among cases of one colour and on 640x480. The grey Super Nintendo boxes have their band in the system's lilac instead of dark grey and no longer look switched off.
- Page titles over a game (Options and its pages, Players, Pixel Path, "Couldn't save. Quit anyway?") and the game's name in the pause menu are in the same large title type as Settings. The pause menu's items start under its title instead of floating in the middle of the screen.
- Covers are found for 39 more systems (playlist names for the box-art look-up) and the start of a name matches too.
- Faster and calmer in the background: the library is scanned once and its folder types are reused, battery history is written in batches and flushed when the handheld sleeps or quits, and the picture you just asked for is drawn before older requests.
- The pause menu no longer waits when the screen size is only provisional at start on small panels.
- 1024x768 in Normal text: safe mode's choices, a Pixel Path stage's paragraph, the game card's columns and bare hint keys fit; the manual's tables break words that cannot stay whole, so "coming from" no longer runs past the edge.

## [0.1.14] - 2026-11-03

### Added

- Box art for many more systems (3DS, Wii, Wii U, PS3, Neo Geo, Amiga, C64, MSX, 3DO, Jaguar, Atari 5200/7800/800/ST, ColecoVision, Intellivision, Vectrex, ZX Spectrum, DOS, ScummVM and more, plus the Microsoft disc system), and a name that is the start of one game's title ("Top Spin" for "Top Spin Tennis") finds its box. Files ending in `.xiso.iso` match by their game name.

- Settings → Look → Screen colour: the screen's white from Cooler 10 to Warmer 10 as a row of its own, the same setting as SELECT + Vol. Left/Right change it at once, A goes back to Neutral.

- Two more **Screen effects** (Options → Picture): **Soft glow** puts a soft halo around bright parts and leaves the rest clear (no lines, no mask), and **Smooth pixels** rounds one-pixel stair-steps on slanted edges while flat pixels and pixel art stay sharp. Both are one pass in the existing picture shader, even at every size.

- Game facts (year, developer, genre, players, and the Wikipedia text once online) for 15 more systems: Neo Geo, Neo Geo CD, Amiga, C64, ZX Spectrum, Atari Jaguar, Atari 5200, Atari 800, 3DO, ColecoVision, Intellivision, Vectrex, PS3, PS Vita and Wii U.

- Console pages (X on a system, with Credits & links) for the Amiga, C64, ZX Spectrum, Atari 5200, Atari 8-bit family, PS3, PS Vita and Wii U, and short pages for PICO-8, TIC-80, ScummVM and DOS that say what they are: not consoles but programs. Each fact names its source (Wikipedia, Wikidata).

### Changed

- The game's full card says when a moment is waiting where you quit ("Continue: 2 h ago", under Save slots, or as its own row for games without slots), by the same checks as the open case on the shelf. Nothing is shown without one.
- Screen frames (Options → Picture → Screen frame) carry the names of the consoles they draw: Brick is **DMG**, Pocket slim **GB Pocket**, Shell **GBC**, Wide **GBA**, Clamshell **GBA SP**, Twin **DS**, Gloss **PSP**; their colour rows are renamed to match ("DMG colour", …). A frame shaped like one console is offered for that console's games only. Swan, Watch and Goggles are gone from the list (Auto still draws them for WonderSwan, Game & Watch and Virtual Boy; a game that had one chosen now uses Auto). Saved settings stay valid.
- Echoes (More like this), the Lens and Up next now also know the feel of about 840 games on one more system, which had no tags before.
- A game card without a description now says why: "No Wikipedia article for this game" (nothing to wait for), or "Offline: the description comes with Wi-Fi" (it comes with the next connection). English, German and Spanish; before, the card said nothing or an English error word.

### Fixed

- 1024x768 (TrimUI Brick) in Normal text: safe mode's five choices end above the hint bar, a Pixel Path stage's paragraph fits between the clock and the hints, the Pixel Path values and the first-start look notes use a slightly smaller type before they end in "…", the game card's "Your game" column has room for its rating and play time, "How do you like to play?" no longer runs its last row under the hints, and the pause menu's and first start's hint bars no longer end in a key without a word. A test keeps this size free of overlaps and cut text.
- Cabinet: on a short shelf the empty strip under the shelf is used. The case and the TV beside it are shown bigger, and where room is still left the top of the next shelf looks in from below.
- Game info finds more of your games: "Mega Man X 2" and "Mega Man X 3" are no longer read as "Mega Man 10 2", and a Game Boy Color game filed in the Game Boy folder is found by its exact name first ("Link's Awakening DX" no longer shows the plain Link's Awakening).
- Dreamcast comes back to its moment and loads from Save slots again. Flycast's state is smaller at Quit (36 MB) than the size it reports at the next start (53 MB), so the file was refused as "the wrong size" and the game started fresh. Such a state now goes to the core padded to the full size. A save that fails because the state grew meanwhile is tried once more.

## [0.1.13] - 2026-11-03

### Added

- The Easy look (Settings → Look → Look): only your games, one at a time, for someone with a handful of them. Left and Right choose, A plays or resumes, X opens the game's card, HOME opens the quick settings, and in a game gives Continue, Save & quit and More. The first start offers it as its own row. It is calm: the case, name and buttons are smaller than in Kids Mode, More is a row like Continue and Quit, nothing is drawn over the game (no FPS or CPU numbers, whatever Over the game says), and there is no game switcher. An open case says once what open means.
- **Just Play** (prototype): one row on Home, right above Continue, and A starts a game picked for you: one you started and
  haven't finished first, then a starred one you never played, then any unplayed one; the game you played last is left
  out, hidden games never come up, and games on systems this handheld runs slowly come up less. No card, no question. It
  goes with Settings → Games → Curator → Lens & smart shelves and is not in Kids Mode.

### Changed

- Just Play's case on the Cabinet and the Shelf shows a picture: a game cartridge with a play triangle and two dice, in the pixel-art style of the other cases, instead of a plain grey case with its name.
- Console pages on a 1024 px screen: the Launch price and Hardware columns had 250 px, and "US$99.99" ran one character a line down the page. The second column now starts where the console's picture does, a label column gives way to a long value, and a value that still doesn't fit goes under its label. A short word torn across lines is now also reported by the text-size sweep (`W`).
- The game that stands out of an open case reads as meant: it comes out further beside the front (about half its width, and the name starts clear of it), and the strip above a spine is a little taller. The first time an open case is on screen one line says what it means, "Open means your moment is waiting" (English, German, Spanish; once, never in Kids Mode).
- Up next after a game (off by default, on with Enthusiast): **X** plays the suggestion, no longer A. A stays with the game the shelf is on, so a press of A right after a game continues that game and no longer starts another one.
- Help in German and Spanish says it is English: the Manual row reads "Handbuch (Englisch)" and "Manual (en inglés)"; the way back from the manual is named Help & tools (the manual said System).
- The first start's profile **Simple** is **The shelf** ("Your games on a shelf, as it comes."): in the first start, in Settings → Help & tools → How you like to play and in the manual, en/de/es. From Help & tools the page now says honestly what it does later: it puts every extra back as pocket-ui ships it, also On start and Screen frames (it is not the same as skipping then).
- Pause menu: the **Quick settings** row is gone (START opens them from any row, as its hint says); Options pages have a title ("Options", "Options › Picture" …) so you know where you are after two levels; Settings → Look no longer shows a key without its word at the end of its hint bar (R1 and L1 still work there; their rows are in Sound & feel).
- "Stickers" meant two things. Your own tags for games (Couch co-op) are now **Labels** in Curator, the Lens, the tour, the Settings row, the phone page and the manual; **Stickers** are the ones on the case. The card's row that holds both reads **Stickers & labels**. Saved labels and smart shelves are unchanged.
- "Extras" meant four things: the first start's page is **Pictures & extras** like its Settings row, its first row **Box art** (it said Cover art, and Box art under it), the pictures note no longer names the libretro collection or counts KB, and the pause menu's Options group is **Speed, rumble, fan** (Extras). English, German, Spanish and the manual.
- The list of recent games has one name, **Recent games**: the shelf's SELECT hint, the screen's title (it said Recently played, and Switch game from a game), the pause menu's SELECT hint (it said Games) and the manual (it said game switcher).
- HOME in Settings goes back to Home (it did nothing). Pages with something under way (an update, a download, a sign-in, a pairing, a clean-up, a button being remapped) keep HOME to themselves. On Home and the shelf HOME still opens the quick settings, in a game the pause menu.
- Pause menu: the Quit row says **Save & quit** while it keeps the moment, with "Next time, A continues from this moment." beside it. With Continue where I quit off (or nothing to save) it stays **Quit** with its own line.
- Game switcher: A says **Continue** only where a moment is waiting (the same check as the shelf's open cases) and **Play** otherwise, instead of promising Resume for every game. X **Remove** is gone: it took the game off the list and with it the play time it had counted.
- One word for going back to where you left off: **Continue**. A on a game with a waiting moment says Continue (it said Resume), the setting is **Continue where I quit** (Remember where I quit), Load's first stop is **Where I quit** (Auto), and the tour card is "Continue your last game". English, German and Spanish; the manual says the same.
- Frozen games is gone as a switch and as a word: Settings → System has no Frozen games row, the word on the cases is **Continue**, and the manual page is now **Continue**. An open case always means a moment is waiting. An old setting that switched it off is ignored (treated as on); the save rules did not change. Android has no row either.
- Pause menu → Load has a last stop, **From the start**, on pocket-ui's own host: the game begins again and nothing else changes; its own saves and the moment on the card stay until the next Save & quit replaces it.
- Remember where I quit off: the older moment is no longer the next start (the game starts as it would without one); it stays under Load as Auto until a Quit saves a new one. Applies to pocket-ui's own host; PlayStation 2, GameCube, Wii and 3DS are unchanged.

### Fixed

- Cabinet shows the selected shelf’s position and up/down arrows, so systems outside the visible shelves are easier to find.
- Box art: a picture server that did not answer (offline, a timeout, an error page, a broken file) no longer marks games as "has no cover" for good; they are asked for again at the next start. A run gives up after three failed requests in a row instead of waiting a minute per game, and Settings → Extras → Cover art says "Couldn't reach the picture server. Try again later."
- On a 1024x768 screen the first start's language line no longer ends in "Settin…": the sentence goes under the row, whole.

## [0.1.12] - 2026-11-02

### Added

- Commodore 64, Amiga, ZX Spectrum, Atari 800 and 5200 have their own picture on the shelf card
  and front, and the game goes into the right place when it starts, instead of the crate of games.
- SD card image: Settings → Help & tools → About names the system, "pocket-ui OS 0.1.9 · built on ROCKNIX 20261001
  (SM8250)" (on a ROCKNIX card with pocket-ui added, the ROCKNIX version). The device is called "pocket-ui" on the
  network, in Bluetooth and Tailscale, and EmulationStation's ROCKNIX update check is off.

### Changed

- USB file transfer (MTP) is no longer offered: no tile on Add games, no row in Settings → Connections, and the manual's "With a USB cable" part is gone. Nobody had completed a real transfer with it, and a Mac depends on OpenMTP, which was never shown to see the device. One that was switched on before this version is switched off at the start. The code stays, unused. Add games still offers File sharing and the phone page, plus the second card and the GAMES drive where they exist.
- RG28XX card: the first start's games step says the GAMES drive appears after this first start (switch off, card in a computer), and the README and docs/user/games-drive.md say that a computer shows no GAMES drive right after flashing, so there is no reason to flash again.
- SD card images: the big ROCKNIX source bundles are no longer uploaded next to the image (ROCKNIX, Knulli and pocknix publish none either). The card's SOURCE-OFFER.txt points to ROCKNIX's repository at the exact tag and commit and to the pocket-ui source (`pocket-ui-<version>-source.tar.gz`), and offers the complete source of the GPL and LGPL software on the card for at least three years from the image's release, on request through GitHub issues, for no more than the cost of providing it.
- Home with no games has a second button, **Add games** (X; also with no network), next to the starter pack, and B (**Look around**) puts the hint away:
  the shelf in your look stays empty with "No games yet", A brings the hint back. The hint returns at the next start while the card is empty and
  is gone once games appear.
- First start: once a Wi-Fi connection works, the setup shows "Connected to …" for a moment and goes on to the time zone by
  itself (one press fewer). A failed connection stays on the page; B from the time zone comes back and stays; Settings is unchanged.
- Mini V2 card README and INSTALL-DUAL-BOOT.md: the steps are for a Mini V2 with Retroid's own bootloader (firmware RPMiniV2_V1.0.0.275_20260407); with ROCKNIX's bootloader the card is untried, install the package instead.
- Home with no games, offline: the one button reads "Connect to Wi-Fi" and A opens the Wi-Fi page (one press instead of twelve to find it);
  the starter pack waits on Home when B comes back.
- Kids Mode's "No games to pick yet" page offers the starter pack with X, and comes back to the picker with the games.
- Settings → Help & tools → How you like to play: the first start's profile question again in one page, instead of 27 Tour cards.
- First start on a handheld with no Wi-Fi chip (RG28XX, RG35XX 2024): the Wi-Fi and Extras pages, which had nothing to choose, are
  left out. Five steps instead of seven; B and a restart in the middle follow the shorter way.
- SD card image: ROCKNIX updates are no longer installed on the card. At every start the boot hook moves any system
  update pocket-ui did not check (from EmulationStation's menu, the network share or copied by hand) to
  `/storage/.update-refused` and starts as usual; nothing there is deleted ([docs/SD-IMAGE.md](docs/SD-IMAGE.md)).
- On-device Manual: a link to another page of the guide opens that page (A on the framed link, X for the next link, or a tap; B goes back to where it came from). Links to a web address already showed the address.

### Fixed

- Manual (pause menu): the one-time note that HOME opens the menu is said only for the first game on pocket-ui's own host, not in RetroArch, standalone emulators or Android; the page now says so.
- Game check: when a folder had more than 50,000 entries and the check stopped at the first 50,000, it no longer says "All good"; it says "First 50,000 files checked".
- First start, Extras: at 1280x800 with Large text the note under the rows no longer touches the hint bar (the rows stand a little closer). Large text at 1024x768 is still tight there.
- Manual: a link of several words is one stop for X (it moved word by word before).
- First start, "For a child" on a handheld without Wi-Fi: after Kids Mode's setup it goes on to the time zone like the other play styles (no Wi-Fi page, steps numbered 4 and 5 of 5).
- Wi-Fi password: after a refused password the keyboard keeps what was typed (B fixes a letter); L1 now empties the field in one press, so
  leaving for the network list is L1, B instead of one B per letter.
- Android: a GBA or NES game comes back to its moment after Quit. The state it wrote was refused as the wrong size ("430144 of 528448 bytes") and the next start began fresh; the player now reads mGBA's and Nestopia's shorter states, as the handhelds do.
- Starting a game on a C64, Amiga, ZX Spectrum, Atari 800, MSX, Atari ST, Amstrad CPC or an arcade system (MAME, FinalBurn Neo, CPS, NAOMI) no
  longer shows a disc going in (those games come on floppies, tape or boards, which have no picture here): the case fades and the machine lights up.
  Amiga OCS/ECS and AGA use the Amiga's picture.
- 1024x768 screens: the Cards look keeps its game name and facts above the hints (the cards are lower there), and the on-screen keyboard's rows and its last row fit the screen instead of running over the hints and off the right edge.
- Settings → System → Report a problem only opens About with the row selected; the file is written when A is pressed there (before, merely landing on the row wrote a file into the games share).
- Android (0.1.11-android.1): the shared fixes of 0.1.10 and 0.1.11 come along (inserts on the console's middle, Light's case shadow, wrapped sentences, German and Spanish wording, patch-aware Frozen marks); a test pins that the phone's marks and older ones still stand open.

- Quick launch animation: a handheld's cartridge sinks behind the console's own outline, so on a tilted picture its corners no
  longer overlap the top edge; the slot bar is the console's own surface darkened, not black (it showed as a black stripe on a PlayStation's lid).
- The first game on a card says how to get out: "HOME opens the menu: save, load, quit." Nothing did before.
- First start: the last page ("You're all set") says "In a game, HOME opens the menu: save, load, quit." too, in English, German and Spanish (not in Kids Mode); a first game in RetroArch or another emulator has no line over it.
- For a child, with no games on the card: the first start ends on the page that adds games, not on the child's "ask a
  grown-up", and the Ready page no longer says it can be handed over.
- A handheld the project has played on (Odin 2 Mini, RG35XX Plus and SP) is no longer called untested at the first start.
- A device without Wi-Fi: the first start no longer promises Wi-Fi or a clock that sets itself.
- Extras and "You're all set" count the games on the card: "no games yet" stood there with six games on it.
- Add games with more than two wrong folders says how many and where to look, not a line of names cut off before the advice.
- A game's name on two lines stays its name: "Sonic Adventure" was "Sonic Aventura" on its case in Spanish.
- "1 Spiele", "Alle 1 Spiele holen" and their English and Spanish twins.
- Add games and the phone page say a computer's browser works too.
- A refused Wi-Fi password stays in the field, so one wrong letter doesn't mean typing it all again.
- Large text: Pixel Path shows each stage's grade under its name, so the values have the whole line, and the last seconds of play lose whole figures from the end instead of half of one; the Look step's lines about Animations, Motion and Appearance fit in German and Spanish; the selected row on Sync keeps its pill at 480 lines.
- A copied game the shelf leaves out because its file type belongs to another system, or because it lies more than one folder deep, now counts like a disc missing a file: the "can't be read" note after a rescan and Home's "No games yet" mention it, and point to Game check.
- SD card images: a build without a model (Mini V2) no longer gets GAMES drive files.
- SD card image: a card over about 36 GB (the 64 GB card an RG35XX SP comes with, for one) no longer ends in "Filesystem
  corruption has been detected" and a black screen after the first start's resize. Cards flashed with an earlier image
  have to be flashed again.
- Android: marking a game as a favourite keeps it selected, so Play starts that game.
- Android: the Games page with several shelves opened scrolled down to the shelf of the alphabetically first title after a fresh start. It now opens at the top (Recent games first); a remembered game still opens on its own shelf.
- On Android, a moment set aside while all eight slots are full is now under Load, after the last slot.
- On Android, Home during a slow game copy stops the start: no game comes up in the background later.
- On Android, Play works right after Game check found a disc's missing track copied in.
- On Android, back from Cozy extras lands on its row in Settings, no longer on the first.
- Tour and first-start cards on the Steam Deck: none for Haptics, Sync, Tailscale, Tools or Performance & fan.
- Steam Deck: no idle timers, suspend, power-key hold or low-battery power-off of ours any more; SteamOS owns sleep and the
  power button (the Settings rows were hidden, but the timers still ran and would have suspended after 4 minutes).
- 1024x768 screens: About keeps its two rows and their help above the hints, the first start's look step fits its rows above the hints (smaller preview), and Settings → Curator's rows leave room for their explanation.
- 1024x768 screens, more pages: Extras, "How do you like to play?", the feature cards, Search (reason over the keys), Tailscale, Web companion, RetroAchievements, Time, Battery, per-port Performance & fan, Pair a PC and History keep their lines above the hints and off each other; the pause menu's slot name no longer runs under the preview.

## [0.1.11] - 2026-11-02

### Added

- A second card that still holds a flashed system image (its small STORAGE partition would be the whole shelf) is said plainly on
  Add games and on Home's "No games yet": take it out, or format it for games. Nothing is reformatted.
- PlayStation 3 and Wii U have their own console picture on their shelf card and front (public-domain photos by Evan Amos, pixel-art
  conversion, lettering painted over), instead of the bare title card.
- A copy the shelf can't read no longer vanishes without a word: when a rescan finds unread game files (a disc
  without its file, a folder no system reads) and no new game, a note points to Game check, and an empty Home's "No
  games yet" says the files are there.
- Kids Mode: the PIN page names where the recovery file goes from the first look; the screens that stop the child say
  "Grown-ups: hold SELECT and START."; the grown-ups' page says when picked games are no longer on the card.
- The Manual shows the address after an outside link, to type on a phone. The phone upload page shows refusals in
  German and Spanish. After a skipped time zone with nothing to go on, the last first-start page says the clock is on UTC.
- The page you open on your phone for "From your phone" speaks Spanish too (after German and English), by the phone's
  language like the device.
- SD card image: Settings → Help & tools → About names the system, "pocket-ui OS 0.1.9 · built on ROCKNIX 20261001
  (SM8250)" (on a ROCKNIX card with pocket-ui added, the ROCKNIX version). The device is called "pocket-ui" on the
  network, in Bluetooth and Tailscale, and EmulationStation's ROCKNIX update check is off.

### Changed

- Updates: with no update list published yet, the page says "No updates published yet. A new version installs like
  the first one; your games and settings stay." Sleep says what it costs ("a few percent of the battery an hour").
- Words: second card ("only its games show while it's in"), empty Home's ways to add games, the remote access
  sentence, the manual's H700 and "START skips a step" lines, getting started leads with the installs that exist.
- Release scripts: the Ports scripts are uploaded and listed in `SHA256SUMS` under the names GitHub gives them
  (`Install.pocket-ui.sh`), so `sha256sum -c SHA256SUMS` passes for them too.

### Fixed

- Quit no longer kills a game still writing its saved moment. On a busy card the save could pass the 7 seconds after which the game was stopped, and the moment was lost; now nothing stops it while it writes, and a wait over a second shows it is working.
- Starting a game: the Game Boy Advance's cartridge goes into the middle of the console (it stood 35 pixels to the left on
  a 1240x1080 screen) and the DS's card comes straight down behind its upper screen. Every other system's plain animation, and
  Quick everywhere, aims at where the console's slot is on its picture, not at the middle of a picture that also holds the pad,
  at a size that fits the console.
- Starting a game in Light: no dark block stays where the case stood.
- The consoles at a game's start have clean outlines: no white fringe or grey patches left from their photos, and no white
  blade under the GameCube's open lid.
- Starting a game on a system without a console picture (arcade, home computers): its game goes into the crate of games, not
  into an empty grey box. The Saturn has a console picture everywhere now, in Quick too.
- Uploading games from your phone no longer moves the selection to another game in the shelf: the same game stays
  selected, as when the list is read again.
- Settings: the Kids mode row shows ">" when selected, like every row that opens a page.
- Tailscale, Sync, Bluetooth, the web companion and RetroAchievements: the line about the selected row wraps next to the
  hint pill instead of ending in "…" (Spanish "…en un navegad…").
- Explanations at the foot of a page no longer end on a single word ("ist."); a per-game Extras explanation takes the
  free lines above it before it is cut. German: "Ganzes Bild" over the small preview, "Behalten" in the first start's
  hint bar (the last key lost its label at 640x480), a shorter fan line so the note under it shows whole.
- Performance & fan on a 640x480 screen: the readout's long values (the CPU's clocks, the fan's line) have the room the
  short ones (temperature, power draw) don't need, instead of ending in "…". Starter pack: the explanation under the
  list stands at the left like every page's, no longer centred. German: the picture page's second line fits.
- First start / Settings → Systems on the shelf: a long line under the heading (German, Spanish, 640x480) takes a second
  line instead of ending in "…". Sentences in the Kids Mode pages, the game page, search and the report page no longer
  end on a single word.
- Look step (first start, Settings → Look): A "Keep this look" and B "Back" come right after Left/Right, so at Large text
  the keys that lose their label are the shortcuts (X, L1), no longer A.
- Performance & fan: the note about saved choices is shorter and shows whole on a 640x480 screen. First start, "How do you
  like to play?": the "Off:" line names two features and "and more" instead of running off the page.
- A fresh ROCKNIX card no longer starts the shelf with an empty "Splore" game that doesn't start: ROCKNIX's own PICO-8
  entry is hidden everywhere (shelf, counts, Recent, Add games, Kids Mode) until the official PICO-8 is installed, and a
  card holding only it says "No games yet".
- The install package no longer says pocket-ui "hasn't been tested" on an Odin 2 Mini, an RG35XX Plus or an RG35XX SP: it says the
  project has played on that model; the others still say they are untested.
- Two games with the same file name in different folders of one system share save states, as they always did, but no longer
  silently: a game only continues on its own from a moment it wrote last, the start says when they share and that saving can
  overwrite the other's, and deleting one leaves the shared states and pictures on the card. Rename one to keep them apart.
- Back up saves now includes ScummVM's saves, so a backup before flashing keeps your adventures.
- Adding, replacing or removing a soft patch no longer resumes the moment from the game's previous version: the game
  starts fresh and the moment stays under Load until your next Quit. This also holds with Frozen games switched off.
- Kids Mode: the grown-ups' page no longer offers "30 more minutes today" and "Start today's time again" while the time
  per day is "No limit".

## [0.1.10] - 2026-11-01

### Added

- Settings → System → Backup & reset backs up your saves and states: battery saves, save states, PS2 and GameCube memory
  cards, Wii and 3DS save data, no games and no BIOS files. It shows the size and the free space first and keeps the page
  moving while it copies. A restore never overwrites what is newer on the card. Flashing a card erases the folder, so copy it
  to a computer first; a second card keeps it ([docs/user/settings-system.md](docs/user/settings-system.md#backup--reset)).
- **Kids mode** (Settings → System, or "For a child" at the first start): a big, simple shelf with the games you pick, behind your PIN. Blue or Pink, a
  time per day with a warning five minutes before, a loudest volume. PS2, GameCube, Wii, 3DS and Xbox games too, on handhelds that play them; the emulators' and
  ROCKNIX's own shortcuts are closed meanwhile ([docs/user/kids-mode.md](docs/user/kids-mode.md)).
- Add games: a system the handheld runs but not every game of it smoothly (heavy ones such as PS2 and GameCube on a Snapdragon 865, Nintendo 64, PSP, Dreamcast and DS on an H700) says so in one plain sentence under its Files and BIOS lines.
- Add games: **From your phone** (a tile in the row of ways, also Y, also on the first start). Scan the code with your
  phone's camera, pick game files on the page it opens, and they land in the right system's folder; the shelf has them
  when you leave. Disc images and anything several systems take (`.iso`, `.chd`, `.cue`, `.zip`) ask which system. The
  Pocket stays awake while the page is open; it closes by itself after 10 minutes idle or when the screen goes dark
  ([docs/user/phone-upload.md](docs/user/phone-upload.md)).

### Fixed

- Kids mode: "Pick the games" shows the cover of the game under the cursor (it stayed an empty box on a device), and the case on the child's shelf fills as soon as its cover is read.
- Kids mode: the child's shelf reads the covers that arrive after it is shown (a case could stay blank), and stops repainting once they are in.
- Kids mode: a game that can't start stops on a picture asking for a grown-up. It no longer falls back to RetroArch, whose menu leaves the mode.
- Kids mode: a game paused by the screen going dark no longer uses up the day's time.
- Kids mode: a keyboard's Escape with the power menu, and a keyboard on the crash-loop door, no longer get past the PIN.
- A restore keeps a save that arrived or got newer after the comparison, also during the copy; it counts as kept.
- From your phone: a disc's tracks (`.bin`, `.raw`, `.img`, `.wav`) can be sent for Dreamcast, Saturn, Sega CD, PC Engine CD and the others, and go where the `.cue` or `.gdi` in their own folder goes.
- From your phone: choosing a system for one file no longer sends other files there; a button offers the same system for the rest, if you want it.
- The first saves backup after an update no longer goes to your other devices: the sync's ignore list is brought up to date first.
- Kids mode: a game hosted by pocket-core fills the screen as large as fits in its shape (a Game Boy Advance game on a 640x480 handheld is 640x427, no longer 480x320), whatever picture settings the grown-up saved; they come back when Kids mode is off.
- A large saves backup or restore keeps the handheld awake until it is done, instead of going to sleep halfway.

## [0.1.9] - 2026-11-01

### Added

- File sharing: nothing under `roms` is hidden any more. BIOS files, save states, `ports` and `PortMaster` can be copied over Wi-Fi file sharing (a BIOS file no longer needs a computer that writes ext4). Anyone with the share password can then also change them, and put programs into `ports` that run as root when started. Game check says where to copy a missing BIOS on your model.
- File sharing stays on across restarts until you switch it off, and comes back by itself once the Pocket is on Wi-Fi.
- Add games (Settings → Games → Add games, and the first start's last step): a row of tiles under the grid for the ways your
  handheld can take games, **File sharing** and **USB file transfer**. Reach it with Down from the grid, choose with Left
  and Right, A switches it, or tap it. USB file transfer is the same switch as Settings → Connections and both show
  the same state. Only the ways your handheld has appear; X still switches file sharing.
- Spanish: pocket-ui now speaks Español, in neutral Spanish for Spain and Latin America. Choose it on the Welcome page or
  in Settings → System → Language; a system set to any Spanish locale starts in it. The manual's pages stay in English.
- A second card on Anbernic H700 handhelds: put a card with a `roms` folder in the second slot and the shelf shows its games within a few seconds, also while the handheld is on. While it's in, only its games are on the shelf; its saves and states stay on that card. Add games says when the games come from it, and the shelf says when it's been pulled.
- USB file transfer: Settings → Connections → USB file transfer lets a computer copy games over a USB cable (MTP, ROCKNIX's own). Off by default, it stays on across restarts until you turn it off. Switched on and off on a Mini V2 and an Odin 2 Mini; copying to a computer has not been tried yet, and a Mac needs the free app OpenMTP, also untried.

### Changed

- PortMaster games that need your own files: the `port-files` folder is gone. Copy the files straight into the game's folder, `roms/ports/<game>/<folder>`, over file sharing or the web companion; "Copy your game files" shows the address. Files left in `port-files` stay on the card and are no longer moved.
- Remote access (SSH) no longer turns itself off after 30 idle minutes: it stays on until you switch it off, and is off after a restart.
- Enthusiast leaves the line over the game off: it's a choice of its own (Settings → Playing → Over the game), not part of the profile.

### Fixed

- File sharing writes as root: turning it on is instant and no longer interrupts a running copy, saves and port folders stay writable over the share, and a root-mounted exFAT or NTFS games card can be written. Add games says so when the card is read-only, and follows the real state while it is open. Safe mode's reset switches file sharing off; its password stays.
- Game check reports a game that is zeros all through (a copy that stopped early) as an empty file, no longer as ready; disc images are left alone.
- A game pocket-core couldn't start and that went to RetroArch goes back to pocket-core when you copy a new file over it (or delete it); a choice made under Runs on stays.
- X and Y are the right way round on Anbernic H700 handhelds. If you had swapped X and Y yourself on an H700, set them back.
- Game check no longer tells you to rename a save like `Game.nds.sav` to `Game.nds`: saves are left alone.
- Scaling preview on small screens: on 640x480 the Picture page's preview keeps at least a quarter of the height.

## [0.1.8] - 2026-10-31

### Added

- **Game check:** Settings → Games → Game check answers "will my games start?" after you copied games. It says in plain
  words what is wrong and what to do: a missing, misplaced or wrong BIOS (by checksum), a disc without its track file,
  empty files, zips without a game, the same game twice (A hides the copy), a game in the wrong folder or with the wrong
  file type, a system this handheld can't play. "All good: 214 games ready" when there's nothing. Adding games offers it.
  Works offline; never deletes a game, downloads anything or touches saves.
- **Frozen games:** your last five games with a saved moment stand a little open on the shelf, and A goes straight back to
  that moment, with no question and no waiting. It uses the moment Quit and sleep already keep: nothing keeps running,
  and nothing extra goes on the card. Games that can't go back stand closed and say why when started. On at the start;
  Settings → System → Frozen games switches it off.
- **Consoles that really take their game (Cozy, Playful cases):** the PlayStation's, GameCube's, Dreamcast's and Saturn's lid
  opens, the disc comes down onto the spindle and the lid shuts; the PS2's and Xbox's tray slides out and takes the disc in; a
  SNES, N64 or Mega Drive cartridge is pushed down behind the slot's lip and clicks; Game Boy, GBA and DS games go in at the back;
  the Wii pulls its disc in through the slot. Other systems keep their animation.

### Changed

- Cozy's start is slower, so you can see it: about 1.6 s until the game (it was about 1.1 s). Any button skips it at once, now
  also before the game's window is ready; Quick is unchanged, and Motion Reduced or Off start straight away.

### Fixed

- A game stuck in an error loop can't fill the memory with its log any more: a core writes at most 2 MB per game.

## [0.1.7] - 2026-10-31

### Added

- A **Cozy extras** card in the Tour (Settings → Help & tools → Tour) points to the page.

### Changed

- **Clear settings:** Settings has seven categories (Look, Sound & feel, Playing, Games, Connections, System, Help &
  tools), one line each with an icon, all seven on one screen at any text size; the line at the bottom names what is in
  the selected one. Every category is a short list of at most eight entries. What used to hide behind a shoulder button has an entry of its own: Appearance, Colours, Font, Motion,
  Systems on the shelf. The Theme page behind R2 is gone; Colours and Font are entries in Look and change right in the
  list. "Extras" is now **Pictures & extras**, and Tools and About moved to Help & tools. German names for all of it.
- **Quieter lists:** only the selected entry shows its marks (**>** on a page, **‹ ›** on a switch); the others show just
  their value.
- **Cozy extras, each where you see or hear it:** the page moved to Look and holds the eight you see (TV on the cabinet,
  stickers, printed discs, the memory card in the pause menu, light by time of day, decorations, game connections,
  Rediscover). **Playful cases** (was Playful animations), **Old-TV switch-on** and **Case sounds** are entries of Sound &
  feel, beside Animations, Motion and Sounds. The idle slideshow is **Slideshow before screen off** in System → Sleep &
  power. Your settings stay as they were.
- **Buttons page** (Settings → Playing → Buttons): button layout and button symbols in one place, with a picture of the
  four buttons and which one confirms and which goes back.
- **Systems on the shelf** says how systems appear when the list is empty.
- Pictures in the README and the manual show official games.
- Documentation: a new device list in the README and [docs/DEVICES.md](docs/DEVICES.md), grouped by chip with what each plays, the README's feature list brings 0.1.4 to 0.1.6, and the manual and screenshots match 0.1.6.

### Fixed

- A `.cue` written in Latin-1 with an umlaut in a file name (Windows tools) no longer hides its game from the shelf.

- Settings → Connections shows a connected Wi-Fi's name as it is: a network called "Off" or "Unknown" was shown as "Aus" or
  "Unbekannt" in German.
- Back from Report a problem lands on that row again (it landed on About).
- Tour and the first start's cards show only what the device has, like Settings: no Stick lights on handhelds without sticks
  (RG35XX Plus/2024, RG28XX).
- Leaving the idle slideshow or waking from sleep with a trigger pull no longer moves the shelf.
- The game's full page (X on a game in a system's list) shows the save slots row, "Save slots: 2 of 8" or "All empty", as the info page and the box's back do.
- The info page shows the save slots on the cartridge for SNES, GBA, GB, GBC and NES (the row was missing because
  these systems were not in the list of systems with saves).
- Cabinet: a tap on a case only counts when the Cabinet is in front, no longer under Settings, a card or setup.
- Colours and Font make the menu click when you change them, like the other Settings entries.
- Search: the text you type and Wi-Fi network names are shown as typed, not translated.
- Settings: each category's line names the entries this device has (no Store, no LEDs without sticks), in English and
  German.
- With light by time of day off, decorations are no longer re-scanned on every frame.
- About and backups name the release version.
- The shelf says hakuX and PortMaster, not their raw ids.
- At Large text, the explanation on Remote access and the first start's offline note wrap instead of running off the screen.

### Developer

- The gate runs its tests with nextest (one retry, flaky tests listed); the time-budget and rendering benchmarks run alone.
- The info page and hand-off tests no longer depend on the network.

## [0.1.6] - 2026-10-30

### Added

- **Theme** (Settings → Look & feel → Look, then R2): five colour sets for every page (Warm, the default; Indigo Cube,
  Grey Brick, Green X, Blue Station, each with a dark and a light version), three fonts (Barlow, Pixel, Rounded) and the
  button symbols in the hints: Nintendo letters, Xbox colours or PlayStation shapes. A live preview shows the choice
  ([docs/user/theme.md](docs/user/theme.md)).
- **Cozy extras** (Settings → Look & feel): each little touch on or off on its own: case sounds, old-TV switch-on, TV on
  the cabinet, stickers, memory card in the pause menu, printed discs, game connections, Rediscover, idle slideshow,
  light by time of day, decorations and playful animations.
- **Light by time of day** and **decorations that grow with your play** (Shelf and Cabinet): the room is cool and bright
  in the morning, warm with the lamp on in the evening and dim at night, and a plant, a lamp or a cactus stands beside the
  games where a shelf has room. The plant grows with your hours, a trophy appears after your first completed game, a framed
  "100 %" after your first 100 % sticker, and a system you played for 10 hours gets a small figurine.
- **Idle slideshow** (off until you switch it on in Cozy extras): after a quiet minute on the shelf your games' pictures
  play, slowly zooming. Any button ends it and does nothing else.
- **Playful animations** (Cozy extras, on with Cozy animations): cases spring out of the shelf and wiggle once, each game
  goes into its console its own way (a cartridge seats with a squash and a click, a disc tray slides out and shuts, the
  GameCube's and PlayStation's lid flips open and closed), the disc in an open box turns slowly, and the Shelf's spines
  lean when you scroll fast.
- **A new logo**: a pixel cartridge with the four system stripes on the boot screen, the first start, About and the README.

### Changed

- **A calmer pause menu:** Save and Load show the save slots as one slim row of small blocks in the colour of the
  game's memory card or cartridge, and the preview picture is as large as before. The memory card or cartridge with
  its blocks stays on the game's info page and box; **Memory card in the pause menu** (Cozy extras, off at first)
  brings it back to the pause menu.
- Names on spines get smaller or wrap in the wider fonts before anything is shortened with "…".
- README: a table of the devices pocket-ui was tested on and those it should run on.

## [0.1.5] - 2026-10-30

### Changed

- **Printed discs:** every disc and UMD shows its game's cover art and title in its system's look (PS1, PS2 with its blue
  rim and clear hub, GameCube mini disc, Wii, Dreamcast, Saturn, Xbox, a plain CD for the rest, the UMD with its window
  ring); a game without a cover gets a plain print with the title.
- **New cartridges:** the Game Boy Advance cartridge in dark grey and the Nintendo 64 one in light grey, redrawn from
  public-domain photos. The N64 box's spine takes its cover's colour, with the red block.
- README: a table of the devices pocket-ui was tested on and those it should run on.

## [0.1.4] - 2026-10-30

### Added

- **Stickers on your cases** (Shelf and Cabinet): Completed, 100 %, Favourite, Playing now and Game of the year with
  the year you pick. Put them on from the game's Stickers row; they sit a little crooked on the case's front and the
  game box, and one small one tops the spine on the shelf. Synced and backed up with your other game notes.
- **A TV on the cabinet** (Cabinet look): a small old CRT on the top board shows the selected game's screenshot (or
  your latest picture of it, or its cover), with scanlines and a warm glow, and crossfades as you move.
- **Connections**: the developer, publisher, series and genre on the info page and on the box's back lead to your other
  games with the same one ("More from Criterion Games", "Burnout series, in release order", "More racing games"). A small
  arrow marks a value that leads somewhere; Down picks it, A opens the list, B comes back. A value no other game of yours
  shares stays plain text. Where the data names no series, two different titles with the same name start can make one.
- **Rediscover** in Curator: games you played a year ago today, then those you have not played for a year, longest played
  first, each with the reason ("played a year ago today"). It also counts the "last played" of an EmulationStation
  gamelist; the row is only there while it has a game.
- **Old-TV power-on** at the end of Cozy's launch animation: the game comes on dark, with a bright line in the middle that
  opens into the picture and a glow that settles (a third of a second; Cozy with Motion on Full only).
- **Sounds of the cases** (Shelf and Cabinet, with menu sounds on): X opens a game's case with its own sound, a plastic
  case snapping open or a cartridge's cardboard box. A Cozy start plays the whole thing: the case opens, the cartridge
  slides in and clicks into place (a disc drops in and spins up, a game card clicks into its slot), then the old TV
  comes on with a thunk and a crackle of static. Quick keeps just a quiet click. At the level of the other menu sounds.
- **Saves on the save media of their era**: in the pause menu, Save and Load show what the game saved to back then,
  with its blocks beside it as that console's memory-card screen showed them: the PlayStation's or PS2's memory card,
  the GameCube's, the Dreamcast's VMU, the Xbox's memory unit, the PSP's Memory Stick Duo, or the game's own cartridge
  with its save label. A block with a save shows the game's cover. The same pictures, slots and buttons as before.
  The info page and the game box's back show the slots too ("Save slots: 3 of 8").

### Changed

- **Every game stands in its case** on the Shelf and in the Cabinet: the cartridge systems' games as their cardboard
  boxes (Super Nintendo, Nintendo 64, NES, Game Boy, Game Boy Advance), the rest in their cases as before. The cartridge,
  game card or disc is inside: X opens the box and it slides half out beside it; at the start (Cozy) the case opens and
  the game slides out of it into the console, the same way for every system.
- **Real sizes:** cases, boxes and what is inside them are drawn from the real things' millimetres at one scale (a Game
  Boy cartridge small beside a SNES one, a DS card tiny, a PS2 case tall, a jewel case wider than tall).
- Every system without a case of its own gets pocket-ui's own case: the cover under a band in the system's colour with
  its console and name, one size each for cartridge, disc and digital systems (Ports, PICO-8, TIC-80…).
- Long titles on spines are no longer cut while there is room: a little smaller, on two lines across a thick box (the
  subtitle on a line of its own), without the subtitle, and only then with "…".
- The cartridge systems' boxes (and the cartridges, cards and discs) come from photos of the real things, turned into
  pixel art; one system's boxes are all one size, and the front of a box is the cover edge to edge.
- The first start says "Step n of 7" (German: "Schritt n von 7") and, after a restart or a flat battery, opens again at
  the step it had reached. In the Wi-Fi step, A on the network you are connected to answers with a tick and the way on, and
  a network one search missed stays listed until three searches in a row miss it. The time zone a fresh image ships with
  does not count as "already set".
- Save slots say the real time of the save ("today 14:02", "yesterday 21:10", "23 Oct 2026, 14:02") instead of "just now".
- Menu sounds start at once: while pocket-ui is in front with the screen on and menu sounds on, the sound output stays
  open (on the RG35XX Plus the first sound after a quiet spell came 105 to 183 ms late; now 3 to 13 ms).
- The media sounds (cases, boxes, cartridges, discs, cards, the old TV) are recorded foley chosen by measurement, at the
  level of the other menu sounds.
- Add games shows the `smb://` address only while file sharing is on, and otherwise says how to turn it on.
- With only a few games on a shelf, the Shelf look stands them in from the end and the Cabinet shows a lone case in its
  middle. Settings categories get a scroll bar when larger text or German push some off the page. In the search keyboard,
  Up and Down land on the key right above or below.

### Fixed

- Quitting a PortMaster port closes only that launch and its helpers (also helpers in another process group), so a port
  started next keeps its controls.
- Port pictures and update notes are read in the background after a port is installed, updated or removed, so the shelf
  stays responsive while the card is read.
- An empty game file cannot start any more by accident: the card, the info page and the box say **Problem** with what to
  copy again, no cover is looked up for it, and the start message is clear.
- A sleep block (an app asking the system to stay awake) is respected by automatic sleep, the Sleep menu and lid sleep, not
  only by the power key; the screen stays dark and a button press wakes it.
- The shelf shows the proper title from a game's checksum (typos, glued articles) and a misspelled name no longer gets a
  wrong cover; the first list no longer waits for the checksum file. A name recognised during an interrupted background check
  reaches the shelf when the check resumes.
- Bluetooth headphones connected or disconnected in the menus adjust the sound output within two seconds; muted menu audio
  stops running in the background.

## [0.1.3] - 2026-10-29

### Added

- **Info page** in the Minimal, Cards and Split looks: X on a game shows everything on one screen (cover, your
  status, play time and rating, the facts, the description that scrolls in its place, a port's update note); SELECT
  shows the full card. Shelf and Cabinet keep the game box.
- Anbernic H700 handhelds can be installed, as **experimental**: the installers accept exactly the 11 models in the
  per-model table in [docs/DEVICES.md](docs/DEVICES.md#anbernic-h700-handhelds-2026-10-27-installable-2026-10-29-experimental)
  (RG28XX, five RG35XX, RG40XX H and V, RG34XX, RG34XX-SP, RG-SP), on ROCKNIX's H700 image. Computer tests for all models;
  the RG35XX Plus was also tried on a handheld, where games from Game Boy to PlayStation 1 run smoothly (Crash Bandicoot 2
  among them). The RG CubeXX (720x720) is refused with a sentence saying so.
- **PortMaster ports** are guests of the pause menu: HOME opens Continue, Options (Performance & fan), Quick settings and
  Quit over a running port. Quit closes the port and everything its start script launched. A port saves by itself, so
  the menu has no Save or Load.
- Ports show their PortMaster cover (else the screenshot) as the game box on the shelf, and the spine takes its colour. A
  port with a newer version in PortMaster says **Update available** in Extras and on its card and box; nothing updates by itself.
- **PS Vita** (Vita3K) as a guest of the pause menu like Wii U and PS3, with the Vita's own picture, a small blue-topped case on
  the shelf and covers from libretro's "Sony - PlayStation Vita" thumbnails. SM8550 handhelds only, experimental; the firmware and the
  games are your own.

### Changed

- **Animations: Cozy or Quick** (Settings → Look & feel → Animations, and on the look page, L1; it replaces the Launch
  animation switch). Cozy plays the launch animation long enough to see (about a second; a pocket-core game shows itself
  once it is over, any button skips it) and makes pages, the game box and the menus a little slower and softer; Quick is
  straight into the game. Until you choose, Cozy goes with the Shelf and Cabinet looks and Quick with the others.
- The Xbox core (hakuX) is updated to the current head of PR #9 (`2de4e9c`, rebased onto hakuX's own v1.2.0), which includes
  the pacing fix for the frame pickup and our audio relaunch fix; the build no longer needs a patch of ours. Measured on the
  Mini V2 with the usual settings it shows 59.9 new pictures a second, and Jade Empire's sound comes back after the relaunch
  into the game ([docs/XBOX.md](docs/XBOX.md)).

### Fixed

- A port that ends within seconds is a failed start: pocket-ui says "<name> didn't start. It may need files or libraries
  that aren't installed", with where to look, instead of counting a play session. Quit is not a failed start.
- A port's game box shows its cover (the cover is read while the card is open).
- H700: ROCKNIX's own volume box stays hidden from the first start, so only pocket-ui's shows when you change the volume.
- The pause menu no longer stays black on a screen where sway sends no resize (the H700's 640x480).
- After a game ends, its case on the Shelf is no longer left blank.
- The first-start note reads "an Anbernic ..." (the article follows the name).

## [0.1.2] - 2026-10-29

### Added

- **Xbox games**, played by hakuX (rfandango's Xbox emulator, Linux/libretro port by portare-ch) in RetroArch. Xbox is a
  system of its own on the shelf, with console picture, case and fact sheet. pocket-ui is the pause menu: Continue,
  Options (Resolution, Scaling), Quick settings and Quit. There are no save states yet; games save themselves, in the game.
  About 60 new pictures a second (was 47), sound after a relaunch (our audio fix, sent upstream), Quit in a blink.
  Runs on the Mini V2 and the SM8550 handhelds (Odin 2 family, Pocket 6, Nova), at 2x resolution by default on SM8550 only.
  All three downloads carry the hakuX core with its licence and source notes. Experimental ([docs/XBOX.md](docs/XBOX.md)).
- **Wii U** (Cemu) and **PS3** (RPCS3) as guests of the pause menu, with a performance profile and a clean Quit. SM8550
  handhelds only, the ones ROCKNIX ships them for.
- A launch animation while a game loads, and the game card shown as the game's box.
- A **This game** page: the game's picture, extras, controls, shortcuts (Fast-forward, Rewind, Earlier, Rumble), and where
  it runs. Open it from the card or the pause menu.
- PlayStation 1 and 2 games are recognised by the serial on the disc, not only by file name: `SLES_556.73.Something.iso`
  shows as "Final Fantasy VII", with its box art and facts ([docs/user/library.md](docs/user/library-files.md#playstation-1-and-2-discs)).
- A very quiet fan profile (off until 60 °C, stops below 55 °C).
- Report a problem, from Settings or with SELECT+START.
- START in the pause menu opens quick settings. The menu wraps around: Quit is one press Up from Continue.
- In preparation, not installable yet: profiles for the Anbernic RG28XX and RG35XX SP (H700) and a scaled layout for their small screens.

### Changed

- One look across the app: shared parts, warm neutrals, rows that lift off the page in Light, one scroll bar, one header
  for Settings pages, matching toasts and status panels, new emblems for Curator, Surprise me, PC streaming and stickers.
- The Cabinet look: every game stands in its system's real case on a shelf, the selected one large with its cover. Nothing
  is cut off and long titles stay readable.
- Big libraries start faster: covers load off the UI thread, generated libraries are reused after a save, and free memory
  goes back to the system every 20 s.
- Menu sounds follow the audio buffer's real size, so they no longer change under a sound.

### Fixed

- Menu sounds are heard again after a game on a big emulator.
- Quit takes one press. Xbox Quit no longer takes 18 s when its window is covered.
- A system with only one emulator is no longer relaunched for ever when a game fails; the error card says how to report it.
- Store lists and detail pages are never blank without a catalogue.
- A small screen (640x480) no longer crashes the interface.
- Volume-down on the Mini V2 shows the volume box every time.
- Smaller fixes to text fitting, German wording and the search field's caret.

## [0.1.1] - 2026-10-28

### Added

- **Two-file install** on the official ROCKNIX card: copy `mount-storage.sh` and `pocket-ui-seed.tar.gz` to the card's
  `ROCKNIX` partition on a PC and start twice. ROCKNIX stays untouched, and a failed install leaves a log on the card
  (`scripts/make-fat-install.sh`, `deploy/fat/`). Tested against a fake card only.
- **New menu sounds**: warm hardware samples (wooden tick, cartridge click, drawer, knob) instead of synthetic beeps, at a
  default level of 70 % (was 30 %) to match a game's loudness (`assets/ui-sounds/`).
- **A calm start**: no kernel text, a boot screen from systemd until the shelf takes over, and the shelf fading in from
  black ([docs/BOOT-SPLASH.md](docs/BOOT-SPLASH.md)). For a card set up earlier: `scripts/boot-quiet.sh`, with backup and undo.
- Pixel art in the interface: pictures above the words of empty pages, icons for the Settings categories, the handheld on
  first start and About, the Mini V2 with named controls in the manual, and stickers for milestones in the Year in review
  ([assets/ui-art/SOURCES.md](assets/ui-art/SOURCES.md)).
- Pictures and fact sheets for the SuperGrafx and the Pokémon mini, drawn from text prompts in the style of the others,
  not exact pictures of the hardware ([assets/systems/SOURCES.md](assets/systems/SOURCES.md)).
- Experimental support for the AYN Odin 2 family (Odin 2 Mini, Odin 2, Odin 2 Portal; ROCKNIX SM8550). Only the Odin 2 Mini
  was tried on a real device, over the command pipe with no button pressed: install checks, first start, shelf, a GBA game
  with the pause menu, screen off and wake. What is still open: [docs/DEVICES.md](docs/DEVICES.md#ayn-odin-2-family-2026-10-27-experimental).
- Licence texts travel with the programs: the package and the SD card image carry `LICENSE`, `NOTICE.md`, the Rust crates'
  and fonts' licences in a `licences/` folder. Settings › System › About has a Licences row naming it.
- `net.log` in the logs folder and in Report a problem: what NetworkManager, iwd and Tailscale said since the start, and
  the names (never passwords) of saved Wi-Fi networks.
- A Wi-Fi test bench (`scripts/wifi-bench/`, [docs/WIFI-BENCH.md](docs/WIFI-BENCH.md)): ROCKNIX's own network stack against
  simulated radios in eight scenarios (roaming, a vanishing hotspot, a hotel sign-in, a wrong password and more). It is
  not a test on a device.
- The update channel's address: pocketui.xyz for the signed list, GitHub Releases for the files, https only
  ([docs/UPDATE-CHANNEL.md](docs/UPDATE-CHANNEL.md)). Nothing is published there yet.

### Changed

- A newer ROCKNIX no longer blocks the install. The installers accept the tested ROCKNIX 20261001 and anything newer, say
  "tested with 20261001; your ROCKNIX is newer" and leave the decision to pocket-ui's own compatibility check
  (`pocket-ui --check-os-update /`), which still blocks when needed. An older ROCKNIX is asked to update first.
- The install guides are honest about the start: ROCKNIX on the Mini V2 needs its own one-time bootloader setup, and
  README, getting started and the card zip point to ROCKNIX's guide.
- One device list everywhere: the Mini V2 is the target; Pocket 5, Flip 2, first Mini, Pocket 6, Nova and the AYN Odin 2
  family are experimental.
- A hint how to copy files into `roms/ports` over ROCKNIX's file sharing (Samba) from Windows and macOS.
- **Switch off after sleeping is Off by default** (was 3 h): a sleeping Pocket stays asleep. If yours still switches off,
  set Settings › System › Sleep & power once.
- Power off and Restart clear the clock alarm and log it (`logs/shutdown.log`); the start clears a leftover one, so a
  Pocket never powers itself back on after Power off.
- The manual's longest pages are split in two; nothing was removed.
- English wording checked and made consistent (British spelling, "45%", Settings paths with "›"). Nothing works differently.

### Fixed

- **Bluetooth audio** no longer sounds broken. Games on Bluetooth headphones were heavily distorted on the Mini V2; the
  speaker was fine. The audio buffer was shorter than the Bluetooth sink's cycle and the pitch control wobbled. Measured
  off the device with `scripts/audio-bench`: 373 glitches in 8 s before, 0 in 10 minutes after
  ([docs/HOST.md](docs/HOST.md#bluetooth-audio-2026-10-25)). Not yet heard on a device with real headphones.
- **Wi-Fi after a boot**: quick settings and Settings › Wi-Fi share one picture of the radio and no longer disagree. A
  blocked radio shows "Wi-Fi is off" with A to turn it on, never "No networks found"; a failed scan says so; and if Wi-Fi
  is on in your settings but the system blocked the radio at start, pocket-ui switches it on once.
- **Wi-Fi in first-start setup**: after a wrong password the page kept offering the network as Saved and later showed
  "Connected" while nothing was. Now the key is dropped, the keyboard opens again with "Wrong password. Try again.", and
  after 60 s the page says the network isn't letting the Pocket in.
- **A hotspot that goes away and comes back** (phone, travel router): back in 4 to 21 s instead of 95 s, and a saved network
  heard again is joined at once.
- Sign in… on a hotel or café network said "No answer" the first time; it now waits 12 s instead of 5.
- ROCKNIX's own volume and brightness box no longer sits over pocket-ui while it is in front. Uninstalling puts it back.
- A small screen no longer crashes the interface: at 640x480 (the H700 handhelds' size) 62 of 620 snapshot states aborted,
  among them first start and every game card.
- Settings: the line under each category was cut with "…" at Medium and Large text; it now wraps whole.
- The Bluetooth page says "devices", not only "controllers": headphones and speakers are listed there too.
- Loading a missing or empty save state said "There is no the auto state" or "The the auto state is empty".

## [0.1.0] - 2026-10-28

The first public release, an early alpha: developed on one Retroid Pocket Mini V2 with ROCKNIX 20261001, plus a virtual
device. [docs/STATUS.md](docs/STATUS.md) says, feature by feature, how far each one has been proven.

### Added

- The shelf: Home with Continue, recent games, favourites, Curator and systems; five looks, dark and light; search as you
  type; cover art from the libretro thumbnail collection; play time.
- pocket-core, a libretro host for the handheld systems up to Nintendo DS, PSP, Dreamcast and Saturn, with resume, 8 save
  slots, the pause menu on HOME, per-console and per-game options, run-ahead and rewind.
- The same pause menu for PlayStation 2, GameCube, Wii and 3DS through ARMSX2, Dolphin and Azahar.
- Curator: a card per game with offline facts from Wikidata, filters, smart shelves, "more like this", history.
- First-start setup, Wi-Fi, Bluetooth controllers, sleep, battery, fan profiles, Syncthing, Tailscale, Moonlight, file
  sharing, a web companion, signed app updates with rollback.
- The manual on the device, in English, with menus in English or German ([docs/user/](docs/user/index.md)).

### Not included yet

- A published SD card image. It builds and passes its offline checks, but a complete first start as a new player (card,
  resize, setup, first game without help) has not been repeated with the fixed build.
- A public update server and Store catalogue.
