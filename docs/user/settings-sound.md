# Settings: Screen & sound, Controls

The **Screen & sound** and **Controls** categories from [Settings](settings.md). *(In earlier versions these lived under
Controls & sound; Brightness and Volume were only in [quick settings](quick-settings.md), Screen colour and Night light
were under Look, and Zoom in the pause menu has moved to [Playing](settings-playing.md#zoom-in-the-pause-menu).)*

## Screen & sound

Settings → **Screen & sound** covers display output, audio levels, colour warmth and menu feedback.

| Entry | What it holds |
|---|---|
| **Brightness** | Screen brightness, always synced with [quick settings](quick-settings.md) and START + Vol. Adjust step-by-step with Left/Right; going past the lowest hardware backlight drops into extra-dim software dimming. On the RG556's Linux card (pre-alpha, at your own risk) it appears when the system has a backlight driver |
| **Volume** | Master volume for games and menus, synced with quick settings and the hardware volume keys. Adjust with Left/Right; stepping past the lowest audible hardware step enters seamless Night volume sub-steps (50%, 25%, 10% software gain) for pocket-ui's own player and UI sounds before muting (external Android standalone emulators manage their own mixers). On Anbernic H700 handhelds, Night volume runs over headphones, Bluetooth, USB audio and HDMI, while the built-in speaker steps directly from 5% to mute so the speaker amp powers down silently |
| **Night light** | Warmer, low-blue evening screen colours in menus and games: **Off** (default), **On** or **Scheduled** with adjustable strength. Also in [quick settings](quick-settings.md). See [Night light](#night-light) |
| **Lower screen** | Handhelds with two screens (the RG DS Plus, and Android handhelds with a second display such as the AYN Thor or the Retroid Pocket Duo): what the lower screen shows below your shelf. **Game info** (default): the selected game's console on a table with its cartridge, DS card or disc beside it, and a strip with when you last played, how long in all, what its save knows and its save slots; A plays the start right there, the cartridge goes into the console; the pause menu shows your game in its console with a Continue button. **Game box**: the selected game's box, large, to turn with your finger: drag sideways to turn it all the way round, up or down to tilt it, flick it to let it spin, and tap **Front**, **Spine** or **Back** (or double tap the box) to turn it there, to see the original artwork when available or a back with your progress and game details; a system shows its console on the table. **Achievements**: the game's trophies, or its console on the table when it has none or you are not signed in. **Off**: the lower screen stays dark. In a game it is off, except under the pause menu and for DS games, which use both screens. Kids mode keeps it dark. Toggle with A or Left/Right. See [Two screens](library.md#two-screens-rg-ds-plus) |
| **While playing** | Dual-screen Linux handhelds (such as the RG DS Plus) and Android handhelds with a built-in second screen (such as the AYN Thor or the Retroid Pocket Duo), while Lower screen is on: what that screen shows while you play a game in pocket-ui's own player. **Off** (default): it stays dark, kind to OLED screens. **Console desk**: the game's deck, with your first four save slots (Save, and Load with a second tap to confirm) and buttons for **Fast-forward**, **Screenshot**, **Mute**, **Pause menu** and **Screen off** (tap the dark screen to bring the deck back), plus tabs for **Manual & notes** and live **Achievements**. **Manual & notes**: opens the live map and strategy guide reader for the game's multi-map sets, `_shared/` charts, instruction booklet, Markdown or text walkthroughs (with chapter jumps, touch zoom/pan, Screen off backlight toggle and saved bookmarks), box back or personal note, falling back to the desk when none exist. Taps there never pause the game. The pause menu shows your game with Continue and the save slots as always, and Continue brings back what you had open. DS, 3DS and GBA DS splits keep both screens. Toggle with A or Left/Right. See [Two screens](android-mvp.md#two-screens) and [Two screens (RG DS Plus)](library.md#two-screens-rg-ds-plus) |
| **Menu sounds** | Subtle UI clicks (separate from game **Volume**). Press A to toggle On/Off, Left/Right to set click volume. See [Playing](playing.md#menu-sounds) |
| **Case sounds** | Tactile case clicks, cartridge/disc insertion sounds and CRT switch-on hum (Shelf and Cabinet layouts only; requires Menu sounds On). Starts **On**; toggle with A or Left/Right |
| **Mono audio** | Mixes left and right audio into one channel on both outputs in pocket-core games and pocket-ui's own sounds (helpful for one earbud or single-ear listening). Starts **Off**; toggle with A or Left/Right |
| **Clock** | How the time in the top corner reads: **24-hour** (13:28, the default) or **12-hour** with AM and PM (1:28 PM). Switch with A or Left/Right; every corner follows at once, the pause menu's too. pocket-ui for Android has no row: it follows Android's own 12/24-hour setting |
| **Headphone pause** | Immediately mutes and pauses the running game if wired or wireless headphones disconnect, showing a quiet notice in the pause menu. Starts **On**; toggle with A or Left/Right |
| **TV dock mode** | Handhelds with external HDMI or USB-C DisplayPort output (and Android handhelds): switches automatically to a non-destructive TV profile with larger text, optional TV shelf layout, TV screen frames, safe area margin, external controller as Player 1 and HDMI audio routing on PipeWire Linux systems (ROCKNIX H700 keeps audio on the handheld; BaseOS H700 and Android manage HDMI audio themselves, so the TV audio setting is hidden there), restoring your handheld settings when unplugged |

Case sounds sits right beneath Menu sounds because it depends on it; if Menu sounds is Off, the footer reminds you.

The NES door sound comes from "NES door slam.mp3" by florn (freesound.org/s/454468/),
under CC BY 3.0 (creativecommons.org/licenses/by/3.0/). It was trimmed, mixed to mono,
filtered, faded and levelled. The other new recordings are CC0 1.0, by XenosNS (NES),
lartti (tray), ottoojala (jewel case), and ryanharding95 and ewellis (DVD cases).

### Night light

Settings → Screen & sound → **Night light** has its own page: [Night light](night-light.md).

## Controls

Settings → **Controls** puts button layouts, per-controller remapping, button testing, haptics, game rumble and stick LEDs in one place.

| Entry | What it holds |
|---|---|
| **Buttons** | Choose which face button confirms in pocket-ui menus and how button icons look in hints, with a live four-button diagram. See [Buttons](#buttons) |
| **Controller setup** | Custom per-controller button mapping across menus and games. Pair wireless pads under Connections → [Bluetooth](bluetooth.md). See [Controller setup](#controller-setup) |
| **Test buttons** | Live button, trigger and analogue stick tester showing what each input does in menus and games. See [Test buttons](#test-buttons) |
| **Haptics** | Crisp, subtle tick as you move through menus (on every screen that clicks). Toggle with A; starts Off |
| **Game rumble** | Rumble in every game, On or Off. Toggle with A; starts On. See [Game rumble](#game-rumble) |
| **LEDs** | Analogue stick ring lights: Off, solid colour or battery colour (shown only on handhelds with sticks). On the TrimUI Brick this row is **Lights & buttons** for the Brick's LEDs, F1/F2 keys and mute slider (on the Brick Pro: its lights and F1/F2 keys). See [LEDs](#leds) |

### Buttons

Settings → Controls → **Buttons** shows two switches above a diagram of your four face buttons with their current hint
icons, labelling which one is **Confirm** and which is **Back**. A footer line confirms which button selects right now.
Flip either row with A or Left/Right; the new layout takes effect on your very next press and saves immediately.

#### Button layout

Sets which physical face button acts as A, B, X and Y in pocket-ui's menus:

- **Nintendo** (default): A right, B bottom, X top, Y left, matching the Mini V2's printed buttons.
- **Xbox**: A bottom, B right, X left, Y top, matching an Xbox controller.

Menus only; in-game controls and safe mode always follow the physical buttons. See
[Controls](controls.md#button-layout) for the exact rules.

On Android, your handheld's own OS setting controls Confirm/Back (like Controller style on Odin), so Buttons shows
Button symbols and **Game buttons** instead ([Android](android-mvp.md)): where A sits in games, **Auto** (the pad's make
decides; unknown pads count as Xbox), **Xbox** (A bottom) or **Nintendo** (A right). Change it when A and B are swapped in
a game. Xbox, PlayStation and Nintendo controllers keep their own places whatever it says.

On the experimental **AYN Odin 2 Mini** and **Odin 2 Portal**, menus default to **Xbox** (A bottom, B right, X left, Y
top) to match their printed labels, while the original Odin 2 defaults to Nintendo. Your saved choice always wins, safe
mode always uses the printed layout, and games keep positional controls (so screenshots are always HOME + the right face
button, printed B on Mini/Portal, regardless of menu layout).

#### Button symbols

Changes how the four face buttons appear across hint bars, dialogs, the pause menu, this manual's chips and the controls
diagram:

- **Nintendo:** plain A, B, X and Y letters.
- **Xbox:** coloured A (green), B (red), X (blue) and Y (yellow).
- **PlayStation:** cross (A), circle (B), square (X) and triangle (Y).

Retroid and AYN handhelds default to Xbox icons, Anbernic handhelds to Nintendo; your pick always wins. Symbols are
purely visual; mix and match freely with [Button layout](#button-layout). Text descriptions below lists still refer to
buttons by letter.

### Controller setup

Settings → Controls → **Controller setup** lets you remap any connected controller and remembers it across reconnects:
pick the controller at the top, then press each desired button. Also accessible mid-game via Pause menu → Options →
Controls. See [Controller setup](controls-settings.md#controller-setup).

### Test buttons

Settings → Controls → **Test buttons** displays raw controller inputs live, ideal for diagnosing a sticky button, quirky
trigger, stick drift or verifying a custom remap.

![Test buttons: the controller drawn, a trigger half pulled, the last button pressed](pictures/test-buttons.webp)

- **Controller list (left):** shows your built-in pad plus every connected Bluetooth and USB controller with its player
  number and connection type. A dot lights whenever any input is active, and whichever pad you press draws on the right.
- **Live diagram:** face buttons, D-pad, L1/R1, SELECT, START, HOME and both sticks highlight as you press them. Face
  button labels reflect your [Button layout](settings-sound.md#button-layout) and custom remaps (remapped buttons show a
  small dot).
- **Triggers:** displays pull percentage live; the tick mark shows the press threshold (55%), releasing below 40%.
  Digital button triggers jump straight to 100%.
- **Sticks:** live X/Y values from -100 to 100 with a centre box showing the menu dead zone.
- **Last input:** identifies the controller, player number, menu action (A/B/X/Y/etc.) and in-game console button (noting
  **Remapped to** when moved by Controller setup). Unmapped inputs display **Not recognised** with their raw name, handy
  for bug reports.

Because every button (including B, START and HOME) is tested here, single presses won't exit. **Hold HOME for 2 seconds,
or hold B + START together on one controller** (a progress bar fills), or tap the bottom-right exit hint. Volume and
power keys work normally. Multiple controllers can be tested simultaneously; each lights independently while the readout
shows the latest press.

### Game rumble

Settings → Controls → **Game rumble** is one switch for rumble in every game. **On** (the start value) lets each game
shake as strongly as its own [Rumble](options.md) choice says. **Off** stops it everywhere, also in a game whose own
Rumble says High. The Options of PlayStation 2, GameCube and Wii games have the same switch as well
([Options for PlayStation 2, GameCube, Wii and 3DS](options-big.md)).
It reaches every game pocket-ui runs itself and ARMSX2 and Dolphin games; 3DS (Azahar) and Xbox games keep their own
rumble. Menu ticks stay under **Haptics**.

### LEDs

On dArkOS the port leaves stick lights to the host.
The R36S has a status LED. Settings and the Tour omit the stick-light controls on this device.

Settings → Controls → **LEDs** (or **Lights & buttons** on TrimUI Brick and Brick Pro) manages analogue stick ring lights
and handheld LEDs. ROCKNIX ships them at full blast; pocket-ui turns them **Off** automatically on first boot until you
enable them here:

- **Lights:** **Off** (dark), **Colour** (single chosen glow), **Cover & console** (ambient lighting that softly follows the
  selected game's cover colour on the shelf and while playing, falling back to the console colour when no cover exists), or
  **Battery** (ROCKNIX's green → orange → red battery indicator where supported).
- **Colour** *(when set to Colour)*: calm presets: blue, warm, teal, green, violet, rose, or **The game's** (warm in
  menus, matching each console's shelf colour while playing).
- **Brightness** *(when set to Colour or Cover & console)*: 25%, 50%, 75% or 100%.
- **Desk charge light:** set to **Candlelight** for a gentle, warm pulsing glow while your handheld rests on your desk
  charging. On TrimUI Brick and Brick Pro, flipping the physical side **FN switch** down when assigned to **LEDs off**
  immediately blacks out all lights, overriding both **Cover & console** ambient LEDs and **Candlelight** until flipped back up.

Adjust with Left/Right or step forward with A. Changes apply immediately and persist across reboots (including at
ROCKNIX boot). On Retroid handhelds they also switch off cleanly during sleep.

On the Anbernic RG40XX H, RG40XX V and RG CubeXX, **Lights** offers Off, Colour and Cover & console (plus Desk charge light).
These models have no battery colours for their rings. The power light is left alone. If an older pocket-ui turned it off, it
comes back on once after the update.

On the experimental TrimUI Brick Pro, **Lights & buttons** has **Lights** (Off by default, Colour, Cover & console, or Battery
& charging), **Colour**, **Brightness**, **Desk charge light**, the physical side **FN switch** override and F1/F2
assignments for all its lights together (stick rings, shoulders, top bar, F1 and F2 keys). Off puts every light out, also
after a restart or waking up. **Custom** (with **Custom LEDs** per light) is on the Brick only; L3/R3 map to stick clicks.
