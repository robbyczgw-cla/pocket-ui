# Quick settings, sleep and power

## Quick settings

Tap **MENU** on the shelf, or press **START** in a game's pause menu (the game stays paused and visible behind the panel). Rows, top
to bottom:

| Row | Left/Right and A |
|---|---|
| **Brightness** | Left/Right change it. Below 5% it goes on to **Extra dim 1**, **2** and **3** for playing in the dark ([Extra dim](#extra-dim)) |
| **Volume** | Left/Right change it. Muted sound says so: "5%, muted". The small text beside it says where the sound goes: Speaker, or Bluetooth and the headphones' name ([Where the sound goes](#where-the-sound-goes)) |
| **Night light**, on the Brick’s own card | Left/Right or A: Off, On or Scheduled (warmer colours in the evening; schedule and strength in Settings → Screen & sound → Night light) |
| **Wi-Fi**, on the Brick’s own card | A switches it on or off. The row says **Off** when the radio is off, and the same on Settings → Connections → Wi-Fi |
| **Performance** | Left/Right: Battery, Auto, Max; A goes on to the next. What games run with ([Performance](performance.md)) |

The time, the Wi-Fi symbol and the battery level are at the top right, as on Home. B or MENU closes the panel; opened from the pause
menu, it goes back to the pause menu. In a game, a MENU tap opens the pause menu, not this panel.

### Extra dim

The lowest backlight can still be too bright in a dark room. Turn Brightness down past 5% and the picture itself gets
darker in three more steps: **Extra dim 1**, **2** and **3**. It works on the shelf, in the menus and in games, and
text stays readable on the darkest step. Turning Brightness up takes the extra dim steps away first, then the backlight
goes up again. Your choice is kept after a restart.

### Where the sound goes

The small text beside the Volume bar is where the sound plays right now: **Speaker**, or **Bluetooth: name** for Bluetooth
headphones or a speaker ([Bluetooth](bluetooth.md)). By default, the side FN switch mutes the sound (Settings → Controls →
**Lights & buttons** → FN switch, where you can also assign Fast-forward, Night light, LEDs off, or Nothing). Wired headphones in the jack are not followed by the row.

The lower half of the volume range has gentler steps and is easier to hear. Levels from 50% upward and
the maximum stay the same; zero is silent. After an update the displayed percentage may be lower to
keep the previous level. A very quiet old level below the new range starts muted; press Volume up
to choose the new lowest step. The mute slider remembers the level and ignores volume keys while muted.

## Lights and F1/F2

Settings → Controls → **Lights & buttons**. Choose **F1 button** or **F2 button** with Up/Down;
Left/Right changes its action and saves it immediately. Choices are Quick save, Quick load, Fast-forward, Rewind,
Switch Look, Screenshot, LEDs on/off, Night light, Brightness, Recent games, Pause menu, Favourites, Search, Quick settings,
Settings and Nothing. They are shortcuts for all games (with shelf and anywhere actions working outside games too); the game-button
setup is separate. Without a choice, F1 stays Quick save and F2 stays Quick load. A new game uses the saved choice.

Lights are Off by default. **Colour** sets one uniform colour and brightness across every light, while **Custom** adds a
**Custom LEDs** row to tune each light's colour, effect and brightness on its own. Colour and Custom lights go out while
the screen is dark and return with the same colour and brightness when it wakes. A deliberately chosen Battery &
charging indication, including one under Custom LEDs, can stay on.

On the TrimUI Brick Pro (experimental), **Lights** sets all its lights together (stick rings, shoulders, top bar, F1 and
F2 keys): Off, Colour with **Colour** and **Brightness**, or Battery & charging. It has no **Custom LEDs** row and no FN
switch. The TrimUI Smart Pro (experimental) has no **Lights & buttons** page: its lights stay off.

## Sleep and power

A short press of the power key either turns the screen off or puts the Brick to sleep, as **Short press** under Sleep & power
says (below). **Sleep** is the default: the game is saved first and the Brick really sleeps, Wi-Fi and Bluetooth go off, the
power key wakes it, and the game waits in its pause menu (Continue plays on). Wi-Fi and Bluetooth come back by themselves a few
seconds later; headphones that were connected are asked to connect again. **Screen off** only darkens the screen, the game waits
behind it and the power key turns it back on; it still uses battery until **Sleep after** puts the Brick to sleep. For a longer
break, use **Switch off after** below or **Power off**; powering off saves the game so it can continue on the next start.
If standby fails after you press the power key, the screen comes back on with a message. A running game returns to its pause menu.

**Left alone**, the Brick turns its screen off after 2 minutes and pauses the game. After 2 more minutes on battery it saves the
game and goes to sleep, just as with the power key. It stays awake with the screen off while it is on the charger, while
something downloads or installs, and while your browser is sending files to it. Change both times below.

If a restart finds the screen dark and its previous brightness was lost, it brings back a dim picture;
choose your brightness again in Quick settings.

- **Power key, short press:** Screen off or Sleep (above). In a game on pocket-ui's own host nothing is drawn and the buttons don't
  reach the game while it is dark; the press that turns the screen on doesn't either.
- **Held a moment:** the power menu: Screen off (or Sleep, as Short press says), Restart, Power off, Restart pocket-ui. Power off saves and closes the running game
  first; the next start opens it again. If the game hasn't closed after about 25 seconds (longer while it is still writing
  its save), the Brick stays on and the game keeps running: save it, then switch off again. An empty battery, too much heat
  or **Switch off after** still switches off.
- **Inside the power menu:** a short press on Power moves to the next entry; hold it a moment and let go to run the
  selected one, even if the buttons stop responding.
- **Held 6 seconds:** the Brick switches off, after the running game has written its save.
- **Low battery.** At 5% a note says so; at 2% the Brick saves the running game and switches itself off, so the game is not lost
  when the battery runs out. Switched on with an empty battery, it says "Battery empty" and asks for the charger first.
  On the charger, none of this happens, also when you plug it in just before the switch-off. While the battery still
  reads 3.70 V or higher, it never switches off; a reading of 2% or less still brings the note, except a reading of 0%,
  which the battery gauge sometimes shows by mistake.

### Sleep & power settings

Settings → System → **Sleep & power**. Up/Down choose a row, Left/Right change it, A goes on to its next choice; the line under the
rows says what the selected choice does. On the Brick the page has Screen off after, Sleep after, Switch off after
sleeping (counted from the moment the screen goes off, on battery) and Short press (Screen off or Sleep).

| Row | Choices (default in bold) |
|---|---|
| **Screen off after** | Never, 30 s, 1 min, **2 min**, 5 min without a button press before the screen goes dark. In a game the game pauses. Never: the screen stays on until you press the power key |
| **Sleep after** | Never, 1 min, **2 min**, 5 min, 15 min with the screen off, on battery, before the Brick saves the game and sleeps. The power key wakes it. Never: it stays awake with the screen off and uses more battery. If you had set Short press to Screen off in an earlier version, this starts on Never |
| **Switch off after sleeping** | **Off**, 15 min, 30 min, 1 h, 3 h, 8 h with the screen off or asleep on battery before the Brick saves the game and switches off |
| **Short press** | On the Brick: **Sleep** (the game is saved, the Brick sleeps; the power key wakes it into the pause menu), Screen off (the screen goes dark, the game waits) |
| **Hold** | **Power menu**, Sleep: not on the Brick, where holding the power key always opens the power menu |
