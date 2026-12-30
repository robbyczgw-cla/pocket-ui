# Patches, translations and MSU-1

Fan translations and ROM hacks usually ship as a small **patch file** (`.ips`, `.bps` or `.ups`) rather than a full ROM.
Applying the patch transforms your own copy of the original game into the translated or modded version.

pocket-ui never includes games or patches; you supply your own ROM and a patch built for that exact release.

There are two ways to play patched games; Way 1 is effortless.

## Way 1: soft-patch on your Pocket (recommended)

pocket-ui's own player (pocket-core) soft-patches games on the fly at launch, leaving your original ROM file untouched on the SD card. You can keep one or several patches for the same base ROM, switch freely between the original and any patch, and keep every edition's saves completely separate.

### Drop a patch from your phone or computer (no PC tool needed)

Open the [Web companion](web-companion.md) and go to **Upload → Patches & fan translations**:

1. Drop an `.ips`, `.bps` or `.ups` file.
2. For `.bps` and `.ups` files, pocket-ui reads the expected base ROM checksum and finds the matching game in your library automatically.
3. For `.ips` files (or if no automatic match is found), pick the console and target game from the list.
4. Click **Install patch**. pocket-ui first tries the patch on that game. A patch made for another version of the game is turned away right there, and a patch you already had stays as it was. A patch that fits is saved cleanly under `patches/<Game Name>/` and activated right away.

### Or copy patch files onto the SD card yourself

You can place patches in either of two places:

- **Multiple named patches (recommended):** create `patches/<Game Name>/` inside the console's ROM folder and drop as many patches as you like inside it:

```
roms/snes/Super Mario World (USA).sfc
roms/snes/patches/Super Mario World (USA)/Kaizo Mario.bps
roms/snes/patches/Super Mario World (USA)/German Translation.ips
```

- **Classic beside-ROM layout:** drop the patch into the same folder with the exact same filename as your ROM:

```
roms/snes/Game Name.sfc
roms/snes/Game Name.ips
```

Launch the game normally. Your original ROM stays untouched; the active patch applies cleanly in memory every time you play.

- Supports `.ips`, `.bps` and `.ups`. If multiple formats share the same beside-ROM name, priority order is `.ips` → `.bps` → `.ups`.
- Stack multiple patches using `Game Name.ips`, `Game Name.ips1`, `Game Name.ips2`, etc., applied in order (no gaps in numbering, or later files are skipped).
- Works with `.zip` ROMs too: match the archive name (`Game Name.zip` + `Game Name.ips` or `patches/Game Name/`).
- Patch files and `patches/` folders stay hidden from your shelf automatically.
- **Switching between Original and patches:** press **START** on the game card and choose **ROM patch** to pick between **Original (unpatched)** and any installed patch.
- **Fan Edition artwork:** patched games without a custom cover carry a subtle **Fan Edition** collector's band on the case and game card so they stand out cleanly on the shelf. Adding a custom cover replaces the band with your own art.
- The game card lists **Patch: …** under "Your game", and [Pixel Path](pause-menu.md) displays **Patched: …** at the emulator stage.

### If the patch does not fit

`.bps` and `.ups` files verify checksums against the exact ROM they expect. If your ROM is a different region, revision
or has an extra header, pocket-ui refuses to launch a broken game and tells you clearly:

"The patch Game Name.bps is for another version of the game. Use the version it was made for, or take the patch out of
the folder to play the original."

Grab the matching ROM version noted in the patch's readme. Note that older `.ips` files have no checksum check, so a
mismatched `.ips` can cause crashes or garbled graphics.

Corrupt patches or patches that exceed size limits also stop launch with a clear error; pocket-ui never silently boots
the unpatched ROM when a patch is sitting beside it. To play the unpatched game, move the patch elsewhere.

### What can't be patched this way

Disc images (`.cue`, `.chd`, `.iso`, `.m3u`, etc.), arcade ZIPs and ScummVM games don't support on-the-fly patching. If a
patch sits beside one, pocket-ui stops and tells you. Patch those permanently on a computer instead (Way 2).

### Saves and achievements

