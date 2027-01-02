# Theme and style

Settings → Look → **Style** and **Theme** let you switch between the clean Barlow look and the pixel-art Retro style,
then pick your colours or a full room. Both styles share the exact same sixteen themes, so switching Style always keeps
the theme you already picked. Both rows update live: move with Up/Down, press A or Left/Right to cycle choices, and
watch the screen change immediately. Your picks are saved with your look and restored by
[Reset settings](settings-system.md#backup--reset). To change how button prompts look (letters, Xbox colours or
PlayStation shapes), go to [Settings → Controls → Buttons](settings-sound.md#button-symbols).

## Style

If an older version saved the retired Rounded or Pixel style, pocket-ui switches cleanly to Barlow while keeping all your
other settings intact.

Choose the font and menu chrome:

- **Barlow** (default): clean, crisp and compact.
- **Retro**: turns every menu into a classic handheld UI. Sharp pixel text with LCD-style numbers, chunky pixel frames
  around menus, hints and pop-ups, a flat selection bar with a little cursor, colour pixel icons for Settings categories
  and pause rows, and classic blip sounds when [menu sounds](settings-sound.md) are on. Your shelf, box art and
  Continue work identically in every layout, and every colour theme and room works in Retro too (with a matching Retro
  selection bar).
- **Retro Pixelify**: the same Retro style using the rounder Pixelify font from before 0.3.2 (with LCD-style numbers),
  while standard Retro uses Departure Mono's square pixel letters. Press Right once past Retro to select it.

Titles that run too long shrink or shorten just like in Barlow; wider pixel letters fit slightly fewer characters per
line.

## Theme

Sets the colours of every screen in both Barlow and Retro: highlights, frames, button hints, accents, and, in the
Cabinet layout, the wood tone, shelf nameplates and slot glow. The 80s, 90s, 2000s, Firefly and Night Express themes also furnish the
whole room behind your shelves. Box art and case artwork always keep their real colours. Every theme has a Dark and
Light variant that follows [Appearance](settings.md#appearance):

- **Cocoa** (default): warm paper and walnut in Barlow, dark chocolate with cream lines and a tangerine selection bar in
  Retro.
- **Pea**: the iconic four greens of a vintage monochrome handheld screen, tuned for both Barlow and Retro (with tinted
  Retro icons).
- **OLED Black**: true `#000000` black backgrounds for OLED screens with warm ivory ink and warm amber accents, plus
  high-contrast ivory paper in Light mode.
- **Indigo Cube**: deep indigo with lilac, paired with a bold indigo-lilac selection bar in Retro.
- **Grey Brick**: classic grey handheld plastic with dark green.
- **Green X**: bright green on deep dark green-black.
- **Blue Station**: cool grey plastic with a deep royal blue.
- **Rose**: dusty pink and cream.
- **Berry**: deep berry red on warm blush paper.
- **Lagoon**: sea turquoise over cool mint paper.
- **Honey**: golden honey on warm, buttery paper.
- **80s**: an 80s den. Besides the colours it changes the room behind the Shelf and Cabinet layouts: teak wall panels
  under a moulded rail, warm umber plaster above (cream linen and golden oak by day), a lamp on the Cabinet's top board
  beside the TV where there is room, and a record player and crate of records on the shelves in place of the plant,
  lamp or cactus. The TV still matches each console's era.
- **90s**: a 90s late evening: midnight-slate walls with panel seams under a dark rail (mist slate and pewter by day),
  a black-ash rack, a desk lamp on the top board and a hi-fi and headphones on the shelves.
- **2000s**: a 2000s studio: sky-pearl walls with soft light and a brushed-silver rail (cobalt midnight by night),
  a brushed-aluminium cabinet with dark titanium shelves, a lava lamp on the top board, a micro stereo and a white
  planter on the shelves.
- **Firefly** looks out over a lake from a cherry wood shelf. In Dark, fireflies light up the pines and a cabin
  glows across the water. A kerosene lantern lights the Cabinet and the lower screen's desk.
  In Light, the sun comes up, the lantern goes out and the gold highlight turns berry red.
  Look for a sleeping tabby or a mug of cocoa beside the games on shelves with room to spare.
- **Night Express** gives you a window seat on a mountain train. In Dark, the carriage windows and the brass lamp glow.
  In Light, the lamp goes out. Shelf draws a fabric blind behind the text, with the train still in view above it.
  Where space allows, a suitcase and a station clock sit next to your games. The clock follows the time at the top of
  the screen. Turn off **Decorations** under Cozy extras to put the props away.

The pause menu, power menu and in-game overlays always stay dark so they don't blind you mid-game (and follow your
active Retro theme when Retro style is on).

## Custom themes and community bezels

Open **Settings → Connections → Web companion** and go to the **Themes & bezels** tab to install your own custom JSON
colour themes (`themes/<slug>/theme.json`, with optional cabinet wood and wallpaper PNGs) and transparent community PNG
bezels (`frames/`, with automatic gameplay window detection) across Linux, TrimUI Brick and Android. pocket-ui applies an
automatic WCAG AA contrast guard to custom themes so menus, selection bars and text stay legible in every view.
