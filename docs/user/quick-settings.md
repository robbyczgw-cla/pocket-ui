# Quick settings, sleep and power

## Quick settings

Tap **HOME** on the shelf (or press **START** inside the pause menu, not in Android's player) to slide open Quick settings while your game stays
paused behind it. Brightness and Volume stay synced with Settings → Screen & sound (pocket-ui for Android has these two,
plus **All apps** on the shelf). Rows, top to bottom:

| Row | Left/Right and A |
|---|---|
| **Brightness** | Adjust with Left/Right. Going below 5% drops into **Extra dim 1**, **2** and **3** for late-night play ([Extra dim](#extra-dim)). On the RG556's Linux card (pre-alpha, at your own risk) it appears when the system has a backlight driver |
| **Volume** | Adjust with Left/Right. Muted audio reads "5%, muted". The label beside it shows your active output: Speaker, Headphones, Bluetooth (with device name), USB audio or HDMI ([Where the sound goes](#where-the-sound-goes)) |
| **Night light** | Left/Right or A: **Off**, **On** or **Scheduled** (shows your hours, e.g. `21:00-07:00`). Adjust schedule hours and warmth strength under Settings → Screen & sound → [Night light](night-light.md) |
| **Wi-Fi** | Press A to toggle Wi-Fi based on the radio's real live state (matching Settings → Connections → Wi-Fi). If Wi-Fi was enabled in your settings but blocked at boot, pocket-ui turns it back on once automatically; Wi-Fi you turned off stays off. If toggling fails, it warns "Couldn't turn Wi-Fi on. Try again." Turning Wi-Fi off ends any active remote session |
| **Bluetooth** | Press A to switch Bluetooth on or off (takes a few seconds). To pair pads or headphones, see [Bluetooth](bluetooth.md) |
| **Performance** | Left/Right (or A to step): Battery, Auto, Max; sets default game CPU speed |
| **Fan** | Left/Right (or A to step): Very quiet, Quiet, Auto, Cool; controls menu fan on the shelf, or game fan mid-game |
| **RomM games** | Only while [RomM](romm.md) is paired, on the shelf: Left/Right or A switches **All** and **Downloaded**, the same setting as Settings → Games → RomM → **Show games**. The shelf updates right away |
| **Download this shelf** | Only while [RomM](romm.md) is paired, on a console shelf or Favourites with games not yet downloaded (or while a download runs): press A to see the game count, total size and free space, download every missing game sequentially in the background, or stop an active download |
| **Power…** | Press A for the power menu: Sleep, Restart, Power off, Restart pocket-ui (plus Restart to boot menu where supported) |
| **Back to EmulationStation** | pocket-ui beta for dArkOS only: press A to return straight to dArkOS's own menu without a confirmation prompt. Shown on the shelf only; mid-game, the power menu offers it after saving and closing your game |
| **All apps** | pocket-ui for Android only, on the shelf: press A for every app on your device. **A** opens one, **Y** puts it on the **Ports & apps** shelf or takes it off, **X** searches by name, **L1**/**R1** jump by letter. The apps you opened last stand first |

The top-right corner shows the clock, Wi-Fi icon and battery percentage, just like Home. Press B or HOME to close (from
the pause menu, it returns to the pause menu; tapping HOME mid-game always opens the pause menu, never Quick settings).
On touchscreens, tap a row to select, tap again for A, and tap the arrows beside values for Left/Right.

### Extra dim

Even 5% backlight can feel harsh in a pitch-black room. Drop Brightness below 5% to step through three darker software
dimming levels: **Extra dim 1**, **2** and **3**. It works across your shelf, menus and games while keeping text crisp
and readable, and survives reboots. Turning Brightness back up clears Extra dim first before raising the backlight. On
Android, use Android's built-in Extra dim under Accessibility instead.

![Quick settings with Brightness turned down past 5%: "Extra dim 2" and an empty bar](pictures/extra-dim.webp)

### Where the sound goes

On Anbernic H700 handhelds running ROCKNIX, releasing a volume key during a game shows the new percentage briefly.
The speaker reaches ROCKNIX's speaker level at 100%, and games stay silent at 0%, including N64.

The small label next to the Volume bar reports where audio is actually going **right now**, checked in the background
when you open Quick settings and refreshed every few seconds (briefly showing "…", or "Output unknown" if the OS doesn't
report it):

- **Speaker:** built-in speakers.
- **Headphones:** wired 3.5 mm jack.
- **Bluetooth: name:** connected Bluetooth headphones or speaker (long names shorten; full names show on the
  [Bluetooth](bluetooth.md) page, or plain "Bluetooth" if unreadable).
- **USB audio** / **HDMI:** external USB DAC/headset or HDMI display.

This indicator is read-only; pocket-ui doesn't force output switching. **Plugged in wired headphones and it still says
Speaker?** The OS didn't switch audio routes (ROCKNIX's 20241120 Retroid release notes flagged "no headphone switching"
as a kernel issue, which may still happen depending on your build). Try unplugging and re-plugging the jack, or putting
your Pocket to sleep and waking it. If it says Headphones with no sound, check the shared Volume slider above.

**Performance and Fan** mirror Settings → System → Advanced → [Performance & fan](performance.md) and save immediately:

- **Performance** controls **Games: performance** (default for all games without an override): Battery runs around half
  speed for longer runtime, Auto lets the OS decide (full speed for PS2, GameCube and 3DS), and Max locks top clocks.
  The small sub-label reads "for games" on the shelf, or highlights a game's own override in orange mid-game.
- **Fan** adjusts **Fan outside games** on the shelf ("in menus") and **Games: fan** mid-game. Auto always uses the
  system's own cooling profile.
- Over a paused game, changes apply immediately: CPU clocks for pocket-core, PS2, GameCube, Wii and 3DS, and fan speed
  for every game when [Smooth fan](performance.md#smooth-fan) is On. PortMaster ports pick up new Performance on their
  next launch; RetroArch games keep OS speed ("this game: the system's").
- If a game, console or port has its own override, Quick settings shows it beside the value ("this game: Max") and
  explains that changing it here only adjusts the default for other games.
- Fanless handhelds hide the Fan row; devices where CPU speed isn't controllable show "Not available here".

## Sleep and power

> **Status:** deep sleep wake-up was timed on a Mini V2: screen and game come back in well under a second. Standby drain
> measures ~5%/hour on a Mini V2 (over 5.5 hours). Anbernic H700 handhelds (such as the RG35XX SP) now use a lighter sleep
> mode (`s2idle`) where available to help prevent black screens on wake, which may use more battery while asleep; turn on
> **Switch off after sleeping** below for longer breaks. **Power off**, **Restart**, **Restart
> pocket-ui**, **Switch off after sleeping** and Power set to **Screen off** haven't been checked on a handheld yet,
> so save in-game before you put your handheld away.

Sleep works in two stages, both configurable under Settings → System → **Sleep & power**
([below](#sleep--power-settings); details in [SLEEP.md](../SLEEP.md)):

- **Light sleep (screen off):** kicks in after 2 minutes idle by default: the screen turns dark and your game pauses. Any
  button (except volume keys) wakes it right back up. On the R36S, RetroArch gets two minutes to load before the idle
  timer starts. The shelf and pause menu use the same timer as usual.
- **Deep sleep:** starts 2 minutes into light sleep, or immediately on a short Power press or via **Power… → Sleep**.
  pocket-ui saves your game first, then suspends the hardware. Press Power to wake, and the game appears immediately with
  sound following a beat later. Menus ignore presses for ~0.5 s after wake to prevent pocket triggers, while running
  games accept input instantly.
- **Power off** (power menu) saves and cleanly closes your running game first, then automatically reopens it next time
  you power on. It switches off only once the game's save is confirmed on the SD card. If the save couldn't be written
  (a full or read-only card) or the game hasn't closed after about 25 seconds (longer while it is still writing its save),
  the handheld stays on, the game stays paused and the pause menu asks "Couldn't save. Switch off?":
  **Keep playing** goes back to the game with nothing lost, **Switch off anyway** switches off without that save (so does
  choosing Switch off again from the power menu). If the
  game closed without a confirmed save, the shelf says so and the next power off goes on. Restart and Restart pocket-ui
  do the same. An empty battery or **Switch off after sleeping** still switches off.
- **Switch off after sleeping:** off by default so your Pocket stays in standby like other handhelds. Because deep sleep
  still sips a few percent per hour, a full battery can drain after a day or two in a bag. Turn on a timer (15 min, 30 min,
  1 h, 3 h or 8 h) under Settings → System → **Sleep & power** and your Pocket will save your game and shut down cleanly in the dark
  once that time elapses (3 hours uses ~14% battery). Next power-on resumes your game straight away regardless of **On
  start** and shows "Switched off after 3 h asleep to save the battery." It never shuts off while charging, waking it
  works normally (also opening the lid of a clamshell handheld, even after the time is up), and if a game can't save a Continue state (such as RetroArch) or saving fails, it stays safely asleep
  instead. When **Off**, no wake alarm is ever scheduled.
- **Low battery:** at 5% on battery (10% on the RG Rotate, pre-alpha, at your own risk), a brief alert appears on the shelf and in pocket-core
  games. At 2% (5% on the RG Rotate), your Pocket saves the running game and powers off cleanly, even from light sleep,
  so progress is never lost to a dead battery. Switched on with an empty battery, it says "Battery empty" and asks for
  the charger, then saves and switches off about a minute later. Skipped while charging, also when you plug in the
  charger just before it would switch off. While the battery still reads 3.70 V or higher (3.30 V on an R36S), it
  never switches off; a low reading still brings the note, except a reading of 0%, which the battery gauge sometimes
  shows by mistake.
- If an OS sleep block prevents suspend, the screen stays dark (press any button to wake); pressing Power still suspends
  manually.
- If suspend fails, the screen stays dark and retries after 4, 8, 16, then every 30 minutes.

RetroArch games stay paused in RAM during sleep rather than saving a state beforehand.

On the experimental Pocket 6 and Nova (where ROCKNIX sleep isn't available), a short Power press turns the screen off
while your game can keep running; any button wakes it. Sleep & power offers an optional **Switch off after** timer (Off
by default) while dark on battery.

If a reboot ever comes up dark with lost brightness settings, pocket-ui restores a dim visible level so you can readjust
in Quick settings.

**Charging while switched off (RG556, pre-alpha, at your own risk).** Switch the RG556 off with the charger plugged in and, after about a minute, it
shows a calm charging screen: the battery and its percentage, with Wi-Fi off and no games running. The screen goes
dark after 10 seconds; press Power to see it again. Hold Power for 2 seconds to start pocket-ui as usual. Unplug the
charger and it switches off again.

### Sleep & power settings

Open Settings → System → **Sleep & power**. Pick rows with Up/Down, adjust with Left/Right (or A to step); changes apply
immediately and the footer explains each option. The bottom two rows sit under **Power button**. On smaller screens or
with Large text, the list scrolls cleanly above the description and hint bar.

| Row | Choices (default in bold) |
|---|---|
| **Screen off after** | Never, 30 s, 1 min, **2 min**, 5 min idle before light sleep (screen dark, game paused). Never keeps the screen on until you press Power |
| **Sleep after** | Never, 1 min, **2 min**, 5 min, 15 min in light sleep before deep sleep (saves first; stays in light sleep if the OS blocks suspend). Never stays awake with the screen dark (drains battery, still auto-saves and shuts down at 2%, 5% on the RG Rotate) |
| **Switch off after sleeping** | **Off**, 15 min, 30 min, 1 h, 3 h, 8 h asleep on battery before auto-saving and powering off cleanly (details above) |
| **Short press** | **Sleep**, Screen off: action for a brief Power button press |
| **Hold** | **Power menu**, Sleep: action for holding Power (~1 second) |

- **Short press: Screen off:** turns off the screen while audio keeps playing, handy for listening to a game soundtrack.
  Any non-volume button wakes the screen. In pocket-core, rendering pauses and buttons are ignored while dark (including
  the wake press) so pocket bumps can't mess up your game. RetroArch and standalone emulators keep running and receiving
  inputs, so wake them with Power. Games kept running this way won't auto-sleep (still auto-saving at 2% battery, 5% on the RG Rotate). On
  the shelf or pause menu, Screen off behaves just like normal light sleep and counts toward Sleep after.
- **Hold: Sleep:** holding Power puts your Pocket to sleep on release; the power menu remains available via Quick
  settings → **Power…**.
- **Inside the power menu** the Power button works the menu, whatever these two rows say: a short press moves to the
  next entry, hold it (~1 second) and let go to run the selected one. That way you can always Restart, even if the
  D-pad stops responding.
- **Retroid Pocket Flip 2** (experimental): closing the lid triggers your Short press action (Sleep or Screen off);
  opening it wakes the screen.
- **Anbernic RG Rotate** (pre-alpha, at your own risk): an extra row, **Swivel closed** (**Sleep**, Rotate picture), sits above the
  Power button rows. Sleep: about a second after you swivel the screen closed over the buttons, it goes dark and your
  game pauses (pocket-ui saves your spot in the background); swivel it open and the screen comes back with the game
  where it was. While closed, only Power or opening wakes it. It waits while a game starts or quits, an update or
  install runs, or the first-start setup is open. Rotate picture: the swivel only turns the picture, as before.
- Older sleep settings migrated from Settings → System → Battery carry over (an old 3-minute setting displays as 3 min
  under Screen off after until changed).