- **Isolated saves, save states and Continue per patch:** every soft patch runs under its own deterministic key (`<Game Name>.patch-<id>`). In-game battery saves (`.srm`/`.rtc`), all 8 save slots, Continue where you quit, Earlier states and Older saves stay completely separate from the unmodified original and from other patches of the same base ROM. Switching back to **Original (unpatched)** returns to your original save and Continue moment untouched.
- **Each patch keeps its save by what it holds:** the save key comes from the patch file's contents, so renaming a patch, moving it between `patches/<Game Name>/` and beside the ROM, or copying it to another card keeps its save. A different patch (also a newer version of the same hack) gets its own fresh save; the older version's save stays on your card.
- **Upgrading from an older pocket-ui:** older versions kept one save for the original and a patch beside it. If such files exist when you start the game, pocket-ui asks once: "Whose saves are these?", and the same for save states. Pick **The original's** or the patch by its name. The answer moves the files to where they belong and the game starts; nothing is deleted, and from then on each edition has its own. B goes back and changes nothing. If the patch already has a save of its own, that one stays and the older one is kept beside it as `<save>.older`. In [Kids Mode](kids-mode.md) the game waits until a grown-up has answered on the normal shelf. pocket-ui for Android doesn't ask: it moves the files when your last session there shows which edition you played.
- **A patch you chose but took off the card:** pocket-ui says "The patch is gone" instead of starting something else. **Play the original** starts the original with its own saves, B goes back.
- **The TV on the shelf:** pressing A on a TV that plays a new game goes on with what you see. Once the game has a patch or a save of its own, A starts it the normal way, so the TV never replaces your progress.
- **Old backups:** a [backup](settings-system.md#backup--reset) from an older version can hold files that belong to either edition. Restore asks about each one first. Files you leave out stay in the backup.
- [Achievements](achievements.md) check the active patched ROM hash (or the original hash when **Original (unpatched)** is selected). Some translations and hacks have their own RetroAchievements sets; otherwise no achievements trigger while the patch is active.

## Way 2: patch on a computer, once

Best for disc games or playing in standalone emulators:

1. Patch your original ROM on a PC using a free tool like Floating IPS or the browser-based ROM Patcher JS (runs locally
   in your browser). Select your ROM and patch file to save a new patched ROM.
2. Give it a distinct name, like `Game Name (English).sfc`.
3. Copy it into its console folder, or into ROCKNIX's hacks/translations subfolder like `snesh`
   (see [Systems](systems.md)). Both work identically.

Your patched ROM now behaves like its own standalone game with its own separate saves, while your original ROM stays
clean. See [Add games](getting-started.md#5-add-games) for folder paths. If your patcher warns of a checksum mismatch,
the patch requires a different ROM revision.

## On RetroArch

RetroArch soft-patches the same way (matching filename beside the ROM) for cores that load games into memory, including
Snes9x, Gambatte, mGBA and Genesis Plus GX (except Master System). Check the
[libretro softpatching page](https://docs.libretro.com/guides/softpatching/) for other cores.

- Unlike pocket-core, RetroArch falls back to launching the unpatched game with a brief toast if a patch doesn't match.
- Soft-patching is enabled by default in RetroArch (unchanged by ROCKNIX settings; untested on device).
- RetroArch games keep one save without pocket-ui's pause slots or Options ([Systems](systems.md#on-retroarch)).

## MSU-1 (extra music and video for some SNES games)

MSU-1 is a fan-made Super Nintendo expansion that adds CD-quality soundtracks and full-motion video to SNES classics. An
MSU-1 pack includes a patched ROM plus audio track files.

**Untested on device:** these steps follow Snes9x's documentation and ROCKNIX's MSU-1 folder setup. If your hardware
behaves differently, go by what you see.

### What you need

An MSU-1-patched ROM and its audio tracks:

- `Game Name.sfc`: the unzipped MSU-1 ROM (if the pack came with a patch, apply it first using Way 2).
- `Game Name.msu`: the small manifest file.
- `Game Name-1.pcm`, `Game Name-2.pcm`, …: one audio track per file.

All three must share the **exact same base filename** (only the extension and track number differ). Packs often ship
with mismatched names; rename them to match, paying attention to uppercase and lowercase (`Game.msu` and `game.msu` are
different on Linux).

### Where they go

Drop each game into its own subfolder inside `roms/snesmsu1` (ROCKNIX's "Super NES MSU-1", launched via RetroArch's
Snes9x core):

```
roms/snesmsu1/Game Name/
    Game Name.sfc
    Game Name.msu
    Game Name-1.pcm
    Game Name-2.pcm
```

The shelf shows a single clean game named after the folder, hiding the `.msu` and `.pcm` files.

### If there is no sound or no extra music

- Double-check every single letter and capital across all three filenames.
- Make sure the ROM is unzipped and sits right beside its `.msu` and `.pcm` files.
- Keep it in `roms/snesmsu1`, not `roms/snes` (games in `snes` run in pocket-core, which hides one Snes9x MSU-1 option
  and hasn't been tested with MSU-1).
- Press **START** on the game's card and open [Runs on](options.md#runs-on): it should read RetroArch · Snes9x.

See also: [Arcade games](arcade.md), [Troubleshooting](troubleshooting.md).
