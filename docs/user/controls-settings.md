# Controls in Settings, setup and on the touch screen

The second half of [Controls](controls.md): navigating Settings, first-start setup, touchscreens, power/volume combos
and controller remapping. For shelf, search, gameplay and pause-menu buttons, see [Controls](controls.md).

## In Settings

Settings opens straight into **Look** on every platform; tap L1/R1 to flip across all eight categories (Connections, Look, Screen &
sound, Controls, Playing, Games, System, Help & tools; see [Open Settings](settings.md#open-settings)). Their icon bar
sits along the top: press Up from the first row to jump into it, switch categories with Left/Right, and drop back in
with Down.

Connections holds Wi-Fi, Bluetooth and network services (Web companion, Remote access (SSH), Tailscale, Syncthing and PC
streaming) where supported (hidden on Android); overlays, hardware tools and other power-user options live under Settings → System →
[Advanced](settings-system.md#advanced). Select with Up/Down, open with A, return with B.

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through rows (Down wraps from last to first; Up from the top jumps to the category icon bar). |
| On the top icon bar | Left / Right (or L1 / R1) switch categories; Down or A enters the rows; B closes Settings. |
| L1 / R1 | Jump straight to the previous or next category (wraps at ends; tap any icon on touchscreens). |
| HOME | Return directly to Home from almost any Settings page (lists, Advanced, About, Battery, Lights, Night light, Cozy extras, Sleep & power, Curator, Emulators). Pages mid-operation (updates, downloads, sign-in, pairing, cleanups, remapping) and a Runs on with a choice not saved yet stay open so nothing gets lost; use B there. On Home/shelf, HOME still opens Quick settings. |
| A | Opens rows ending in **›**; resets Screen colour to Neutral; does nothing on Brightness/Volume; toggles or cycles every inline setting (Appearance, Style, Theme, Text size, Motion, Game start animation, Seasons, Menu sounds, Case sounds, Mono audio, Headphone pause, Haptics, Game rumble, On start, Continue where I quit, Console boot screen, Remind me where I was, Screen frames, Over the game, Zoom in the pause menu, Shelf space, Language). |
| D-pad Left / Right | Adjusts inline rows (without **›**, highlighted with **‹ ›**): toggles switches, cycles values, sets Menu sounds/Brightness/Volume level or Screen colour warmth. On the Buttons page, flips Button layout or Button symbols. |
| B | From a top-level category list, closes Settings straight back to the shelf or game list; from System → Advanced, returns to System on Advanced (B again closes Settings). |

From any Settings subpage (Wi-Fi, Battery, Tools, etc.), B always steps back to the list that opened it (its category
list, or System → Advanced for Advanced rows), even if you jumped there from a shortcut.

### In Wi-Fi

| Button | What it does |
|---|---|
| D-pad Up / Down, L1 / R1 | Move one or five rows at a time. |
| A | Connect, open Other network… / Wi-Fi country / Scan again, or open a saved network's menu (**Connect** / **Forget**). On a network stuck on **Not answering** for a minute, re-enter its password. |
| Y | Quickly forget a saved network (Y again confirms, B cancels). |
| X | Rescan networks. |
| B | Go back. |

Keyboard controls are covered under [Getting started](getting-started.md#4-connect-to-wi-fi).

### In Tools

| Button | What it does |
|---|---|
| D-pad Up / Down, L1 / R1 | Move one or five rows at a time. |
| A | Launch the tool (tools that modify or transmit data ask for a second A to confirm). |
| X | Rescan for tools. |
| B | Return to Settings. |

### While a tool runs

| Button | What it does |
|---|---|
| HOME, held for 1 second then released | Close the tool and return to Settings → System → Advanced → Tools. |
| L1 held + SELECT + START | ROCKNIX's exit shortcut for tools that support it (noted on screen). |

All other inputs go directly to the tool; there is no pause menu.

### In PC streaming

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through PCs and games. |
| A | Pair a PC (leave blank + START to auto-discover), set active PC and fetch games, or stream a game. |
| X | Unpair selected PC (X again confirms, B cancels). |
| B | Go back (or cancel while a pairing PIN is shown). |

### In Backup & reset

| Button | What it does |
|---|---|
| D-pad Up / Down, L1 / R1 | Move through options and backups. |
| A | Start a backup; press A twice to confirm a restore or Reset settings. |
| B | Go back or cancel confirmation. |

### In Bluetooth

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through devices. |
| A | Toggle Bluetooth, start/stop scan, pair a found device, or connect/disconnect a paired device. |
| X | Forget selected paired device (X again confirms, B cancels). |
| B | Return to Settings (stops any active scan). |

### In Performance & fan

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through rows. |
| D-pad Left / Right | Change value immediately. |
| A | Step to the next choice. |
| B | Return to Settings. |

### In a port's Performance & fan

Opened via START on any PortMaster card ([Performance & fan](performance.md#portmaster-ports)):

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through rows. |
| D-pad Left / Right | Set Performance or Fan (applies next launch). |
| A | Step choice, or apply **Use Battery for this port** / **Use the defaults**. |
| B | Return to the game card. |

### In Battery

| Button | What it does |
|---|---|
| L1 / R1 | Zoom graph window (3, 6, 12, 24 or 48 hours). |
| X | Only with the RK817 power chip (R36S, RK3326, RK3566): asks whether to [reset the battery reading](settings-system.md#battery). There A resets it and switches off, B keeps everything. |
| B | Return to Settings. |

### In the manual

| Button | What it does |
|---|---|
| D-pad Up / Down, or either stick | Scroll (hold to keep scrolling). |
| D-pad Left / Right | Page up / down. |
| L1 / R1 | Previous / next page. |
| B | Return to Settings → Help & tools (or back to first-start setup if opened via SELECT). |

## During setup and in setup pages

| Screen | Buttons |
|---|---|
| Every first-start stage | Up / Down pick rows; Left / Right change values; A continues; B or L1 steps back; START skips setup; L2 switches Text size (Normal / Large); SELECT opens the [manual](settings-system.md#manual). *(Inside keyboards/lists, B, L1 and START belong to them.)* |
| Your language | Up / Down pick Language, Text size or For a child; Left / Right change live ([Language](language.md)); A starts; Y jumps to Kids mode. |
| Wi-Fi (first start) | Up / Down browse networks, Other network…, Wi-Fi country, Time zone, Scan again and Continue; A confirms; X rescans; B goes back. |
| Time zone (first start) | Up / Down pick Looks right (Keep UTC) or Choose another…; A confirms; X chooses another; B goes back. |
| Your games | Up / Down pick Continue, Add more… / Add games… / I'll add games later, and Box art (toggle with A or Left/Right); A on Real box pictures opens its page; B goes back. |
| Real box pictures (first start, New in this version) | Up / Down pick a kind; A ticks or unticks it; START turns ScreenScraper on with the kinds ticked; B (Not now) leaves it off. |
| How your games stand | Up / Down pick layouts, Style, Theme and Appearance. Left / Right cycle. A continues to the cozy settings. X picks Easy + Quick and resumes the last game on power-up (Linux). B goes back. |
| Choose a look (Settings) | Up / Down pick layouts, Appearance, Motion and Game start animation; Left / Right cycle; A saves; B cancels. |
| How you like to play (Settings) | Up / Down pick The shelf, Easy, Enthusiast or Choose for yourself; A applies; B goes back. |
| Feature cards (Choose for yourself, New in this version) | Up / Down pick On, Off or Later; A applies and advances; L1/R1 or Left/Right flip cards; B steps back or closes; START skips the rest. |
| Tour (Settings → Help & tools → Tour) | A advances (closes on last card); L1/R1 or Left/Right browse; B closes. On Big text, Up/Down choose and A applies Large text + Reduced motion. |
| Wi-Fi | Up / Down browse; A connects or opens Connect/Forget; X rescans; Y forgets saved network; B goes back. |
| On-screen keyboard | D-pad moves; A types; B backspaces (exits if empty); L1 clears all; X Shift; Y symbols; START submits. |
| Box art & downloads | Up / Down pick; A starts download or opens PortMaster; on Pictures, A or Left/Right cycles Box art / Box art and screenshots / Off. |
| PortMaster games | Up / Down move; L1/R1 page; Left/Right switch Ready to play / Bring your own game files; A installs or removes; X shows file copy steps; B goes back. |
| PortMaster on TrimUI, first use | A starts the optional runtime download (with progress/retry); B returns while download runs. MENU opens pause menu in a port. |
| Copy your game files | Up / Down scroll; X toggles File sharing (if your card has it); A or B goes back. |
| Add your games | D-pad navigates grid (L1/R1 jump 3 rows); A on **All systems** toggles full list; X toggles File sharing (if your card has it); Y opens From your phone. |
| Remote access (SSH) | A toggles SSH on/off; B goes back. |

## Touch screen

Touch works right alongside physical controls and mirrors button actions without hiding anything behind touch-only
gestures.

On the shelf, lists, Settings, search and Recent games:

| Touch | What it does |
|---|---|
| Tap a row (or card) | Highlight it; tap again to open or launch. |
| Swipe up / down | Scroll row-by-row (or smoothly inside the manual). |
| Swipe left / right | Step cards in Recent games, or browse along a Cabinet shelf (up/down changes shelves). |
| Tap a bottom button hint (A, B, X, Y, SELECT, START, HOME) | Acts just like pressing that button. On a hint for a pair of keys ("< >", "L1/R1"), the left half presses the first key and the rest the second. |
| Tap a keyboard key | Types that letter. |
| Tap a Curator row on a game card (Similar games, Versions, Stickers) | Select, then tap again to open. |

During gameplay, touch routes straight to the game:

- **Nintendo DS:** tap the bottom screen with your finger like a stylus (adapts to stacked or side-by-side layouts; the
  top screen and borders ignore touch). Right stick + R2 still work anytime.
- All other systems ignore touch input.

Quick settings and the power menu support touch even over a paused game (tap rows, arrows and hints). The pause menu and
first-start wizard are button-only for now. Touching keeps the screen awake, though only a physical button wakes a dark
or sleeping screen.

If touch stops responding (for example after a driver restart), pocket-ui automatically rediscovers and reconnects it.
Touches are intentionally ignored during games/apps, while the screen is dark/asleep, on the pause menu/first-start
wizard and over TV out (`touch:` lines in `/var/log/pocket-ui.log` show why, included in Report a problem).

## Power and volume

| Button | What it does |
|---|---|
| Power, short press | Puts your Pocket to sleep (saves running game first; press Power again to wake). Or switches to **Screen off** (audio keeps playing) if configured that way. |
| Power, held (~1 second) | Opens the **power menu** (won't accidentally sleep on release), or triggers **Sleep** if configured. Also reachable via [Quick settings](quick-settings.md#quick-settings) → **Power…**. |
| Power, held (many seconds) | Hardware forced reboot without saving (last resort if completely frozen). |
| Vol+ / Vol- | Volume (H700 speaker has capped max and physical mute at 0). Hold START + Vol for brightness; SELECT + Vol for colour warmth. |

Sleep triggers on button release so short presses stay distinct from long holds, and the wake press never leaks into a
game or menu. Customise Power button actions under Settings → System → **Sleep & power**
([Sleep & power settings](quick-settings.md#sleep--power-settings)).

### Volume and brightness keys

Available everywhere (shelf, Quick settings and gameplay), with a slim top bar showing the live level:

| Keys | What it does |
|---|---|
| Vol+ / Vol- | Volume |
| START + Vol+ / Vol- | Brightness in 5% steps, continuing below 5% into three [Extra dim](quick-settings.md#extra-dim) levels |
| HOME + Vol+ / Vol- | Brightness via ROCKNIX with pocket-ui's indicator bar and [Extra dim](quick-settings.md#extra-dim) steps |
| SELECT + Vol+ / Vol- | Screen colour warmth: Vol+ warmer, Vol- cooler (**Cooler 1…10**, **Neutral**, **Warmer 1…10**; synced with Settings → System → Advanced → **Screen colour**, where A resets to Neutral) |

RetroArch and standalone emulators apply these changes without drawing pocket-ui's bar; colour warmth and Extra dim
reach RetroArch, PS2, GameCube and PortMaster only where the display supports system-wide gamma. On the TrimUI Brick,
pressing volume keys while the hardware mute slider is engaged displays **Muted** and restores your exact previous volume
when you flip the slider back.

### The power menu

Shows the battery charge in percent at top right ("Charging" under it on the charger; the time left is on Settings →
System → [Battery](settings-system.md#battery)) with a description under each row:

| Entry | What it does |
|---|---|
| Sleep | Saves your running game and suspends (same as default short press). |
| Restart | Saves your running game, reboots and resumes right back in it. |
| Power off | Saves your running game and shuts down cleanly. If the game hasn't closed after about 25 seconds (longer while it is still saving), the handheld stays on with the game: save it, then switch off again. |
| Restart pocket-ui | Saves and closes the game, then restarts pocket-ui in a few seconds without rebooting the OS, handy if a menu ever looks stuck. It also reads your game folders afresh, so games you just copied to the card show up. |
| Restart to boot menu | Reboots into the bootloader to switch back to Android (**Switch boot mode** → Android → **Start**). Where unavailable, explains the manual combo (Power off, then hold Vol Down + Power). |

| Button | What it does |
|---|---|
| D-pad Up / Down | Move. |
| A | Confirm. |
| B | Close the power menu and resume gameplay. |
| Power, short press | Next entry. Handy if the D-pad or buttons ever stop responding. |
| Power, held (~1 second) | The selected line changes to **Let go to confirm**; let go and the entry runs. |

Mid-game, the power menu pauses your game cleanly behind it and restores play if you cancel or wake from Sleep.

### Test buttons

**Settings → Controls → Test buttons** lights up every button, trigger and stick on connected controllers and prints
what each press does in menus and games (stickless handhelds like TrimUI Brick and RG35XX Plus draw without sticks).
Hold HOME for 2 seconds (or B + START together) to exit. See [Test buttons](settings-sound.md#test-buttons).

### Controller setup

Open **Settings → Controls → Controller setup**, or **Pause → Options → Controls → Controller setup** during any
pocket-core game. Pick a controller at the top (A or Left/Right; identical models show an ID suffix plus remembered
player number), highlight an action, press A, then press the desired button or analogue L2/R2 trigger on that pad.

Pressing an already-bound button **swaps** both actions automatically with a confirmation note. Pressing HOME, pressing
built-in controls while remapping an external pad, or waiting 8 seconds cancels safely without changing anything, and
inputs from other controllers are ignored. Press B to exit, or use **Reset controller layout** for the selected pad
only.

On the TrimUI Brick, F1 and F2 are reserved global shortcuts. Pressing them during capture cancels with a reminder to
configure them under Settings → Controls → **Lights & buttons**.

If the active controller disconnects during capture, remapping cancels cleanly without altering your layout, and
replaced input readers release held buttons so nothing ever sticks.

Custom maps follow each controller's ID across reconnects and player changes, applying underneath your Nintendo/Xbox
menu layout and per-game Controls across shelves, menus, pocket-core games and ROCKNIX's SDL Dolphin and ARMSX2.
RetroArch, Azahar (3DS), PortMaster and other standalone players keep their own mappings.

Analogue triggers register at 55% pull and release below 40% to prevent chatter (unchanged analogue triggers keep full
travel in standalone games; digital triggers behave as standard buttons). HOME, power and volume always remain active.

### Auto-Dock controller order

When **Settings → Screen & sound → TV dock mode** is active and you plug your handheld into a TV or external monitor, a
connected wireless (Bluetooth) or USB controller is automatically promoted to **Player 1** so you can play from the couch
without swapping slots by hand. Your handheld's built-in controls stay ready as a fallback, and unplugging restores your
previous handheld controller order cleanly.

