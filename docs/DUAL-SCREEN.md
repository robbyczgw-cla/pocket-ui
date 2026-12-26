# Two screens: the RG DS Plus

The **Anbernic RG DS Plus** has two 1024x768 panels, one above the other, touch on the lower one only (ROCKNIX's RK3566
image, docs/DEVICES.md). Automatic activation is limited to that profile and requires both enabled outputs. A second
output for tests and the virtual device needs the explicit `POCKETUI_SECOND_OUTPUT` override; every other handheld keeps
its single window without it.

The upper screen is pocket-ui as on every handheld, unchanged. The lower one is the **console deck** (Variant C of
the RG DS Plus concept): the console of the game the shelf rests on stands on a wooden
table, its cartridge, DS card or disc lies on the table beside it, and an info card below says where you are, with its
save slots at a glance (a square a slot, lit where it holds a save) and the game's trophy cup at its end, when it has
one. The table is calm: the console and its medium stand as one group in its middle (`console_deck::group_shift`), and
the game's box stays the upper screen's, whose cover stands large right above, so it never shows twice. The medium keeps
the table's left part (`console_deck::Layout::lane`): however wide a console lies on the table (a GBA, a PSP), the
medium lies beside it, never left out. While the deck shows, a system's case on the upper shelf leaves its console off
its front (`App::case_console_shown`): the console stands once, below. A screen taller than 4:3 (Android's
lower panels, the AYN Thor's 1240x1080) gives its extra height to the card and a deeper table, the table's back edge
higher. In Retro the card is Retro's pixel window (`retro::frame`), in the other styles a rounded card.

A handheld on the table is the one-screen start's rig, in the colour the player chose: the deck and the shelf start
draw one rig, one seat and one slot for it (`insert_rig::is_desk_pixel_rig`, `HANDHELD_RIGS`), so its cartridge or card
goes in square behind the middle of its screen (the Vita's card left of the middle, as on the PCH-1000) and closes flush
with the case on both screens alike (`assets/media/rig/<system>/rig.json`). Its display shows the game: the player's own
last moment (the Continue picture) or the downloaded screenshot (`cabinet_tv::source`, Settings › Look › Played games on
TV), laid into the display of the frame the rig draws, tilted as the handheld stands, a DS's or 3DS's frame split over
both of its screens (`insert_scene::Rigged::display_frame`, `console_deck::rig_glass`). A game without a picture keeps the
handheld's own dark display. The picture is made on the TV's thread and laid in once per rig (`Deck::rig_lit`), so the
deck's frames only copy it. The PSP turns round and takes its UMD in the door at its back, as at the one-screen start.

The deck stands in the upper screen's room: in a room theme (80s, 90s, 2000s, Firefly) the wall behind it is that room's wall
(`era_room::wall`, its board at the desk's back edge), the desk is the room's wood or brushed aluminium, the era's lamp
stands at the desk's back left and its light is baked into the wall and the desk (`era_room::light`). The lamp
and the decorations use whole multiples of their original pixels. The lamp fits the space left by the widest
console and medium. The handheld fills its room without rounding its scale down to the next integer. The other themes
keep the page's colour behind the table, under a soft warm studio light over the console and its medium (`era_room::light` on
the page's colour, in Retro's pixel blocks under Retro). Seasons (On) adds the small wreath on the wall at Christmas and New Year and the
snow globe on the desk right of the console in winter, never over the console, the medium or the strip. All of it is painted once per size,
theme, appearance and room light (`deck_room_kept`) and only copied afterwards.

| | Upper screen | Lower screen |
|---|---|---|
| Home, a game | pocket-ui as on every handheld, in every look | its console and its medium as one group in the table's middle (its box is the upper screen's); the info card: its name, "Last played …, … in total" (or "Not played yet"), what its case knows (Case Knows, else the achievements line), and "Save slots" with a square a slot at its right end (where the card is too narrow for them, "3 of 8 save slots" in the line instead) |
| A on that game | the shelf stays; the game's window comes as soon as it is ready (nothing is held for the start below) | the medium goes into the console's slot, the slot lights, the screen fades (Cozy 1.6 s, Quick 0.43 s, the shelf start's own clock), with the shelf start's sounds |
| A system | as always | its console on the table, its name and how many games |
| Any other row | as always | the table and "Choose a game: its console shows here." |
| A game's card (X), the recent games (SELECT) | as always | that game's deck (the card's game, the switcher's card) |
| A menu, Settings | as always | stays as it was |
| A game | the game | off once the start below has played: `output <lower> power off` and its backlight's `bl_power` 4, back on after it |
| The pause menu over a one-screen game | the menu as always | on: the game in its console under a soft light, the slot lit (`console_deck::IN_SLOT`), its name and play line, and a large **Continue** card while the menu's main page is in front (`console_deck::pause_layout`, `second_screen::power_now`). Our Android player's lower display adds the save slots and, for a split DS game, Swap screens (docs/ANDROID-DUAL-SCREEN.md) |
| The game ends (Quit, or it closes) | the shelf | the eject: the medium comes up out of the slot and back onto the table (Cozy 0.9 s, Quick 0.35 s, `console_deck::eject_moment`), the screen coming up from black; then the deck at rest with the new play time |
| DS, DSiWare | DraStic over both screens | left on for the emulator; our window goes to sway's scratchpad and comes back after (on the lower output's workspace, so the shelf above stays fullscreen) |
| DS chosen in pocket-core (Runs on) | the game, both DS screens in one window | off, as for any one-screen game (`second_screen::running_key`) |
| Settings → Screen & sound → Lower screen: Off, or Kids mode | as always | off, outside DS games too |

DS games start in ROCKNIX's DraStic on the RG DS Plus when nobody chose a runner (`hostsys::two_screens_rocknix_first`,
the launch resolver's `rocknix_first`; pocket-core's DS cores stay a choice in Runs on and draw both DS screens into one
window): its window lies over both panels as from ROCKNIX's own menu, and pocket-ui leaves
it so (`hostsys::spans_both_screens`, `control::game_on_both_screens`) instead of making it fullscreen on the upper one.
N64 and Dreamcast stay on ROCKNIX's emulators as on the other small chips (`Model::small_chip`). Touch: the RG DS Plus's
lower-panel touches never reach the shelf, quick settings or a menu above, from startup on, even before output detection
or when the second window is unavailable (`touch::Ignored::LowerScreen`). The deck takes them (`App::second_touch`), on
lift and only as a button would: a tap on the deck of the shelf's game opens its card above (X), a tap with a card open
closes it (B), a tap on the pause's Continue card resumes the game (the card shows only while the menu's main page is in front, nothing over it); a tap never starts a game, and
a dark screen, a start or eject playing, a game, Kids mode, setup or a page over the shelf drop it, and no lower touch reaches anything above (a notice's keys, skipping a start). In a DS game the touches are the emulator's. The lid sleeps through the usual lid path (`SW_LID`, docs/SLEEP.md); the screen-off and the
brightness row move the upper panel's backlight, and the lower one follows its level (`second_screen::follow_light`).

On other profiles, without an explicit testing override, no second-screen thread, output query, window or hardware
command runs. pocket-ui for Android shows the same deck on a dual-screen handheld's second display
([ANDROID-DUAL-SCREEN.md](ANDROID-DUAL-SCREEN.md)). Backlight selection and brightness mirroring are limited to the RG DS Plus profile.

## What the device must confirm: `second_screen::Panels`

Everything the RG DS Plus has to confirm is one table from ROCKNIX's sources, logged once at start, and changed on the
device without a new build by `POCKETUI_DUAL_PANELS` (in `/storage/pocket-ui/dev.env`). The device session of
05.11.2026 (`rgds-capture/`) logged it "all found" and the shelf on DSI-2.

| Key | Value | From |
|---|---|---|
| `top` | `DSI-2` | `111-sway-init`: the last connected connector is the main output (`con`) |
| `bottom` | `DSI-1` | the other one (`second_con`): powered off for EmulationStation, on for DraStic |
| `top_light` | `backlight1` | `rk3568-anbernic-rg-ds-plus.dts`: dsi1 has `backlight1` |
| `bottom_light` | `backlight0` | dsi0 has `backlight0` |
| `touch` | `Goodix Capacitive TouchScreen` | one GT911, `touchscreen-size` 1024x768 (`1046:911:Goodix_Capacitive_TouchScreen` in sway) |
| `touch_turn` | `0` | landscape like the panel; only logged |

The log line, e.g. `second screen: panels top DSI-2 (light backlight1), bottom DSI-1 (light backlight0), touch "Goodix
Capacitive TouchScreen" turned 0; sway has [DSI-1 1024x768, DSI-2 1024x768], backlights [backlight0, backlight1]; all
found`, ends in `CHECK: ...` for what isn't there. With the outputs the wrong way round:
`POCKETUI_DUAL_PANELS=top=DSI-1 bottom=DSI-2 top_light=backlight0 bottom_light=backlight1`. The touch screen opened is
the `touch: <name>` line.

## How it works

`second_screen.rs` decides (the table, which outputs, lit or not, the sway commands; unit tests), `app_second_screen.rs`
has the window: a second winit window with the app_id `pocket-ui-second` and the title `pocket-ui game info` (none of
the words of ROCKNIX's rule for emulators' second windows), placed by a `for_window` rule set before it opens, with
`no_focus`, and the shelf's window moved to the upper output with the focus (ROCKNIX's rules name EmulationStation's
window). Every power change ends with `focus output <upper>`, so a game opens there. The game rules in `control.rs`
(`for_window`, `show_ui`/`show_game`) leave `pocket-ui-second` alone.

