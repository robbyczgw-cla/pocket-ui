# Controls

**A is the right face button, B the bottom one.** pocket-ui uses A to confirm and B to go back. The hints at the bottom of each screen
show the buttons that screen uses.

By default on the Brick, **F1 saves to the current slot** and **F2 loads that slot** while a game runs on
pocket-ui's own host. MENU opens the pause menu. Settings → Controls → Lights & buttons
lets you choose a global shortcut for each F key: Quick save, Quick load, Fast-forward, Rewind, Switch Look,
Screenshot, LEDs on/off, Night light, Brightness, Recent games, Pause menu, Favourites, Search, Quick settings, Settings, or Nothing.
**Brightness** makes the screen brighter with each press and starts again at the lowest level after the brightest.
**Settings** opens Settings from the shelf.
They cannot be assigned to game buttons in Options → Controls or Controller setup,
including in mGBA. Choosing Nothing disables the shortcut; it does not turn the F key into a game button.
The game's Shortcuts switches and Kids mode still apply. A changed in-game shortcut choice takes effect
the next time you start a game.

Settings → Controls → Lights & buttons → **FN switch** chooses what the side switch temporarily overrides while it is down:
**Mute** (default), **Fast-forward** (in games), **Night light**, **LEDs off**, or **Nothing**.
Flipping the switch back up restores your saved volume, shortcuts, night light schedule, or light colours without changing your settings.
When **Lights** is set to **Cover & console** (ambient LEDs matching the selected game's cover colour) or **Desk charge
light** is set to **Candlelight**, flipping the **FN switch** down on **LEDs off** immediately turns every LED off until
you flip it back up.

**Used to an Xbox controller?** Settings → Controls → Buttons → [**Button layout**](settings-sound.md#button-layout) set to **Xbox**
puts A at the bottom and B on the right in every menu of pocket-ui; games keep their own ([Button layout](#button-layout)).

## On the shelf

| Button | What it does |
|---|---|
| D-pad Up / Down | Move through the list. Hold to keep moving. The list stops at its ends. |
| D-pad Left / Right | The same as Up / Down. |
| L1 / R1 | Jump five entries up / down. |
| L2 / R2 | Jump to the previous / next first letter (on Home: to the first system, then letter by letter through the systems). The letter shows large for a moment. Hold to keep jumping. Like Up and Down, this stops at the ends of the list: R2 in the last letter goes to the last entry. |
| Up on Continue | **Search**, the row above it: A opens the [search](playing.md#finding-a-game). |
| A | Play the selected game, or open the selected system, Favourites, Search, Curator, a smart shelf or a label. |
| B | From a system's game list, Favourites or a Curator list, back to where you opened it. |
| Y | Star the selected game, or unstar it. Starred games are listed under Favourites on Home. On a smart shelf or label: pin it to Home, or take it off. |
| X | Open the selected game's [card](library.md): facts, play status, your note, related games you own. On a system: its [console page](console-pages.md) (START there: [Runs on](options.md#runs-on), the console's emulator; every console's is also in Settings › Playing › [Emulators](settings-playing.md#emulators)); on a console page: its [Credits & links](console-pages.md#credits--links). On a smart shelf or label: its options (rename, delete …). |
| SELECT (press and release) | Open [search](playing.md#finding-a-game) with the keyboard, in every layout. It comes back with what you typed last time: type a letter to start over, or press B to clear it. |
| SELECT (hold) | Open [Recent games](playing.md#recent-games) (Easy has none: holding opens search too). |
| START (press and release) | Open [Settings](controls-settings.md#in-settings), from Home and from a system's game list or Favourites alike. Settings is a button, not an entry of the list. It opens on the rows of its first category, L1/R1 (or Up to the symbols at the top, then Left/Right) go to the others; B comes back to the list you came from. START held together with SELECT or a volume key is a combo, not this. |
| SELECT + START, held for 1 second | Asks what to do: **Cancel**, **Restart pocket-ui** or **Report a problem**. Escape on a keyboard does the same. |

In the **Cabinet** look, Left / Right move along a shelf and Up / Down go to the shelf above or below
(to the case standing nearest). L1 / R1 jump to the previous / next first letter, and so do L2 / R2. Up on the
top shelf opens the [search](playing.md#finding-a-game) (the shelf count there says so: **Search** after its arrow up, for example **Search 1 / 6**). B does nothing there. Only the shelves that fit below the preview
are shown: the position beside the game details (for example **2 / 6**) counts all shelves, Continue, Favourites and Curator
included, and arrows show when another shelf is above or below.
The one exception is a Curator list opened from the Curator shelf or the Lens: B goes back there.



## In the search

| Button | What it does |
|---|---|
| D-pad | Move on the keyboard. Up and Down land on the key right above or below, even where the rows are shorter or have wide keys. |
| A | Type the key. **Results** on the keyboard goes to the list, as START does. |
| B | Delete the last letter. With nothing typed, close the search. |
| START | Go to the list of games found (with nothing typed: the recent searches). |
| SELECT | Close the search at once, from the list too. What you typed is there the next time. |
| R2 | With [RomM](romm.md) set to **Show games: Downloaded**: also search the RomM games that aren't on this Pocket (**All RomM**), and press again for your downloaded games only. Works in the list too. |

In the list:

| Button | What it does |
|---|---|
| D-pad Up / Down, L1 / R1 | Move, one or five at a time. |
| A | Play the game. On a recent search: search it again. |
| Y | Star the game, or unstar it. |
| X | Open the game's [card](library.md); B there comes back to the search. |
| B or START | Back to the keyboard. What you typed stays. |
| SELECT | Close the search. |

## In the Lens

Open [Lens](curator.md#lens) from **Find a game · Lens** on Home, or from Curator where Home has a Curator row. Filters
are on the left and their values on the right.

| Button | What it does |
|---|---|
| D-pad Up / Down | Move in the column the selection is in. L1 / R1 move six rows. |
| D-pad Right, or A on a filter | Into its values. D-pad Left: back to the filters. |
| A on a value | Pick that value, or let it go again. |
| X on a value | Exclude: leave out every game with that value, or let them back in. |
| Y | Tap: clear everything picked or excluded in the selected filter. Hold for half a second: clear every filter. |
| START | Show the games. B in that list comes back to the Lens. |
| X on a filter | Save as a smart shelf (with the order). |
| SELECT | Open the **Order** list and pick how the games are sorted: Name, Last played first, Most played first, Best rated first, Oldest first, Shortest first ([Lens](curator.md#lens)). |
| B | Back. The Lens keeps its picks and order until pocket-ui restarts. |

On a game's card, Down moves onto the Curator rows (Similar games, Versions, Stickers) and A opens them. On the Similar games page
A plays and X opens the card; on the Versions page A plays and Y makes a version the preferred one. The card's
other buttons are in [Your library](library.md#opening-a-card); Y there also sets your [rating](library.md#my-rating) (Left /
Right on the My rating row). On a card opened by X on [Just Play](curator.md#just-play), D-pad Right picks another game.

## In History

[Curator](curator.md#play-history) → History, and the Year (or Month) in review.

| Button | History | Year in review |
|---|---|---|
| D-pad Up / Down | Move in the most played games | - |
| D-pad Left / Right | The week, month or year before or after | The card before or after |
| L1 / R1 | Period (week, month, year) | The year (or month) before or after |
| A | The selected game's card; B there comes back | The card's game, on cards about one game |
| Y | The review of this month or year | - |
| B | Back | Back (to History, when it was opened from there) |

## Button layout

Settings → Controls → Buttons → [**Button layout**](settings-sound.md#button-layout) chooses which face button plays A, B, X and Y:

| Layout | A (confirm) | B (back) | X | Y |
|---|---|---|---|---|
| **Nintendo** (the default) | right | bottom | top | left |
| **Xbox** | bottom | right | left | top |

It applies at once, everywhere in pocket-ui (the pause menu and quick settings included), on the handheld's buttons and
on a connected controller alike. The hints at the bottom of every
screen, the pills you can tap and this manual use the letters of the layout you chose.

What it does not change:

- **Games.** A game keeps the console's own layout; Options → Controls changes it per game, and the shortcuts with MENU
  use the printed buttons.
- If you lose your way after a switch, Left/Right on the Button layout row switches back.
- The D-pad, the shoulder buttons, START, SELECT and MENU.

## With a Bluetooth controller

A paired controller (Settings → Connections → [Bluetooth](bluetooth.md)) works in the menus as soon as it is connected,
without a restart. pocket-ui goes by where a button sits, not by what is printed on it: the **right** face button
confirms and the **bottom** one goes back, as on the handheld. On an Xbox controller that is B to confirm and A to go
back; on a PlayStation controller Circle and Cross. With [Button layout](settings-sound.md#button-layout) on **Xbox** it is
the other way round, on the handheld and on every controller: the bottom button confirms (an Xbox controller's A, a
PlayStation controller's Cross) and the right one goes back. D-pad, shoulder buttons, START and SELECT work as on
the handheld.

Several controllers can be connected at once, and any of them moves through the menus. They don't get in each other's
way: when one holds a direction to scroll, another one pressing and letting go of the same direction doesn't stop it,
and a controller that switches off or loses its connection lets go only of its own buttons. In games they are players,
see [Playing together](#playing-together).

## Playing together

Games on pocket-ui's own host take up to four players. The handheld's own buttons are Player 1, the first controller you
connect is Player 2, the next one Player 3, and so on. When a controller connects or goes away during a game, a short
message says so, for example "DualSense connected, Player 2". **Players** in the pause menu changes who is who, including
making a controller Player 1 (see [Players](pause-menu.md#players)).

- MENU (a controller's Home button), the shortcuts and the pause menu work on every controller. To quit with SELECT + START, hold both on one
  controller.
- Every player's buttons do what Options → Controls sets for the game.
- Rumble goes to each player's own controller; the handheld's own buttons have its own motor.

## In a game

**Button layout does not reach the game.** The buttons that go to the game, the shortcuts below and Options → Controls
use the handheld's buttons as printed (A on the right) whatever [Button layout](settings-sound.md#button-layout) says; only
pocket-ui's own screens, the pause menu and quick settings among them, follow it. To play a game with A and B swapped,
use Options → Controls for that game.

| Button | What it does |
|---|---|
| MENU, tapped | Pause the game and open the pause menu. |
| MENU + SELECT | Pause the game and open [Recent games](playing.md#recent-games). |
| MENU + A | Take a [screenshot](playing.md#screenshots) of the game. Not a tap: the pause menu does not open. |
| MENU + START | Quit the game in one step, once Options → Shortcuts → [Quick quit](options.md#shortcuts) is on (Off by default). It saves just like **Quit** in the pause menu, following [Continue where I quit](settings-playing.md#continue-where-i-quit). |
| MENU + another button | Not a tap. These are the shortcuts below. |
| SELECT + START, held for 1 second | Quit a game on pocket-ui's own host. It saves the moment first, whatever Settings → Playing → [Continue where I quit](settings-playing.md#continue-where-i-quit) says. |
| All other buttons | Go to the game. On pocket-ui's own host you can change what each one presses (Options → Controls). |

Shortcuts on pocket-ui's own host (each can be switched off in Options → Shortcuts):

| Buttons | What it does |
|---|---|
| MENU + R1 | Save to the selected slot. |
| MENU + L1 | Load the selected slot. |
| MENU + Left / Right | Previous / next save slot. |
| MENU + R2 | Fast-forward on / off. |
| Hold MENU + L2 | Rewind while held (only when Rewind is on under Speed & rumble). |
| MENU + Y | [Over the game](pause-menu.md#over-the-game): the next of Off, FPS, FPS + sensors and Pixel Path, until you quit. |
| MENU + A | [Screenshot](playing.md#screenshots): a picture of the game, saved to the SD card. "Screenshot saved" shows for a moment. Always the button printed A, whatever [Button layout](settings-sound.md#button-layout) says. |

MENU + A also works in PortMaster ports, where pocket-ui takes the picture of the screen; there it cannot be switched
off and nothing shows over the game (see [Screenshots](playing.md#screenshots)).

While MENU is held, the game gets no buttons. See [Options](options.md#shortcuts).

## In the pause menu

| Button | What it does |
|---|---|
| D-pad Up / Down | Move. The menu wraps: Up from Continue is Quit. |
| D-pad Left / Right | On Save or Load: choose the save slot. |
| A | Choose. On **Quit**: end the game, keeping the moment or not as Settings → Playing → [Continue where I quit](settings-playing.md#continue-where-i-quit) says. |
| B or MENU | Back to the game. In the quick settings opened from this menu: back to this menu. |
| START | Open the [quick settings](quick-settings.md) (brightness, volume, Wi-Fi, performance); B there comes back to this menu. |
| SELECT | Open Recent games; B there comes back to this menu. |

On the **Achievements** page, Up / Down move and L1 / R1 skip five; B goes back to the menu. On **Pixel Path**,
Up / Down move between the stages, A explains the selected one (A or B closes the explanation), Y shows Pixel Path
over the game or hides it, B goes back. On **Players**, Up / Down choose a player, A on a controller makes that
controller the player, B goes back.

## In Recent games

| Button | What it does |
|---|---|
| D-pad Left / Right | Previous / next game. Up / Down do the same. |
| L1 / R1 | First / last game. |
| A | Continue the selected game where a moment is waiting, else play it. In a game: back to it (the running game) or switch to another one. |
| Y | Star or unstar the selected game. |
| B, SELECT or MENU | Close the switcher. |

## In Options

In **Options** of the pause menu and its pages:

| Button | What it does |
|---|---|
| D-pad Up / Down | Move. The list wraps around at the ends. |
| D-pad Left / Right | Change the selected value. |
| L1 / R1 | On the Emulator page: skip five values in a long list. |
| A | Open a group, or step to the next value. |
| B | Back one level. |

The buttons in Settings and its pages, during setup and for power and volume are on the next page,
[Controls in Settings, setup and on the touch screen](controls-settings.md).
