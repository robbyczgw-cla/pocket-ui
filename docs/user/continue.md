# Continue

Every game you play picks up right where you stopped. Press **A** and you're straight back in that exact moment with no
extra prompts. Nothing stays running in the background and nothing extra clogs your card: it simply loads the moment
saved when you quit or put the handheld to sleep. With [Game start animation](settings.md#game-start-animation) set to
Cozy (and Motion on Full), you watch the game slide into its console while your moment loads in the background; Quick
skips straight in.

## An open case means a moment is waiting

Your last five games with a saved moment sit slightly ajar on the shelf: on Home's recent row and inside their console's
row, the game peeks out the top of the box, and highlighting it slides the cartridge, card or disc part-way out. In Split
and Cabinet, **Continue** beside the title signals the same thing. For games whose in-game save pocket-ui can read, your
actual progress ("8 badges · Charizard Lv. 45 · game clock 31:12",
[Where you are in the game](library.md#where-you-are-in-the-game)) replaces the last-played date. The first time you see
an open case, a quick hint explains "Open means your moment is waiting" (shown once, never in Kids Mode). Older games
with saved moments still continue the same way; they just sit closed on the shelf.

In Shelf and Cabinet, the case begins opening the instant you press **A** while pocket-ui loads the game.

## How fast

Resume speed depends on the emulator. Measured from pressing A to seeing your game with Game start animation set to
Quick (on Cozy, the game appears right after the ~1.6 s console animation, or once a slower emulator finishes booting):

| System | Mini V2 | RG35XX Plus |
|---|---|---|
| Game Boy, Super Nintendo, Game Boy Advance | 0.1 to 0.2 s | 0.3 to 0.5 s |
| PlayStation | 0.2 s | 0.7 s |
| Nintendo DS | 0.4 s | |
| PSP | 0.7 s | |
| Nintendo 64 | 0.9 s | |
| PlayStation 2 | about 3 s, then its load | |
| GameCube | about 18 s | |

PlayStation 2, GameCube, Wii and 3DS boot the game first and take as long as their emulator takes: they show a small spinner
until then. A game that can't continue stands as a normal case:

- **No saved moment:** Xbox (until its core has save states), Wii U, PS3, Vita, ports, ScummVM, PICO-8, TIC-80 and other
  emulators without one. A game you haven't quit yet stands closed too. PlayStation 2 games stand open from your next Quit.
- **The game now runs on another emulator or core:** its moment belongs to the old one. The start says so and begins fresh. On
  pocket-ui's own host the old moment moves to a free save slot with its picture, and the message says which one: switch back
  and Load it from there. This holds after a game on another emulator or core you played in between.
- **The game's file changed** (a new copy or a different version, judged by what is in the file, also the tracks of a `.cue` or `.m3u`; copying the card alone changes nothing): a moment of another file isn't loaded. The start says so and
  begins fresh; the moment moves to a free save slot under Load, and the message says which one.
- **A soft patch was added, replaced or removed** ([patches](patches-msu1.md)): the same, because the patched game is another game to its moment.
- **Another game has the same file name** (in another folder of the system): they share save states, see [troubleshooting](troubleshooting.md). A moment the other game may have written isn't loaded, and the start says so.
- **The moment is gone** (you deleted it, or a card was swapped): the start says so and begins fresh. In-game saves are never
  touched by any of this.
- **The emulator refuses the moment** (after an update of its core): the same, "Couldn't go back to that moment", and the
  moment goes to a free save slot. With all eight slots full it is kept on the card and moves into the first slot that is
  free at a later start.
- **The newest moment is damaged** (a card that didn't finish writing it): it is kept on the card, and the game goes back to the moment before it and says
  "The game didn't close normally: back at your last saved moment", as after a crash or an empty battery.

There is no switch for the open case. A game whose file, patch or emulator changed doesn't load the old moment. With
[Continue where I quit](settings-playing.md#continue-where-i-quit) off, a Quit keeps no new moment and the switch's line says so; on
pocket-ui's own host the older moment no longer stands open (it stays under Load), and moments from sleep still do. Motion off: the game is simply out, and the spinner's dots
stand still.

## A game that got stuck

Now and then a game hangs inside its emulator: the picture stands still and no button does anything, while the
emulator itself still runs. Quitting such a game would save the hang as your moment, and every Continue after it would
hang again. pocket-ui looks first:

- **On pocket-ui's own host** a game counts as stuck when its picture hasn't changed for 30 seconds of play while you
  pressed several buttons, Start among them, and nothing on the screen answered, and the picture isn't dark. Time in
  the pause menu or asleep doesn't count; fast-forward, rewind, a Load and From the start begin the count again. Games
  drawn by the graphics chip (N64, PSP, Dreamcast and the like) are not judged.
- **On PlayStation 2** ARMSX2's own numbers decide: the console runs at full speed but draws nothing for a whole minute
  (two of its reports in a row, since the last loaded moment), and the picture under the pause menu isn't dark.
- GameCube, Wii and 3DS report nothing that tells, so they are never judged; Previous quit is their way back. Xbox
  keeps no Previous quit yet.
- A game that has no moment yet is saved as always: there is nothing to keep.

Then Quit leaves Continue on your last good moment, saves nothing new, and the shelf says "The game seemed
stuck, so your last Continue was kept." Your in-game saves are written as on every Quit.

For a hang pocket-ui didn't catch, **Load → Previous quit** in the pause menu goes back to the moment before the last
one ([Saving in the pause menu](pause-menu-saves.md#save-slots-where-i-quit-and-before-load)).

## A moment that didn't load

On GameCube and Wii, Dolphin starts right on your moment, so you never see the game's intro first. On PlayStation 2
and 3DS the emulator loads your moment a few seconds after the game starts. Either way pocket-ui checks that it really
read it. If the emulator doesn't take it, pocket-ui asks once more. When it still didn't load, the game simply runs from
its own save, and nothing you had is lost:

- The pause menu says "Couldn't load where you quit. Load › Where I quit tries again." **Load › Where I quit** in the pause
  menu tries your moment once more.
- If you quit within a minute, nothing is saved over your moment. Continue still takes you back to it next time.
- When you quit later, your new moment becomes Continue as always, and the one that didn't load becomes
  **Previous quit** in Load. pocket-ui also keeps a copy of it beside your states (its name ends in `.kept-` and the date)
  that no later Quit replaces. If the games card is too full for that copy, the Quit saves no new moment over it, and the shelf says so.
- Back on the shelf, a notice says "Couldn't load where you quit, so the game started from its own save. That moment
  is kept: Load lists it."

A moment can fail to load after the emulator itself changed (a new system image), or when the game file changed.

PSP games start their own engine first, and pocket-ui waits until it really runs before it loads your moment. Until then
Save and Load say "The game is still starting. Try again in a moment." If the PSP engine refuses the moment, the game starts
once more from its own save and the moment stays under Load. **From the start** on PSP also closes the game and starts it again.

## When your moment can't be protected

Before a game goes back to your moment, pocket-ui puts a small mark beside it on the card. If the power goes off while the
game loads, the mark makes sure that nothing takes the moment's place. When the mark can't be written, the game doesn't start.
A message names the reason and asks what to do. Your moment is unchanged.

- **A: Try again.** Free some space first when the card is full, or rename the file the message names.
- **X: Start without it.** The game begins from its in-game save. Your moment stays on the card and is kept when you quit.
- **B: Back.** Nothing happens.

The same care goes for a save that was being put back from [Older saves](storage.md#older-saves) or a backup when the power went off:
pocket-ui finishes that before the game starts. If it can't, the game doesn't start, a message says why, and nothing is deleted.

## Where was I?

Back to a game after more than two weeks: while its moment loads, a quiet card at the bottom of its picture says when you
played it last ("Last played 3 weeks ago"), how long you have played it, and your note from the
[game card](library.md) if you wrote one. For a game whose save pocket-ui can read, where you are in it ("8 badges ·
Charizard Lv. 45 · game clock 31:12", [Where you are in the game](library.md#where-you-are-in-the-game)) takes the place of the
time played: the game's own clock is in it. Nothing asks you anything. On pocket-ui's own host the game stands still at your
moment until you press any button, without sound, so you can read it and miss nothing. That button just starts play. Other emulators show it until the game
is there. A press while the picture is still loading also skips the card. If the picture or moment cannot be loaded,
the game starts without waiting for the reminder. A game played within the last two weeks, a game that starts fresh and
Kids Mode show no card. Easy shows only when you played last and your note. It is **off** until you switch it on:
Settings → Playing → [Remind me where I was](settings-playing.md#remind-me-where-i-was). The lines about where you are in the
game on the shelf and the box's back don't depend on it.

![Where was I?: last played 3 weeks ago, where you are in the game ("Crono Lv. 24 · game clock 11:38") and your note, over the game](pictures/where-was-i.webp)

## On Android

It works the same way in pocket-ui for Android, out of the box, for the games you play in pocket-ui's own player: **A** on
your last game and you're back in that moment. Games that open in another app, like RetroArch, can't continue this way.

- **Home, or switching apps:** your moment is saved on the way out, and the game stands open. Returning to the running player leaves it paused until Continue.
- **The game was killed while on screen** (a crash, or Force stop): you're back at the last moment that was saved, and the
  start says so.
- **The file changed, the emulator refuses the moment, or a newer in-game save exists:** the game starts fresh and tells you. The
  moment isn't lost: it moves to a free save slot and the message says which one, so Load gets you there. If all eight are full it's kept aside.
- **The file is gone, or Android took back access to its folder:** a message says so and nothing is touched. Put the file back
  or pick the folder again, and the moment is still there.

With **Remind me where I was** switched on (it is off until you do: Settings → Playing → **Remind me where I was**), the internal player shows the **Where was I?** card after more than two weeks on the
restored frame for as long as you need. Any press or touch starts play immediately. Easy leaves
out the total play time.
A failed resume shows no reminder. In particular, a short old PSP moment opens **Recovery**
with an explanation; the moment remains under Load and the in-game save is kept safe.

### From your Android launcher

pocket-ui for Android can put your last game right on your Android launcher, one tap from play:

- **The Continue widget:** long-press an empty spot on your launcher, choose **Widgets**, find **pocket-ui** and drag
  **Continue** out. It shows your last game in its case, its name and its console. Small (2×2) it shows the case and the name;
  wider (4×2) it also says **Saved moment** when the game goes on where you left it, or **Last played** when it starts anew
  (a game in another emulator app, or one without a saved moment yet). One tap starts it the way Continue on the shelf does,
  in pocket-ui's player or in its emulator app. Before your first game it says **Nothing to continue yet**, and a tap opens
  your shelf.
- **Shortcuts on the icon:** long-press the pocket-ui icon for your last four games; tap one to start it, or drag it onto your
  launcher.
- **The Quick Settings tile:** pull down the quick settings, edit them and add **Continue**. A tap starts your last game. While
  the device is locked the tile doesn't name the game and asks you to unlock first.

They show what the shelf would continue, and they catch up each time you leave pocket-ui. A game that was hidden, deleted or is on a card that is out opens the shelf with a note instead. The widget is not offered
on the lock screen.

## In-game saves

In-game saves (the kind a cartridge keeps, "battery saves") on pocket-ui's own host are written
every 10 seconds when they change and again when you quit. They are stored in the same place and
format RetroArch uses, so they work with both. A different save that lands on the card while you play is never written over
([When another save arrives](pause-menu-saves.md#when-another-save-arrives-while-you-play)).

If pocket-ui’s own host is still loading a game after three seconds, “Loading the game…” and a spinner stay visible until loading finishes.