The deck is made once the selection has rested 180 ms (`FOLLOW_MS`), so scrolling paints nothing below
(`app_console_deck.rs`; layout and the start's clock in `console_deck.rs`, unit tests). Its pictures are the shelf
start's: the console from `scene_sprite` (the same fitted picture the start scene uses on a 768-line screen), the medium
made as the start makes it (`App::deck_game`: the case's cover, the real label when there is one, printed discs), the slot
from `insert_scene::slot_of`. The shelf's own start cache is left alone, so the upper screen keeps its warm pictures.
Making the deck reads only what is in memory plus the save slots' file times (`CardSaves::of_core`); what the case knows
comes from its own thread (`case_progress`) and repaints the deck when it arrives. A on the game the deck shows starts the
start below (`second_screen_launch` from `launch_animation`): the upper screen plays no start of its own and holds no game
window; the screen below stays lit for the start (`second_screen::power_starting`), then goes off or to DraStic.

When ROCKNIX's own scripts power the lower output on during a one-screen game (vertical-check's lowerdeck for
RetroArch), the controller sees it at its next look and switches it off again (at most two seconds). The recovery
helper exits with an error when a light is missing or a write or sway command fails, so the launcher keeps its note.

One controller thread serializes placement and power changes, coalesces pending requests, and retries failed writes.
After any partial failure it reconciles the window as well as output power, including when the next request returns
to the previous state: quitting DS restores Game info, and going back to DS hides the info window again.
It checks enabled outputs every two seconds, drops the second window when either disappears, and creates a fresh
window on reconnect. Placement rules are installed once per output, so reconnects do not accumulate sway rules.
Failed surface presentations retry with the presenter's backoff; waking asks for a fresh frame. Sleep overrides
Game info and DS's two-screen request. Wake restores the upper output; the controller restores the lower output
according to the game and setting, so a one-screen game keeps its lower panel dark.

Before the first RG DS Plus power write, the worker creates `/tmp/pocket-ui-second.restore`. The launcher uses it
on exit, abort or SIGKILL: after ending the game, `pocket-ui --restore-second-screen` restores both `bl_power` values,
brightness (including the saved light-sleep level), and output power before restarting or returning to
EmulationStation. Other profiles do not create this note or write either panel's backlight.

### Lower screen: Game box

Settings › Screen & sound › Lower screen: **Game box** (`LowerMode::GameBox`, settings.json `second_screen_box`) shows the
selected game's case as a box in the hand instead of the table: its front with the cover (`box_front`, the shelf's own
case), its spine (the shelf's, with the real spine photo when ScreenScraper has one) and its original back when Real box backs is on and a scan is available.
Otherwise `game_box::BoxView::paint_back_only` lays out progress, screenshots and facts at the case's own proportions
(`app_box_spin.rs`). `box_spin.rs` maps the three pictures onto a cuboid in perspective (smooth outlines, no seam where
two sides meet, a sheen that slides over the print as it turns) and keeps the turn: a drag turns it all the way round
(`DRAG_HALF_TURN` of the width for half a turn) and tilts it a little (`PITCH_MAX`); let go moving, it keeps the
finger's speed, slows down (`FRICTION_S`) and settles on a side it stops near. Front, Spine and Back under it, or a
double tap on it, turn it there the short way. The next game stands front on, and a drag still going on as the shelf
moves on turns the new box no more until the finger lifts. A touch Android takes back (`ACTION_CANCEL`,
`SecondDisplay.nativeTouch`) ends the drag without a tap or a flick. The pictures are made once per game and size (again
only when a cover, screenshot or real back arrives, or what the back says of achievements or RomM); a turn only maps them, and the screen is painted only while the box
moves (`Spin::wake`). A system or a row that is no game keeps the table. The start, the pause and the eject play on the
table as with Game info. `--snapshot second:box-late:<system>:<name>[:held|turning]` (and `spin-late:…`)
paints a back whose achievements and RomM text are read late. `--snapshot second:box:<system>:<name>[:<moves>]` plays moves through the touch path
(`App::box_spin_snapshot`; tests/second_screen_box.rs).

### The search's keys below

While the game search is on its keys (`search_page::Focus::Keys`) and the lower screen is a lit touch screen at rest (the
RG DS Plus, a second output named for testing, or on Android a built-in panel, `Pair::built_in`, never a TV), the keys are
on the lower screen and the search above keeps its whole height for the list (`app_lower_keys.rs`, `App::lower_keys_on`).
`touch_keys.rs` has the board without painting it: QWERTY (QWERTZ in German), a `123` layer of digits and signs, Shift
(one capital), Space, Delete, Clear and Done, laid out a little taller than wide and at least 9 mm high where the panel's
density is known (`type_scale::second_ppi`), with the line of what is typed and found over the keys. A key acts on the lift
where the finger is then; a touch Android takes back (`ACTION_CANCEL`, `Note::TouchCancel`) types nothing and leaves no
key pressed. What a key types goes through `SearchPage::edit`, the same rules as the keys above (the last time's query
goes with the first letter, Done to the list as START, refused while it is empty, Delete never closes). The gamepad types
on: its key is lit below, and moving onto the digit row shows the `123` layer. Done (to the list), B or SELECT (closing the
search) or a game started take the keys away; `lower_keys_tick` paints the lower screen's own view again at once and the board
opens as letters next time. `--snapshot second:keys[:<system>:<name>][:<moves>]` plays taps, slides, cancels and gamepad
buttons through the touch path, `search:<state>:below` paints the screen above with the keys below
(tests/second_screen_keys.rs).

## Trying it without the device

`--snapshot second:game:<system>:<name>` paints the lower screen at rest, `second:start:<system>:<name>:<ms>` that long
after A, `second:pause:<system>:<name>` the game in its console under the pause menu, `second:eject:<system>:<name>:<ms>`
that long after the game ended, `second:system:<system>` a system and `second:none` any other row; `POCKETUI_DEVICE=rgdsplus
POCKETUI_SNAPSHOT_SIZE=1024x768` (or `640x480`, the first RG DS's panels) paints it at the device's size, and the upper
screen with the same environment. tests/second_screen.rs renders both sizes in English and German. In the virtual
device: `scripts/vdev.sh up --device rgdsplus` has both screens (two 1024x768 headless outputs, the panel table pointed at
them, the touch panel below; docs/VIRTUAL-DEVICE.md), and `vdev.sh shot NAME` writes each screen. By hand on another
profile: a second headless output and `POCKETUI_SECOND_OUTPUT` naming it (it wins over the table and shows the Settings
row).

```sh
swaymsg create_output
swaymsg 'output HEADLESS-1 mode --custom 1024x768@60Hz position 0 0'
swaymsg 'output HEADLESS-2 mode --custom 1024x768@60Hz position 0 768'
echo POCKETUI_SECOND_OUTPUT=HEADLESS-2 >> /storage/pocket-ui/dev.env   # then vdev.sh deploy
grim -o HEADLESS-1 top.png; grim -o HEADLESS-2 bottom.png
```

Screenshots and the pause menu's picture of a one-screen game take the upper output only (`grim -o`,
`second_screen::grim_output`); while the DS emulator plays over both, a screenshot keeps both DS screens.

Not done yet (the concept's later steps): the touch keyboard below, the pause menu's rows on the lower screen, dimming
the lower screen after 30 s idle and off after 2 min, and real-device acceptance and performance measurements on the 1 GB RK3568. The deck has no animation at rest: after its pictures have come (three
repaints at most, `AGAIN_MS`) no lower-window frame deadline remains.

The lower window keeps its own image dependencies: a decoded cover requests a frame only on the window using it.
`POCKETUI_TRACE` records successful lower presentations as `second-frame` for idle measurements; see IDLE.md.

## Compositor-agnostic contract (Sway and KWin / KDE Plasma 6)

`second_screen.rs`, `display_out.rs`, `sleep.rs`, `control.rs`, and `standalone.rs` speak one shared Sway IPC wire
protocol over `$SWAYSOCK`. On Sway handhelds (`20261001` through `20261202`), Sway serves `$SWAYSOCK` directly and
nothing in the Sway path changes. On KDE Plasma 6 Desktop Mode and ROCKNIX `kwin-env`, the `pocket-kwin` bridge serves
the exact same `$SWAYSOCK` contract using `src/sway_ipc_server.rs` and `src/wm_contract.rs`:

- **Placement and focus:** `for_window [app_id="pocket-ui-second"] move container to output <bottom>`,
  `fullscreen enable`, and `no_focus [app_id="pocket-ui-second"]` are deduplicated per rule, move `pocket-ui-second`
  onto `<bottom>` fullscreen, and keep active focus on `pocket-ui` on `<top>`.
- **Emulator handover (`Power::Emulator`):** `move scratchpad` hides `pocket-ui-second` idempotently (repeated hide
  commands never toggle it back visible) and `scratchpad show, floating disable, fullscreen enable` restores it on
  `<bottom>` without stealing focus from `<top>`.
- **Outputs, hotplug, DPMS, and screenshots:** `GET_OUTPUTS`, `GET_WORKSPACES`, `SUBSCRIBE ["output"]` with
  `EVENT_OUTPUT`, `output <name|*> power on|off`, mode/transform changes, and `pocket_grab [-o <OUT>] <file>` work
  identically across Sway and `pocket-kwin`.

`tests/wm_dual_contract.rs` verifies all eight contract areas identically against both a reference Sway IPC server and
the compiled `pocket-kwin` binary. For KDE Plasma 6 Desktop Mode (including Steam Deck Desktop Mode), isolated launcher
and unprivileged user installer scripts live under `deploy/kwin/`.
