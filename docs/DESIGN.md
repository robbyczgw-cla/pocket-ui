# pocket-ui visual design: "the shelf"

## Subject, audience, job
- **Subject:** a personal retro handheld. Its games used to be physical things: cartridges, discs, tapes,
  each recognisable by its spine on a shelf.
- **Audience:** one owner who cares about physical media and craftsmanship (the hi-fi/record-shelf world).
- **Primary job:** get into a game within two presses, and back into the last game with one.

## Concept
Every list is a shelf of **spines**. In the Shelf look (the default) every game stands on one shelf as its
system's real case, seen from the spine: a SNES game's cardboard box, a PlayStation jewel case, a PS2 DVD case. The
game itself (the cartridge, card or disc) is inside: it comes out when the box is opened and goes into the console when
the game starts. The selected
one is **pulled out**: it rises 16 template pixels out of the row, a strip of the label's paper lights the board
where it stood (so the selection reads among cases of one colour and on 480 lines), and it is shown large above the
shelf, turned to its front with the cover. This is the one memorable element; everything around it stays quiet. (The other looks keep the older idea,
a list of spines with an edge stripe.)
(Socket inspired the physical-media idea; a minimal community launcher inspired the flat, minimal list and "continue first".)

## Design language
One product, two kinds of surface (decided 2026-10-29, "cohesion"; the parts are in `src/kit.rs`). How every page
behaves under the keys: [UI-SCHEME.md](UI-SCHEME.md). Snapshot states in
brackets show each rule (`pocket-ui --snapshot <state>`, docs/DEVELOPING.md).

- **The shelf** is where games are: spines, cases, the paper label, wood, props, the game box. It is pixel art and
  physical (`home`, `cabinet:dd`, `box:gba:advance`).
- **The sheet** is where things are set: Settings and its pages, quick settings, the pause menu, dialogs, safe mode.
  It is flat and calm, built for reading (`settings:0:0`, `sys:quick`, `main`).
- **Where they meet:** the selection is the same paper on both (the pulled-out label's `#ECE9E1`, `select` =
  `label`), the neutrals lean warm like paper and walnut (never blue-grey), and the
  sheet borrows the shelf's pixel art only for things: an empty page's vignette, the handheld, the category icons,
  the emblem on a box that is not a game, the memory card or cartridge the save slots stand on (`slot-save:psx`,
  `slot-load:snes`, `src/save_media.rs`). Text is never pixel art; a physical thing is never a flat drawing.

**Type.** Barlow Condensed SemiBold (Title) for names and headings, Barlow Medium (Body) for everything read. Shelf:
Title 67 / 50 / 37, Body 28, hints 21. Sheet: page title Title 50, the pause menu's items Body 46, rows Body 36,
explanations, pills and hint labels Body 30, notes 26. Sentence case, no capitals for emphasis. Every size goes
through `type_scale` (Text size).

**Grid.** Multiples of 6 px. Shelf: a 72 px margin, hints 52 px above the bottom edge. Sheet: pills and bands 30 px
from the edge (`kit::PAD`), text 36 px inside them (`BTN_PAD`, so 66 px from the edge), rows 66 px around Body 36
(`kit::row`), pills 90 px high, 12 px from the top pill to the first row, 24 px between a description and the pill.
The top line of a sheet page: its title in Title 50 at the left, the status corner in its pill at the right, the title
cut with "…" 24 px short of the pill (`App::sheet_header`). The pages over a game have the same: Options and its pages,
Players, Pixel Path, a question such as "Couldn't save. Quit anyway?" (the question is the title), and the pause menu
has the game's name in Title 50 as a plain title, with no paper under it (a paper band there read as a second
selection, 0.2); its items start 24 px under the title's line, on the grid (they were centred on the screen).

**Radii.** A pill, a band, a key and a row's selection are round at half their height. A panel (a live readout or
a state, not a choice: Performance & fan's "Now", safe mode's "What happened", the status of Tailscale and
RetroAchievements) is the pill colour with 24 px corners (`kit::panel`). A sheet over a page (a dialog, a picker) is
square paper with a hairline and, in Light, the label's 6 px shadow (`kit::sheet`), like a card laid on the table.
Over a game: the power menu 40 px corners; a toast (a game that didn't start) the OSD's surface and corners at the
OSD's height, clear of the top line's ends or across the whole width, never half over the clock.

**Colour roles** (tables under [Appearance](#appearance-dark-and-light-srcpaletters-srcappearancers)): page
(`void`), surface (`spine` on the shelf, `pill` on the sheet), paper (`label` = `select`: the selection, the
pulled-out label, the pause title), ink on paper, `text`/`chalk` on the page, `quiet`/`dust` for what explains,
`band` the track of a slider on a selected row, `amber` for Favourites and
suggestions, `alert` for what went wrong. Colour that means something comes from content (system stripes, covers),
never from a UI accent.

**Lists.** One row style per surface. Sheet: the name 36 px in, the value at the right, the selection one sheet of
paper across the whole row with everything on it in ink, the label's lift shadow under it in Light
(`kit::selection`, `kit::row_label`; over a game the game's system stripe is a short bar inside its left end,
`kit::selection_striped`). A row that opens a page ends in a drawn angle on every row, Dust on the others and ink on
the selected one; the selected switch stands between two drawn angles (‹ On ›) that Left/Right turn; the hint says
**A Open** or **A Change** to match (`kit::row_value`, `kit::chevron`: never the letters ">" or "‹ ›"). Until
2026-11-04 the selection was a paper pill round the name running into a grey band, and only the selected row showed
its marks. A 4 px scroll bar at the right edge when the list is longer than its window (`kit::scrollbar`). Shelf lists (search, the Lens, first
start): spine-coloured rows, the selected one paper with ink, the label's lift shadow in Light. The sheet's lists
wrap at their ends; the shelf stops at its ends (it is a physical shelf with bookends).

**The frame on a 768-line screen.** The hint bar, the sheet's header (its status pill, `PAD` and `PILL`, where the rows
start) and Home's top line are made for 960 lines and more; between 740 and 959 lines (the Brick's 1024x768, painted
natively) they keep 960's share of the height (`kit::chrome`: hint bar 52 + 8 over the edge, header 96, top line's
baseline 58), the letters in them keep their sizes. Until 0.6.1 header and hints took 25 % of the Brick's height against
the RG35XX Plus's 20 % (tests/brick_proportions.rs holds each within three points of the Plus). 960 lines and more and
the Smart Pro's 1280x720 keep the pixels below.

**Hint bar.** One form on every page: a dark pill at the bottom right, 30 px from the page's right edge and 10 from its bottom
edge, 62 high with 44 px keys at Normal text, both growing with the letters (`kit::hint_bar_top`, `hint_h`, `hint_key`; since
2026-11-18, flatter hints: it was 90 high with 60 px keys, 30 over the edge, and floated under the shelf); every
page that ends over it asks `kit::hint_bar_top`, so the room it gave back goes to the shelf and the lists
(`tests/list_space.rs` checks the gap to the edge on every panel and that nothing runs into it). A round chip per key and its label in Soft, B first and A last, next to the face buttons, the rest between in the page's order, on every bar (`kit::pill_layout`, UX audit 05.12.2026: B had stood beside A on some pages and at the far left on others) (`kit::pill_hints`; the shelf's pages, the game
card, the console pages, search, Curator and the first start paint the same pill through `kit::page_hints`). Until
2026-11-13 the shelf's pages had loose small keys at the bottom left (point 10); the pill is the
one that reads at arm's length on a 640x480 panel (its labels are 15 px there, the loose keys' were 10) and on any picture
behind it, so it was kept. Where the screen is wider than 1600 px the Shelf look, search, Settings and the first start's
steps stand in a column (`app_column`; Settings and the first start in the wider `page_column_width`) and the pill ends at the column's edge; the other pages end it at the screen's. A page
keeps its content above the bar (`kit::hint_bar_top`, `kit::content_bottom`: what lists, keyboards, boxes and the
Easy look's lines may reach), and `tests/hint_bar.rs` checks place, size and clearance on every look, style, language and
size. The explanation of
the selected row stands at the bottom left, never under the pill: its last line on the pill's line, the two lowest
lines in the column beside the pill, longer ones across the page above (`kit::footer`: `settings:0:0`, `sys:quick`,
`options`, `picture`). Every page has hints, the pause menu's pages too: B Back first in the pill, then A Open (a
row that opens a page), A Choose (an action) or "< >" Change (a value). Same word, same action: Back goes up a level,
Close shuts an overlay (quick settings), Cancel leaves a dialog. A key never stands without its word. The four most
needed hints always get their room (Easy shows four, `kit::at_most`, and still hands a TV remote's sheet all of them); the page's further hints join, in its order of
need, while they fit beside them at the same type (`kit::pill_layout`; before 0.9: the Rotate's 1440-px bar showed four and
hid the Details page's way back), at most six (`kit::MAX_SHOWN`); a long one that doesn't fit leaves its place to a shorter one after it. A fitting bar keeps its spacing and type. When the chosen hints do not fit, the gaps close first, then the letters get a little smaller; only after that do whole hints go, the least needed first (A, B, HOME and START last, then
the page's order from the front; `kit::top_hints`, `type_scale::hints_that_fit`). The shelf ranks its own way
(`kit::SHELF_LEAD`): A, B, X (Details, a game's box and its back), SELECT Search, then HOME and START. On Home with a
game selected a bar of four is `A Play · X Details · SELECT Search · HOME Quick settings`, START Settings joining where
there is room; below Home `A · B · X Details · SELECT Search`, Star joining where there is room. Easy keeps four:
`A · SELECT Search · HOME Quick settings · START Settings` (`kit::EASY_LEAD`). The pause menu keeps START (the way to the quick
settings) before SELECT.

**Messages.** One rule (`src/app_messages.rs`, `src/notice.rs`, `toast_len` in `src/main.rs`). A short confirmation is a
**toast**: a pill that goes by itself (on Home at the bottom over the hint line, where it covers no game's name; over
the search and the quick settings at the top), for 2 s at the least and longer with its length (40 ms a letter, at
most 6 s), so a sentence is read to its end ("Added to Favourites", "Hidden: … Settings › System › Storage brings it
back."). What went wrong or needs a decision is a **notice** (`App::warn`): a card with a red stroke that stays until
B or A (or a tap) closes it, over every page of the shelf; a second one waits behind the first so nothing is pushed
away unread. Under the quick settings, the power menu and the tour (New in this version, Settings › Tour) it waits
until they are closed. A game that did not start uses the same card. Every notice **leads on** (`notice::Go`, `notice::more`),
from one table (`notice::lead_for`, by what the notice says, so a new message needs no code of its own; a caller that
knows more, as `start_failed::lead_on` with the game's file, sets its own): where something can be put right, A goes
there (Game check opened at that game, Game check, Time, Storage, Backup & reset, Updates, Web companion); SELECT
opens the relevant manual section. Unexpected shutdowns and crashes share one explanation, even when Game check
is available. Unrecognised notices open Report a problem. B returns to the notice, then closes it.
While a notice is up it owns A and B: the page under it is dimmed toward its
background (a sheet over the darkened page, as Pixel Path's paragraph) and its hint bar gives way (`kit::HintsHidden`)
to the **notice's own bar** (`Notice::keys`), the same pill in the same place: "A Check closely" (or where A goes:
"Set the clock", "See what takes space", "Copy to a computer"), "SELECT More about this", "B Close" (the clock question: "B
Play anyway"). A tap on a key is that key; a tap anywhere else closes the card. With the keys on the bar the card has
no action line; where no bar can be painted (Kids Mode's screens take every button first) it keeps one ("Press A to
set the clock, SELECT for more, B to close."). Its words stay short: two lines at 1280x720; what a fix needs by name (BIOS
files, folders) is where A goes, not on the card. Quick settings
and the in-game overlay keep their own toast layers.

**Empty pages.** The vignette above the words, left aligned with them on the text column; the heading in Title 37,
what to do next in Body 30 Quiet, at most three lines (`kit::empty_state`: `gallery:empty`, `tools:empty`). A page
whose words are placed already puts the vignette in the free room under them, aligned with them (`tailscale:offline`).
The search puts it right of the words (the keyboard may take the room below). "Loading…" pages have none.

**Fronts without a cover** are a printed title card: the console (or the box's emblem: Curator's crate of cartridges,
Just Play's cartridge with dice, PC streaming's monitor, a sticker's sheet, Favourites' star on a cushion, the search's and the
Lens's glass, a smart shelf's row of cartridges, the history's notebook) over the name, both
centred, the pair a little above the label's middle; the name on two lines of about the same width, never a lone
word or number on the second (`home`, `curator:hub`, `sys:osd-warmth`). On the game info page's card the name
steps down a size (37 px to 24, at most to 18) until the lines hold whole words (only a single word wider than the card at 18 px still breaks), no line starting with the " - "; a name too long for two lines keeps its main part (before " - ") (the Smart Pro's card in Large text, `game_info::title_card_lines`).

**Games without any box art** (no cover file at all; `Look::tape`, `src/tape_label.rs`) are home-made instead of
printed: a plain kraft box with a strip of masking tape (a CC0 photo, `assets/media/tape/`) and the name in marker
(Caveat Brush), a blank cartridge with tape on its label recess, a burned silver CD-R written on above the hole, a
disc case with a handwritten paper insert. Tilt, tape length, torn ends, writing jitter and pen (black or blue) come
from the name (`tape_label::seed`): the same game looks the same everywhere. Names the hand font has no letters for
are printed in the title face on the same tape. Real art always wins; Curator's boxes keep their emblems.

**Icons.** Drawn, one colour, 16 x 16 painted twice their size (Settings' categories, in a row at the top of each list with L1/R1); status
marks are drawn (dot, bars, tick, dash); keys are their printed names in chips ("A", "SELECT", "< >"), never glyphs.

**Motion** (details under [Motion](#motion-srcmotionrs-srcapp_motionrs)): only in answer to input, ease-out, no
bounce. A row's selection glides ~150 ms, a page comes in 28 px in 150 ms, the shelf lifts 120 ms and turns 220 ms,
the game box flips in 280 ms, the launch puts the cartridge in at 180 ms and is done at 300 ms, toasts and OSD come
down 20 px in 150 ms, hints crossfade in 120 ms (at rest only). Motion Off: everything at once.

**Sound** (`src/ui_sound.rs`, the sample set in `assets/ui-sounds`): one sound per kind of feedback, the same on
both surfaces. Selection or value moved: Nav. Chosen, switched, the box turned: Confirm. Up a level or closed: Back.
Pause menu or quick settings opened: Menu. Switcher: Switcher. Refused: Error. Vol+/Vol-: Volume. Screenshot:
Shutter. X on a game in the Shelf or Cabinet: CaseOpen (plastic) or BoxOpen (a cartridge's cardboard box), instead of
Confirm. The launch, Quick: Insert, a quiet click (-6 dB) that lands with the motion at 180 ms. Cozy: the case opens
when it visibly does (about 0.2 s after A: the timeline eases in, `insert_rig::case_opens_at`), the game goes in with its medium's sound (CartIn, DiscIn, CardIn), its click on `IN_AT_COZY`, and CrtOn with the
old-TV power-on (pocket-core plays it into the game's sound; a handheld has no tube, so none). Never during play.

**Voice.** Plain gamer words, short, sentence case; say what happens, then what to do ("No screenshots yet" / "Hold
HOME and press A while you play to take one."). No hi-fi or engineering jargon, no exclamation marks, "…" for
something under way. German: Du, the glossary's words (docs/i18n-glossary.md: Spielstand, WLAN, Regal), „…“
quotes, "45 %" with a space.

## Tokens
| Name | Hex | Use |
|---|---|---|
| Void | `#000000` | background. True black, because the panel is AMOLED and black pixels are off |
| Spine | `#1F1F22` | unselected spine body |
| Label | `#ECE9E1` | pulled-out label paper |
| Ink | `#151515` | text on the label |
| Chalk | `#D9D6CE` | text on black |
| Dust | `#8A877F` | secondary text and hints |

System stripes (content-driven colour, not a single UI accent): NES `#C8102E`, GB `#8A9A3B`,
GBC `#2E8C9A`, GBA `#5B4AA6`, SNES `#7A6CB0`, Mega Drive `#2B2B2B` + `#D4AF37` rule,
PS1 `#9AA3AD`, N64 `#2E7D32`, PSP `#3B3B3B`, others hashed from the system name into a muted range.

## Type
One family in two widths: **Barlow Condensed SemiBold** for spine titles (condensed type fits spines, like
printed cartridge and label-maker type) and **Barlow Medium** for meta text and hints. Both are OFL, embedded.
Scale, a perfect fourth (×1.333) from 21 px: 21 / 28 / 37 / 50 / 67. Pulled-out titles are 67, spines 37,
meta 28, hint pill 30. Sentence case everywhere, never all caps. The panel is 3.92" at 1240×1080 (about 16 px a
millimetre) and held at arm's length, so Body 28 (capitals about 1.2 mm high) is the smallest size for text that is
read rather than glanced at (a fact, an explanation, a note under a list); 21 is for credits and short
notes beside larger text. Section headings on a page are Title 37 (the console page, credits, the game card).

### A game's big name (`src/title_block.rs`)
The name of the selected game beside or under its cover (Shelf, Cabinet, Split, Easy) is shown whole. A name with
a subtitle ("The Legend of Zelda - Ocarina of Time", at the first " - " or ": ") is a big main title and a smaller
line under it without the dash ("Ocarina of Time", seven tenths of the size); a name that fits one line stays as it is.
A short number at the end (digits or a Roman numeral, "3", "64", "VI") never stands alone on the last line: the word
before it goes down with it ("Super Mario" over "Bros. 3", `title_block::bind_number`).
At most three lines in all (the Cabinet two: its title and the meta row are all the room above the showcase has, so
the subtitle takes the meta row and the meta line follows it); only when they do not hold it, the type goes a step
smaller (five sixths, down to 55 % of the size), and only then the last line ends in "…". The lines under the name
stand where the most lines would end, so they do not move from one game to the next while the shelf scrolls (on a
screen where the Shelf look's room holds two lines, they stand at the end of that room for every game). A title that is
no game's name (a Curator entry, "Today: ...") is only wrapped. The compact info header and full Details label use
the same main/subtitle rule within their existing heading band (`layout_in`): up to three lines, then smaller steps
until the baselines fit above the system/year. Their cover, year, facts and label foot keep their positions.
`tests/long_titles.rs` holds all of this.
A name on one line of a list row (the search results, `title_block::row`) follows the spine's rule: the whole name, a
step smaller, without its leading "The", then the part that tells the games apart (`media::telling_parts`: "Link's
Awakening DX", "Kong Country 3"), the first two sizes for each before a smaller one; "…" only when nothing fits.
`tests/search_titles.rs` holds that.

### Font styles (`src/font_style.rs`)
Settings → Look → Style (settings.json `"font"`: `barlow`, `pixel`, `retro`; Barlow when unset or wrong) swaps the
two faces; everything above (the scale, Body 28 as the smallest read text) holds for each:

| Style | Title (names, spines, labels) | Body (meta, hints) |
|---|---|---|
| Barlow | Barlow Condensed SemiBold | Barlow Medium |
| Retro | Departure Mono (one weight, monospaced, an 11-pixel grid; letters one font pixel apart) at 0.9 of Barlow Condensed's capitals | Departure Mono at 0.85 of Barlow's, each font pixel whole screen pixels; with it the whole Retro style ([RETRO-STYLE.md](RETRO-STYLE.md)) |
| Retro Pixelify (`font_style::RetroLetters::Pixelify`) | Pixelify Sans SemiBold | Pixelify Sans Regular at nine tenths of Barlow's capitals (it runs 21 % wider) |

All OFL 1.1, static Latin instances compiled in (about 100 KB for the two new families; `assets/fonts/OFL.txt`). Each
alternative face is **fitted to Barlow's capitals**: it is rasterised at a size scaled so that its "H" (bounds, top to
bottom) is as high as the Barlow face's at the same size (the idea of `text_fallback::Fit` for Japanese letters), so baselines,
row heights and `type_scale` keep working; only the widths differ, the alternative faces can be wider than Barlow Condensed.
Painters therefore measure (`Text::width`, `fit`, `wrap`) and never assume Barlow's widths. A pixel font is crisp
near whole multiples of its pixel grid and a little soft in between; that is accepted. Letters a style's font lacks
come from the CJK fallback as before. A store theme's `fonts/title.ttf` and `body.ttf` replace the face they name
whatever the style says; safe mode is always Barlow. Rounded and Pixel went with 0.4 (a saved one is Barlow); Retro's
text fit is checked by `tests/text_size.rs` (`POCKETUI_RETRO`).

### Japanese, Chinese and Korean names
Barlow has no kana or kanji. A letter it lacks comes from the system's **Noto Sans CJK** (ROCKNIX installs
`/usr/share/fonts/truetype/noto-cjk/NotoSansCJKsc-Regular.otf`; we don't ship it), so "ファイナルファンタジーVI" and
"スーパーマリオワールド" read as they should on the shelf, the card and in search. It is fitted to the face it stands in for
(`text::fits`, `text_fallback::Fit`): an ideograph ("国") is as high as Barlow's capitals and a sixth, its middle on
the capitals' middle, so kana and Latin letters share a line; and it is painted bolder (the outline drawn again up to
0.04 em right and up next to Barlow Condensed SemiBold, 0.018 em next to Barlow Medium; on a small circle above 1.5 px,
so a big letter keeps clean diagonals). Kana keep their full width. Only letters Barlow (or a theme's font) lacks come
from it; Latin letters and "?" stay Barlow to the pixel. The virtual device has the font too (its root is the ROCKNIX image's). Where the system keeps it elsewhere
(`text_fallback::OTHER_SYSTEM_CJK`: Android's `/system/fonts`, Debian, Arch, Fedora) that file is used.

**Without a CJK font** (a desktop computer, the Brick, a phone that lacks it) nothing is painted as "?" or as an empty
box any more (`src/latinise.rs`, the web demo and the Brick included). The text painter runs every string with a letter
none of its faces has (`Text::translated` → `drawable`, one scan for ASCII, one lookup for a name it has seen) through
`latinise::fold`: kana become Hepburn ("ニンテンドーゲームキューブ" → "Nintendoogeemukyuubu"), hangul Revised Romanization
("마리오 카트" → "Mario Kateu"), full-width letters and CJK punctuation their ASCII twins, and the letters nothing can say
in Latin (kanji, hanzi, Thai, ...) are left out, with the brackets and spaces they leave empty tidied. A name of nothing
but such letters is "…", never a gap. Strings that every face can draw are not touched or copied. The content leaves out
what has a better way to say nothing: a console's other names that need such letters (`consoles.rs`), a fact (developer,
publisher, genre, series) that would say nothing, a description of which less than nine in ten letters could be drawn
(a Japanese description on a device without the font; the card says there is none), "Listed as" with only such a name
(`CardData::leave_out_unsayable`, `GameInfo::sayable`). A character neither a face nor `fold` knows is still left out by
`text::raster`, never "?". `tests/cjk_glyphs.rs` renders every console page and the cards of games with Japanese and
Korean metadata, with and without the font, and fails when a painted string holds a letter no font has.

**Cost.** fontdue turns every glyph of a font into an outline when it loads it, for this font seconds and well over
100 MB, so the CJK font is read another way (`src/text_fallback.rs`): the file is memory-mapped (only the pages a
glyph touches are read, and the kernel can drop them), `ttf-parser` outlines one glyph when it is asked for and a small
rasteriser turns it into a coverage bitmap like fontdue's. Opening it costs 0.08-0.09 ms and a glyph 20-45 µs at 37 to
67 px (the build machine while other builds ran, file in the page cache; `cargo test --lib fallback_cost -- --nocapture`). It is opened at most once per
process, the first time a letter needs it. Once the first frame is on screen, and when the library changes or the text
size does, a thread (`Text::prewarm_names`) draws the CJK letters of the games' names (the 1,200 most frequent) at the
sizes names are painted at (Title 37, 44, 50, 67; Body 28, 30), so a shelf of Japanese titles finds them in the
cache; the UI thread only picks out the names that aren't plain ASCII. A library without such names starts no thread
and never opens the font. The CJK glyphs have a cache of their own, at most 8 MB (`FALLBACK_BYTES`, about 3,000
letters at those sizes); past that it is emptied and letters are drawn again as they come.

### Text size
Settings → Look → **Text size**: **Normal** (the scale above, at the Brick's millimetres on every handheld, below) or **Large**,
saved as `"text_size": "large"` in settings.json (Normal is not written, and is every handheld's start, the RG Rotate's too).
Medium, a step between until 05.12.2026, is gone (two steps, Normal the same everywhere); a saved `"medium"` reads as
Large (`TextSize`'s serde alias). One rule for every size, applied in one place (`src/type_scale.rs`): the painters
keep asking for the design's sizes and `Text` paints, measures, fits and wraps each at `type_scale::px(size)`, so a
width that a layout measures is the width it gets. Large is 15 % more than Normal paints the same size on the same screen
(`type_scale::LARGE`), rounded half up, never past 64 and never larger than Large was before that rule (a quarter over the
design or the screen's floor: `old_large_sized`), so every layout fitted at it still fits (the wide and square pages keep
their own Large, below). On a screen without a density (the design's sizes in Normal):

| Design | 20 | 21 | 24 | 26 | 28 | 30 | 36 | 37 | 44 | 46 | 50 | 64 and up |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Large | 23 | 24 | 28 | 30 | 32 | 35 | 41 | 43 | 51 | 53 | 58 | the same |

On the Brick and every handheld at the Brick's millimetres Large grows from that screen's Normal: a Settings row's 36 is
41 (45 before), a title's 50 is 58 (60), Body 31 stays 35 and a small note's 25 stays 26, the sizes they had. A quarter
over the design read as huge for lists and titles on a 4" 640x480 panel; the small notes, which the Brick's floor raises
in Normal already, keep their old Large so that no layout has to fit larger type than before. The rows (`row`: 72 px for Settings' 66 on a screen without a
density) follow by the same rule. What stands beside the type grows with it too: the hint bar and its keys (`kit::hint_h`,
`hint_key`), the Wi-Fi symbol in the status corner and its pill (drawn at the size the clock beside it is painted at), and
the top of Settings, whose L1 and R1 keys grow as their letters and whose category symbols (16 px art at 32) take whole
steps of their art as the type grows (`type_scale::symbol`: 48 in Large). A page of rows reached from Settings paints its
rows at the Settings list's size (`kit::row`, `kit::ROW_FONT`; Box art & downloads, PortMaster games' lists near it), so
that it doesn't read a size smaller than the list it opens from. Titles of 64 px and more (a pulled-out label, the switcher, the battery figure, the letter
of a jump) are large already. A third, larger step was left out: in Large the densest pages (Sync, Performance & fan,
the look step) already scroll their list or shorten a note to stay above the hints, and half as much again would not
fit them.

**Wide screens** (at least 1600 px across: the Pocket 5's, Flip 2's and Odin's 1920x1080, a 20:9 phone turned, a 1080p
TV). The design's sizes are made for the Mini V2's 1240x1080; on 1920x1080 a category's rows filled a third of the height
in small type inside a ¾ column (a hand test on the Odin, 15.11.2026). The pages of rows and text (Settings and the manual,
the first start's steps, quick settings, the pause menu's pages) are painted with `type_scale::wide_page`'s factor, the
screen's height over 830 lines (1.3 at 1080, at most 1.6): Body 36 is 47, a row 86 px instead of 66, a line's gap 1.3
times as large (`type_scale::panel`, `px`, `row`, `line`). Large adds half of its growth on top, as it did
before Large became 15 % over Normal (36 px: 51; these pages' Large was never more than about a tenth over Normal); all of
it (58) ran the fixed steps of the denser pages (the pause menu's notes, the Status labels) into
each other. A category of eight rows and its explanation fit without scrolling at 1080 lines. Drawings of a fixed size
keep their type: Pixel Path's diagram, the Add games tiles and ways, the play step's preview frame (`panel(1.0)`); the
first start's row of consoles grows its cells with the type. Screens under 1600 px wide (the Mini V2 and V1, the
Brick, the Smart Pro, the H700 panels) are painted exactly as before.

**The 720x720 square** (the RG Rotate's 3.5" and the RG CubeXX's 3.95" panel, laid out at 1440x1440: about 23 and 20 design
pixels a millimetre against the RG35XX Plus's 18, the Brick's 15.75 and the RG556's 15.8). Its pages get the RG556's factor 1.3 too
(`type_scale::SQUARE_PAGE`, `square_panel`, `square_720`): in Large a Settings row is 91 px, Body 28 is 40 px (2.0 mm, as
the Brick's Normal), and the page is 1108 design pixels wide, still more letters a line than the Brick's 1024 in Large.
The keyboards' keys are 1.3 times taller there (`type_scale::keyboard_key`: the Wi-Fi password's 82 px keys are 107,
Search's 62 are 81); the note under the password keys moves down with them. The shelf, the Cabinet, the game card and the
hint bar take the Brick's millimetres (below, capped at 1.3: the CubeXX needs 1.29, the Rotate 1.45 and stays about a tenth
under the Brick). Only sizes change, never the canvas:
the CubeXX keeps its 1440x1440 painted at 2:1 (docs/H700-SCALED-LAYOUT.md). Measured on the 720x720 picture of both by
tests/rgrotate_size.rs.

The pause menu's main page is arranged for the square there (`pause_page::square_main`): its picture of the game is the
whole screen, square too, and the landscape arrangement (a window half the screen wide in the middle of the height) left
it small with an empty band down to the hints (on the RG Rotate the space was badly used). The rows
and the window beside them are one block in the middle of the height between the title and the hints (at the top they
left the square's lower ~45 % empty: layout M1); the window's top is on the first row's, its
picture up to 53 % of the screen's width in the game's shape (`MainPage::shape`: pocket-core's rectangle of the game in
its shot, the Android player's core aspect ratio; the live picture cut to the game, `Window::crop`, so no black bars),
the same on every row, an empty slot's too; its line and the slots under it. A game whose shape isn't known keeps the
screen's square. The split is `pause_page::square_split`
(on the 0.8.2 video: the picture had grown huge and the rows' type almost too small): the
rows' type is the largest from the 1280x720 pause menu's size for the same lines of screen (twice the design) down to 1.65
times the design that leaves every name whole beside the window; where even that is too wide (German, Spanish), the
window gives up width, down to 40 % of the screen, before the type steps down further (to the room's 1.3 at the least). A long value is fitted, as beside every window; it never moves the window. The
line under the window stays on one line (`note_lines`): whole, else its part after " · ", then a size or two smaller, and
never broken between a number and its unit; every other line there (a save's name and age, Quit's words) keeps all its
words, on up to three lines. Without a window (Disc, Zoom, Quit's words) its place holds the line. Every
other screen keeps its arrangement. Measured by tests/square_pause.rs.

The layouts follow the same rule: a row that was `h` px around type of `font` px is `type_scale::row(h, font)` (taller by
the type's growth and a fifth of it again: Settings' 66 px rows at 36 px are 72 on a screen without a density, a 72 px spine 78), the step between two
lines is `type_scale::line(font, gap)` (the line grows, the gap stays), a baseline in a row's middle is
`type_scale::mid(font)`, and a column of labels is `type_scale::wide(w, font)`. So a page shows fewer rows in Large and
scrolls sooner; nothing else moves. The pause menu's Picture page shows four of its rows on every console (`preview::PAGE_ROWS`; three or two where the
preview would get less than a third of the height, larger text), the list scrolling with a bar at the right edge, and
under them the live preview, the same size for a console with four rows and one with seven: the whole screen as large
as the room allows in the screen's shape, a square 1:1 loupe on its lower right corner (framed, labelled "1:1") and a
marker on the whole screen where the loupe's pixels come from (`preview::layout`). Below it one short line for the
value chosen (`option_table::picture_help`; the room is the longest such line in the language, at most four lines). Photos of
04.12.2026: under a Dreamcast game's six rows and four lines explaining every value at once the preview was a strip
about 80 px high. Where there is no room, text is cut with "…" or wrapped (`Text::fit`,
`Text::wrap`, `Text::paragraph`, which ends the last line it has room for with "…"), never in the middle of a word without
it, and a hint bar lets whole hints go (never a label alone), the least needed first. Its width budget includes the
gaps between hints, so the last key stays inside native 1024×768 at Large too.
A Settings list's description of the selected row
stands as on every page of the Settings family (`kit::footer_text`): its last line on the hint bar's line, the two
lowest beside the bar, the rest across the page over it (at most four lines), and the category keeps the room its
tallest line takes beside its row's hints, for all its rows, so the list does not
move as the selection does (it kept two full lines over the bar as soon as one line did not fit beside it, the Brick's
Look with a row's height of empty screen, 17.11.2026). The pause menu's Options pages (`pause_page::paint_options`, Linux and Android) keep the room their tallest
explanation takes for every row (up to five lines, none when all stand beside the hint bar), never more: the rows reach
down to it (Brick, 17.11.2026). A taller one takes its room (up to eight lines) while its row is selected; where that
would leave fewer than three rows it is cut with "…" instead of running into them (`pause_page::list_bottom`). Fixed pictures keep the design's sizes
(`type_scale::unscaled`/`fixed`): the titles on the Cabinet's case spines and its shelf cards (as thick as the case),
the Tour's pictures of screens. pocket-core's overlay over a game is not scaled.

**The TrimUI Brick** (`brick` feature, `type_scale::brick_base`) has a 3.2" panel at 1024×768, about 15.75 px a millimetre, and the
design's small sizes are too small there at arm's length (Body 28 is 1.8 mm high, a note's 21 only 1.3 mm). Its Normal is
therefore a little larger for the sizes up to Body 28: 18 to 21 px four more (a note's 21 is 25, 1.6 mm), 22 to 28 three
more (Body 28 is 31, 2.0 mm; facts and counters at 24 are 27), the Settings family's 30 two more (32), and from 36 up (rows, titles, the
pause menu) nothing. Large is 15 % over that Normal, at most its size before (a note 26, Body 35, a row 41). The case spines and shelf cards stay fixed (`unscaled`). Other devices and the default build are the design
as before. Before dropping a short system fact on the Brick, the facts try Body 24 with its normal line spacing in
that same band, only when it preserves an additional complete row. The info page tries the next smaller metadata/value size and a compact
"None · Y" rating hint before cutting it; its label/value column widths stay fixed and Retro tries the next distinct pixel-grid step; if Retro keeps two sizes on the same pixel grid, the Favourite mark takes one visible step down before losing the year; long metadata also tries the next distinct Retro size and an existing console alias (such as NES), reserving the complete year before trimming only an unknown system name; Credits and keyboard notes also try one smaller size. The Brick recent-games hint is "Recent" (German "Zuletzt"). Pixel Path keeps its short-screen grades under their stage names, one step smaller and closer, reserving the selected explanation and live line above the hints. The Performance readings measure the single-column labels as they do in two columns. The Extras subtitle fits at 28 or 24; Spanish keeps the no-Wi-Fi explanation short. Sleep & power allows its existing footer up to eight lines on a short Brick screen, so both the screen-off note and selected explanation remain complete; the existing list scrolls above that reserved area.

**The same millimetres on every handheld** (`type_scale::density_for`, `in_brick_mm`; "equalize the
fonts"). The design's sizes are canvas pixels, and a canvas pixel is 11.7 a millimetre on the Smart Pro but 16.5 on the
Mini V2, 18 on the RG35XX Plus (1280x960 shown at 640x480) and 20.3 on the 720x720 square: Body 28 was 1.4-1.7 mm on the
1080-line screens and 1.1-1.4 mm on the square against the Brick's 2.0. Every handheld whose panel diagonal is known
(`device::Model::panel_inches`, the maker's figure) therefore paints each size at least as many millimetres as the Brick
paints it in Normal (`brick_base`; Large is 15 % over that on every screen): the canvas's pixels a millimetre over the Brick's 15.75, at most 1.3 times on a canvas of 1080 lines and more and
1.15 times on the small panels' 960 lines, about the RG35XX Plus's own 1.143 that their pages are fitted at (`density_max`;
the RG28XX's 2.83" would need 1.41, the RG34XX's 1.27, and at more the first start's look step lost its last line in
German), never past 64 px, and nothing from 64 px up. Body 28 in Normal is 35 px on the RG35XX Plus, 33 on the Mini V2,
40 on the square, 31 on the 1920x1080 screens and the RG40XX (as on the Brick); Large is 15 % over each of those, at most its
size before (Body 35 on the Brick and the RG40XX, 40 on the Plus). Screens whose design is larger already keep it (the
Smart Pro's 2.4 mm, the Brick Pro, the Nova, the Odin 2 and Portal, the RG503, the RG DS Plus's two 4.3" screens). Rows, line steps and label columns follow
(`row`, `line`, `wide`). Only the handheld's own screen: an HDMI picture, a TV or an unknown handheld keeps the rules above.
The wide and square pages keep their page factor on top (half of the growth, `wide_px`; their Large as before, `old_large_sized`). Measured per model and size by
`type_scale::tests::every_handheld_paints_type_at_the_bricks_millimetres` (a new model without a diagonal fails there).

**Android's handheld view** has no model of ours for its screen: it takes the millimetres from the display Android describes
(`PocketBase.displayDensity`: `DisplayMetrics.xdpi`/`ydpi`, `densityDpi`, the display's whole size, the panel's largest mode
and `Display.FLAG_PRESENTATION` off the built-in display; read at the start and again whenever the window's insets are applied,
a display is added, removed or changed, the view starts or gets the focus, or the reading differs from the last one checked (read
every 2 s while the view is started: a move between two displays of the same configuration reaches no callback), and the
reading changed, e.g. on the AYN Thor's lower screen, then
a frame is asked for; `type_scale::AndroidDisplay`, `set_android_display`,
`refresh_android_display`, `density_from_ppi`). The measured `xdpi`/`ydpi` count where they agree within a tenth, are not the
placeholder pair 160/160 on another density class, stay within 0.6 to 1.67 times the density class and give 100 to 800 ppi on
a 2.5" to 14" display; else the density class stands in under the same ppi and diagonal checks; else the design's sizes stay.
Where Android draws at another resolution than the panel's largest mode on either edge (a lowered resolution setting, a
partition) only the density class counts; an external display (presentation, never the built-in one) keeps the design, as an
HDMI picture on pocket-ui OS; a second built-in screen marked for presentations (Android 16 allows it) keeps it too. The canvas's pixels a millimetre are
the display's pixels an inch over 25.4 times canvas over window pixels (the window is part of the same panel, also in split
screen), with the same caps (`density_max`: 1.3, 1.15 where the canvas's short side is under 1080 lines) and the same fitting
fixes as pocket-ui OS. Body 28 in Normal, from the makers' diagonals (Android's own readings not measured yet): the RG Rotate's
3.5" square 40 px (the cap, as on Linux; Android has no square page factor, so its pages take the density too), the Odin 2
Mini's 5" 34, the Mini V2's and the Thor's lower 3.92" 33, the RG556's 5.48" and the Retroid Pocket 5's and Flip 2's 5.5" 31,
the Thor's upper 6" 28 (its notes 21 -> 23); the Odin 2 Portal's 7" keeps the design. Phones and tablets in the handheld view
follow the same rule (a 6.3" 1080p phone: 32). TV mode keeps the design. Linux tests and snapshots in Android's profile give a
display with `POCKETUI_ANDROID_DISPLAY=xdpi,ydpi,densityDpi,width,height[,physicalWidth,physicalHeight,presentation]`; without
it they paint the device's model as before. Measured by
`type_scale::tests::android_s_handheld_view_paints_type_at_the_bricks_millimetres_from_the_display_s_density`, fitted by
`tests/android_mini_v2_handheld.rs` (the Mini V2, and the RG Rotate, Odin 2 Mini and RG556).

A short screen is 720 to 899 lines (`kit::short_screen`: the Brick's 1024x768 and the Smart Pro's 1280x720, both painted
natively). Pages tuned to 768 lines take the Smart Pro's 48 fewer only under 768 (`c.h < 768`), so the Brick's pictures
stay as they are: Settings' first page (rows down to 50 px, so all seven categories stand there at Normal text), the
Curator history's chart and rows, Search's empty page, the first start's ways and games, Battery, Sync, Runs on, About,
the Updates note and Test buttons are a little tighter there; the history's chart keeps the RG35XX Plus's share of the height (116 of 960 lines) as far as its five rows
still end 14 px over the hints (Brick 81 px, 0.105 of the height; it was 54 px and its weekdays touched "Most played"); Easy's open-case line waits for a screen with room. The
shelf keeps the Brick's scale (`media::SHORT_SHELF_SCALE`): long Game Boy Advance and DS names are cut on their spines
there as on the Brick, and tell themselves apart (tests/spine_names.rs). Split's picture panel keeps the share of the
height it has at 960 lines (`split_panel_h`, 300 of 960: 240 lines on the Brick, 225 on the Smart Pro), as on the RG35XX
Plus: the console over a system's game count, a game's cover a quarter of the screen high. Until 0.6 it gave up all the
lines it lacked to 1080, and the Brick had a 108-line strip with a 60-pixel cover and no console; the facts under the
name now show the four to keep most there (Released, Sold, Your games, Ended), Inside and Runs on go first
(tests/split_panel.rs). The other looks keep the Plus's proportions there too (tests/brick_look_proportions.rs): Split's list is
500 of 1280 wide (400 on the Brick), the game switcher's card 450 of 960 lines as far as its title, line and dots stay
over the hints (`switcher::card_height`, its neighbours `switcher::step` apart), and the game card's body reaches the
hints (`game_card::body_bottom_gap`), and the Cabinet's TV rounds up to the next half step (`tv_scale`: 0.231 of the
height against 0.222, the console beside it as large; rounded down it was 0.185, with empty room over both). The Shelf
look's spines take 2.0 template pixels a pixel on 768 lines, the Plus's 2.5 on 960 (0.31 of the height; 1.5 until
0.6.1, when the frame's lines made for 960 left the shown case too little room for its facts); a fact list still a row
short closes up first (Body 24 at 7 px leading) before a fact goes.

Three pages that are taller than a short screen (720 to 899 lines, 1024x768) in Large text give way in a fixed order,
never by running under the hints: **Tailscale** paints the selected row's line and the hints first, lets its rows shrink to
what a row of that type needs, makes the facts of a connection stand as far apart as their type is tall, and shows the
help paragraphs that fit whole above the footer, at 26, 24 or 22 px, the last paragraphs (and the tip about SSH) left out
before one is cut ("…" only as the last resort, for the first paragraph); the first start's **welcome step** (with the
"not tested on this device" paragraph and the third row) lifts its title and drops the two pictures above it when the
lifted title leaves them no room; the first start's **Your games** keeps what must stand over its rows (a BIOS a system
can't start without, what in roms isn't read, the line about the selected row): where the page can't hold them the rows
close up to the short screen's pitch, then the line under the title goes, then the add-games paragraph gives up lines and
the gap under the title closes, and last the rows scroll in a window of at least three with the selected one in the middle
(Android's six rows in Large; a BIOS line that is only advice and the consoles give way first); **safe mode** shows the window of its five rows round the selected one, with a scroll
bar, when even the least row height leaves less room than they need.

**Cost.** Normal is the design to the pixel and costs one thread-local read per string. The glyph cache is keyed by
the size painted, so Normal and Large sit side by side: switching draws the new size's glyphs once (on the prewarm
thread, which starts again at the switch), nothing is thrown away or drawn twice. The manual lays its pages out again
for the new size (its layouts are kept per width and size).

**Checked by measuring, not by eye.** `POCKETUI_TEXT_SIZE=medium` or `large` overrides the setting for a snapshot, and
`POCKETUI_TEXT_BOXES=<file>` makes the text painter record where each string's ink went (`text::boxes`). The snapshot
writes one line for text that runs into another string or into a hint bar (`O`), for two strings on one line closer than
a space (`T`) and for text cut by the left or right edge of what it is painted into (`E`) or by the picture's own top or bottom edge (`V`: a heading half off the screen). `tests/text_size.rs` renders
every state of `tests/i18n-states.txt` in Large, English and German, and fails on any line. Pages mark what is covered
(a dialog, a sheet), covered by an overlay of their own (the letter an L2/R2 jump shows
over the list).

## Phones (Android)

pocket-ui for Android shows the handhelds' pages (the handheld view, `android/handheld`), on a phone too; the touch-first
phone pages (the Mobile view) were removed after 0.9. The player's touch pad and pause sheet keep their phone sizes
(`android/player/src`, docs/ANDROID-MVP.md).

## Small-panel presentation

On panels up to 720 px tall (except 1024×720 and wider, the Smart Pro's 1280×720, which is painted natively as a short
screen), compose the same supported layout on a logical canvas, then reduce the completed
0RGB frame (`scaled_layout`, `frame::Presenter::draw_scaled`). 640×480 uses 1280×960, 720×480 uses 1440×960,
and 720×720 uses 1440×1440 (every H700 panel is exactly halved). This keeps margins, shelves, panels, text and hit areas in one coordinate space;
page painters must not mix physical panel coordinates into their layout. `App::screen_size` returns logical dimensions.
The actual output wins over the profile, so a large HDMI output keeps its native layout. `pocket-core`'s game
rendering and touch mapping do not use this UI scaler.

Use a rounded four-pixel box average for exact 2:1 reduction and exact area coverage for fractional reductions.
Keep the canvas and coverage tables between frames, and reduce only when the UI already needs a frame. Text is
rasterised on the logical canvas with the rest of the page; there is no second text pass that could move glyphs away
from their measured layout. Normal and Large remain the player's text-size choices. Snapshots use the same
logical dimensions and reduction; their text-box findings describe the logical canvas before reduction.
By default (`POCKETUI_PAINT=scaled` and safe mode keep the reduction above) 640×480, 720×480 and 720×720 are
painted without the logical buffer: the same layout in the same logical coordinates, divided by 2 as it is painted ([dev/native-paint.md](dev/native-paint.md)); page painters
keep using `c.w`/`c.h` and canvas calls, never the buffer itself.
H700 scaled-layout measurements record JPEG inspection and performance limits.

## Layout (1240×1080, left aligned, 72 px margin)
```
 place (left, Dust)                    13:28  ((·  76 % (status corner, right, Dust)

 ┌────────────┐  Continue                          ← kicker (Body 28, Dust)
 │  the case's │  Chrono Trigger ★                  ← name, Title 67, two lines at most
 │  front with │  Last played 2 days ago            ← meta line(s), Body 28
 │  the cover  │  (a system: its fact sheet; Curator, Favourites: their covers)
 └────────────┘
 ┃┃ ┃┃┃┃▲┃┃┃┃┃┃┃┃┃ ┃┃┃┃┃┃     ┐▒   (plant)            ← spines standing on the board; the selected one lifted
 ▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀        ← the shelf board (walnut dark, oak light)
 (A) Play   (B) Back                                  ← hints, bottom left, Dust
```
- **Home:** Curator and Search, or Search, the Lens and Just Play on a new Pocket, the recent games (the last one is "Continue"), Favourites and the pinned rows,
  PC streaming, then the systems; a wider gap on the shelf where one group ends. Systems lead to that system's game
  shelf (same component). Home opens on Continue.
- **One visual language** (after the trailer showed lists of bars with a small
  cover beside a cabinet of tiny cases): every entry is a spine standing on the same board, the same light and the
  same baseline for all; only the case's shape changes, and heights differ only where the real media do. Games stand
  as their system's case (`media::Medium::of`), systems, Curator, Favourites, Search and PC streaming as plain
  DVD-size boxes in their colours with their names (a system's short name: "SNES").
- **Scale** (`app_cabinet.rs` `shelf_layout`): the tallest case (a DVD case, 120 template pixels) takes about two
  fifths of the room between the top line and the hints, in half steps so the pixel art stays even: three screen
  pixels a template pixel at 1080 lines (a DVD case 360 px, a SNES cartridge 66 px thick), 2.5 at 960, 1.5 at 720, one
  at 480. The same on every list of a screen, nearest pixel, never smoothed.
- **The shown case** (`show_k`): 1.4 times the size it had up to 0.5 (a player on a TrimUI Brick asked for larger
  covers, 17.11.2026), as far as the room above the row lets the largest case of that row: its height, half the room's
  width, and a quarter of the width left for the words when the case stands open with its game out beside it. One scale
  for the cases of a row, so they keep their real sizes to each other; a system's page of cartridge boxes gets the
  whole 1.4 on the 4:3 panels, Home with its DVD-size cases little or nothing. Never smaller than before, and no step
  under 8 % (a name a size smaller is not worth it). The old size was as large as the room lets the largest case of
  any kind, at most 45 % of the screen's width and six template pixels a pixel, in half steps. It is never cut:
  `shelf_tests` checks every medium and Home's mix at 1240x1080, 1920x1080, 1920x1152, 1280x960, 1440x960, 1440x1440,
  1280x800, 1280x720 and 1024x768 against the top line, the lifted spine, the hints and the words. The meta line is
  always whole (`meta_choice`, tests/meta_line.rs): one line where it fits; two where it doesn't, breaking at its first
  comma or " · " where both parts fit ("Game Boy Advance," over "played a year ago today"), never leaving a word alone,
  and starting a line higher where the name above it leaves that line free; else the short line with the same facts
  ("Super Nintendo · Completed · 3 days ago · 6 h", `meta_short`) on one line or two. Only a room narrower than any panel
  of ours would end it with "…". The cover is in the front's label (`media::front`); a game without one, a system (its console
  above its name) and the rest get a printed title card in the cover's place, never an empty hole. While a cover is
  still being read the label stays plain for a moment.
- **Spine titles** (`media::spine_with`, `spine_px`): the cover's main colour on the label (`media::cover_colors`, the
  system's colour without a cover), the title read top to bottom at the text size's size (Normal 30 px, Large 37 on a
  wide label at 1080 lines), never wider than the label with paper on both sides; a long title is made smaller, loses its
  "The" or shows the part of it that tells the game apart before it ends in "…" (`media::spine_fit`), nothing
  scrolls on a spine. Sizes are the ones the app paints anyway, so a spine made in a frame draws no letters of its own.
- **Where the shelf rests:** the selection keeps a fifth of the shelf beside it; the row glides (220 ms, Motion Off:
  jumps) and fades into the page where it goes on past an end. A row that fits stands still from the left; where it
  ends a bookend holds it up and a plant, lamp or cactus (`media::Prop`, the same for the same list) stands further
  along, so a system with three games is not an empty board.
- **On a wide screen** (1920x1080) the shelf stands in the 1440 px column in the middle, as Settings does
  (`app_column`): more spines in view than on the Mini V2, the same sizes. Android's handheld view gives it the
  whole width instead (the Odin's 1920x1080, a 20:9 phone turned; `app_column::shelf_fills_width`), margin to margin.
- **Status corner** (`src/status_corner.rs`): the top line's right end on Home (every look), the game card, console pages, the search and Curator's pages. The time (24 h), a Wi-Fi symbol only while
  connected (a fan of a wedge and two arcs, 45° to either side, drawn with the canvas, as big as the figures), the
  battery ("76 %", "76 %, charging"), 24 px apart, Body 28. A part that is not known is left out, not shown as a
  placeholder. The place at the left is cut short 32 px before the corner, and so is a note left of it ("Saves
  synced"), so longer words (another language) push it aside instead of running into it. Settings, its pages, the
  quick settings and the pause menu's pages, whose top line is a row of pills, show the same parts in a pill
  (`status_corner::Pill`: Body 30, Soft on the pill colour, 36 px inside); a heading left of it stops 24 px short of it.
- **Settings rows** have their value at the right in the row's colour: a switch its state ("On", "‹ Home ›" while
  selected), a page a short value and ">" ("Home >", "Shelf · Dark >", "332 games >"), or ">" alone where there is
  nothing to say or the value is still being looked up (`settings_values`). A value takes at most 440 px and the room
  the name leaves, and is cut with "…" past that; the ">" stays.
- **One rule for an empty or loading view**: never a blank box, never a placeholder that looks broken. A view with
  nothing to show is a calm picture (`ui_art`) + a heading saying what is missing + one sentence on how it gets filled
  ("No games here yet.", then the way); Kids Mode shows the same, large (the empty shelf, 3 times). A view that waits has
  words only when they say what is being done and for how long; a row whose data is not there yet (Curator before its
  index) is left out, with no tiles and no words.
- **Empty pages have a picture** (`src/ui_art.rs`, `assets/ui-art`, sources in its SOURCES.md): a small pixel
  vignette above the words, twice its pixels (once on a screen under 900 lines), its bottom 28 px above the heading's
  capitals; the words move down only as far as it needs (`ui_art::above_words`). An empty shelf with a plant (no
  games), a handheld under a blanket (nothing played), a camera with a blank photo (no screenshots), a magnifying glass
  by an empty box (no match; in search right of the words, the keyboard may take the room below), a market stall (an
  empty store), a radio asleep under a moon (no network: Wi-Fi, Tailscale, a store that can't be reached), a bell and
  an hourglass (a hotel's sign-in), an open blank notebook (no history), a star on a cushion (no favourites, in the
  Favourites panel). A loading page ("Getting ready…", "Loading…") has none; it says in a sentence what it is doing. Where a page has no room left the picture is left
  out, never the words. The same house style as the console pictures: one dark outline pixel, three or four tones a
  material, transparent, warm and muted; each picture is decoded the first time it is painted and kept (a vignette
  costs about 20 µs a frame).
- **Settings' categories have icons**: 16 x 16, one colour, painted twice their size in a row at the top of each category's list (the selected one in the text's colour and named, the others dimmed, L1 and R1 at the ends),
  so one picture fits dark and light, selected or not.
- **The handheld:** first start's welcome and About show the device pocket-ui runs on (`device::current()`, the Mini
  V2 where it isn't known), drawn in pixels with pocket-ui's shelf on its screen; About only where the room above the
  hints holds it. **pocket-ui's mark** (the cartridge with the four system stripes and a "p" on its label,
  `ui_art::Art::Logo`): on the welcome it stands beside the handheld on its bottom line at twice the handheld's pixel
  scale, so both are about as tall (`ui_art::above_words_row`); on About it sits before the version on the Version row,
  one pixel a pixel, where it clears the row's name. The boot screen shows the mark alone over the wordmark ([BOOT-SPLASH.md](BOOT-SPLASH.md)). The manual's Controls page shows the Mini V2 three or two times its pixels, every control named
  beside it: button names as the text's chips, "D-pad" and the sticks in the interface's language, the face buttons
  lettered as Settings › Controls › Buttons › Button layout has them (`manual::controls_picture`, from the line of
  `docs/user/controls.md` whose image line points at `pocket-ui:controls`).
- **Never a blank where a figure goes.** A preview, panel or side text that has nothing to show yet says so in words
  ("Nothing this week", "No PC paired"; a Curator row before its index shows no words rather than a placeholder that looks broken), and the Lens with nothing picked shows what it looks
  through ("332 games · 18 filters"). Split's panel shows the side text large, so it is never an empty slate.
- **Launch:** the label stays where it is and the rest of the shelf fades to black, then the game takes over.
  On return, the shelf comes back with the same spine pulled out.

## Motion (`src/motion.rs`, `src/app_motion.rs`)
Motion is there to make the device feel quicker, like the well-damped needle of a good amplifier: it shows
where something went, never makes anyone wait for it. Only in answer to input; nothing moves on its own, with
one exception: a selected title too long for its row scrolls (rest at least 1.5 s with an ellipsis, then about 1.7 × its font size in
pixels per second, `src/marquee.rs`). A single text layer travels to the end, pauses, and returns to the
full beginning once, then stays there until reselected. Its still pauses use timers, with no frames between. Changing selection or available width resets it; fitting titles also reset the selection key.

**Rules.**
- *Input first.* A press changes the state at once (selection, page, value); the animation is only a picture of
  the way there, worked out from the state on every frame. Pressing again mid-way retargets from wherever the
  picture is; nothing queues, nothing waits for an animation to end. No animation delays a game's start (the
  launch fade and the cabinet's cartridge belong to the start path, not to this module), a page or a press.
- *Ease-out, 100-200 ms.* A glide approaches its target exponentially (time constant 28 ms: a row settles in about
  150 ms, a five-row jump in about 200 ms), the most movement in the first frame. Values are taken for the moment
  the frame reaches the screen, one refresh after it is painted, so the first frame after a press already shows
  about 40 % of the move.
- *No frame without movement.* Every animation knows when it has settled and reports it to one signal
  (`motion::busy`), which `App::animating` asks; then the loop sleeps until the next input (idle CPU and
  wake-ups of the UI thread are the same as without motion). Animations draw at most once
  per 60 Hz refresh (`FRAME` in main.rs).
- *Calm.* Short distances (28 px for a page), fades rather than flights, no bounce, no overshoot, nothing that
  spins or zooms past its place.

**What moves.**
| Where | What | Time |
|---|---|---|
| Shelf look | the selected spine rises out of the row (the one before goes back), the case above the shelf turns from its spine to its front (`SHELF_TURN`); the shelf glides along under its faded ends, a spine at a time and five on L1/R1 | lift 120 ms, turn 220 ms, glide 220 ms |
| Split, Easy's plain list, Settings list | the pill / the system-coloured bar / the paper glides to the new row, the pill's width follows the name; a name and its value turn to the highlight's text colour as they come under it; the list scrolls under its edges | ~150 ms |
| Pages | a deeper page (a system's shelf, Settings and its pages, the console page) comes in from 28 px to the right and fades up from the page colour, its list rows one after another (16 ms apart, at most four steps); going back comes in from the left, all at once; the game card rises out of the selected case (the Shelf look) or label; the switcher fades in | 150 ms (+ up to 64 ms) |
| Curator, Search | Curator's list, the Lens, Echoes, Versions and the search are pages like the others (pushed in, popped back; sheets over the card or the list are not pages); their lists scroll smoothly under their edges (the Lens's values start at rest when another facet is picked), the selected row turns to paper at once | 150 ms |
| Letter jump (L2/R2) | the big letter shows, then fades out as one layer (box and letter together) over 220 ms; one frame is drawn after it has gone, so nothing faint stays behind | 700 ms in all |
| Hint bar | when the hints change at rest, the old ones fade out quickly while the new ones fade in; during a move (a step of the selection, a held key, a gliding list, another Cabinet shelf) the new ones come at once | 120 ms |
| Toasts, OSD | come down 20 px into place and fade in, fade out at the end; an OSD that is up stays put while its level changes | 150 ms |
| Switcher | the row of screens slides (retargeted mid-slide) | ~200 ms |
| Cabinet | case pull/push and shelf scroll as before (`cabinet.rs`), and they follow the Motion setting | 160-240 ms |
| Split's preview | after 2.5 s on a game the box art fades to its screenshot, 3.5 s later to its title screen, and round again (`picture_cycle`); a fade is not movement, so Reduced keeps it, Off keeps the box art still | 400 ms |
| Appearance | dark ↔ light crossfade as before; Off switches at once | 600 ms |

**Settings → Look → Motion** (R1): **Full**; **Reduced**, only fades (pages fade in without sliding, glides and
the pull-out jump, toasts fade); **Off**, everything at once. Saved as `"motion"` in settings.json.

**How a page transition is painted.** No second picture is kept: the old page is gone with the press and the new
page is painted complete in the first frame; the transition then shifts and fades the finished frame towards the
page colour (taken from the frame's right edge), row by row for a list (the painters register their rows). The
fade is branch-free and works on two channels at once, so the compiler vectorises it; a stretch of a line that is
nothing but the page colour is only read, never written (it would come out the same), which is most of a page; a full
frame is a fraction of the paint time. Toasts and the hint bar use `motion::layer` (keep the area, paint, mix), whose cost is their
area: the hint bar's fade mixes only from the left end of the longer of its two pills, with two channels per multiply
(`motion::blend`, within a step of `gfx::mix`).

**Measuring.** `POCKETUI_FRAME_LOG=1` logs "press to frame" for every button press (the time from the event
to the frame that shows it) and, when an animation ends, the paint time of its frames by kind (page
transition, glide, other). `POCKETUI_MOTION_SCALE=10` slows every animation of this module ten times down, for
frame sequences on the virtual device (grim is slower than a frame).

## Game switcher (`src/switcher.rs`)
SELECT on the shelf, HOME + SELECT in a game. A row of screens rather than spines: each recent game
is shown as the picture it was left at, in a dark bezel like the handheld's own screen (4:3 box,
760 × 570, neighbours 34 % smaller and dimmed, peeking in at the edges). The selected picture,
shrunk to 16 × 12 and stretched back with bilinear filtering, lights the background as a soft glow,
darkened 70–92 % from top to bottom so the title stays readable. Title 67 px, meta 28 px, one dot per
game, pills in the minimal launcher style for the heading, status and hints. A game without a picture gets a title card in
its system colour. Slides with an ease-out glide (about 200 ms), retargeted from where it is when pressed again. Favourites: a gold star after the name (`#F2C14E` on dark,
`#B07A12` on the paper label), and a "Favourites" row on Home in amber `#D39A2C`.

## Game pictures (`src/game_pictures.rs`, `src/picture_cycle.rs`, `src/picture_loader.rs`, `src/app_pictures.rs`)
The shelf's second and third picture of a game, the collection's screenshot ("In the game") and title screen. Calm
and rare: they never add a frame, a row or a badge to a list.
- **Split's preview** is the only place that changes by itself: box art alone for 2.5 s, then each picture holds
  3.5 s, 400 ms of it a crossfade, and round again. Selecting another game starts over from its box art. A crossfade
  between two shapes (a portrait box, a landscape screenshot) mixes each picture with the panel colour where the other
  is not, so nothing of the old one stays. Motion Off draws no cycle at all (the box art, still); Reduced keeps the
  fade. The cycle is a function of the time since the selection came to rest (`picture_cycle::step`), evaluated per
  frame; nothing runs between changes but one wake-up (`about_to_wait`), and nothing is read while the selection moves
  (pictures are looked for 400 ms after it rests).
- **The game card** shows them under the two columns of facts, side by side in 220 px high boxes with their name in
  Dust 28 above ("In the game", "Title screen"); a missing one is simply not there, with no heading and no gap. While a
  picture is still being decoded its place is a plain spine-coloured tile of the final size (the size comes from the
  PNG header), so nothing moves when it arrives.
- **Never an empty frame.** A game without a screenshot cycles nothing and shows its box art; without box art but
  with a screenshot it shows the screenshot; with nothing, the console and the count as before. "Box art"
  or "Off" (Settings → Games → Box art & downloads → Pictures) hides them all.
- **Cost.** PNGs are decoded and scaled on one loader thread into the box art's image cache (16 pictures at most),
  never on the UI thread; the files are stat'ed by their 24-byte header once.

## Home panels (`src/home_panel.rs`, `src/app_home_panel.rs`)
Where a game's label has its box art, the rows that are not one game show games too, so no pulled-out label is an
empty field. The same 176 px box at the label's right end (at most 600 px wide), and Split's panel (260 px high,
centred).
- **Curator**: "Your library by feel" over the name in the place of "Continue" (Body 28, label Dust), the day's pick
  as a cover with "Today" under it, and a fan of up to three of the games waiting, "4 to rediscover" under it (Body
  21, label Dust: a short note beside larger text). The fan's covers stand a little lower and behind each other, the
  ones behind mixed a third towards the paper. The line under the name names the pick and why; it loses its last
  " · " parts before a word is cut, and the fan gives way before the reason does.
- **Favourites, pinned smart shelves and stickers**: the first games' covers side by side, 112 px slots 12 apart,
  each standing on the box's foot as a case stands on a shelf (a landscape SNES cover is short, a DVD tall), in the
  list's order. No caption: the line under the name says how many.
- **A game without box art** is a printed title card, as on the shelf: the spine colour with the system's stripe on
  top, the system's short name small (Body 21 Dust) over the name (Title 24 Chalk, centred, two lines), in whole words,
  at the design's size in every text size (it is a picture). Where the tile is too narrow for the name in whole words
  (1024x768), the system's name alone, never a word cut to "Ne…". The console name tries one smaller size and the existing narrow face before a common short name; the tile keeps its fixed size. A cover being decoded is a faint tile (the page mixed 40 % towards label Dust); before Curator's index
  three of them stand where the covers will be, with no words. An empty list says in words how to fill it.
- **Calm**: nothing moves but the label's own pull; covers come from the image cache and the picture loader's thread
  only, so a panel never decodes on the UI thread. The Cabinet has its own: Favourites are cases on their shelf.

## Game card (`src/game_card.rs`)
X on a game. The game stays a pulled-out paper label (300 px, its system's stripe, title starting at 67 or 50, box art at the right end, the player's status and time at its foot); everything under it is Chalk
and Dust on black in two columns, "About the game" (facts, label column in Dust) and "Your game" (status,
time, note), then the description and "More by …" / "Other games in …" as ordinary spines, each part under a
heading in Title 37 Dust. Only that part
scrolls (up/down, L1/R1), with a 4 px bar on the right and a 36 px fade where text runs under an edge.
The status picker is a short shelf of five spines on a black sheet over the darkened card; the selected
one is paper. Under them, a little apart, the **My rating** spine: a star where the statuses have their marks and five
stars at its right end (Left / Right change them). On the card the rating is a row of "Your game": five small stars,
the given ones in the text colour, the others a dim mix of Dust and the page; never gold, which is the Favourites star.
A card opened by X on Just Play has one line over its columns, "Just Play" in Dust and the reason in amber (the colour of
the card's suggestions). Status marks are drawn, not glyphs: a dot (Playing), two bars (Paused), a tick (Completed),
a dash (Dropped), a thin ring for Not started in the picker only; on the shelf they sit at the spine's
right end in Dust. The one colour outside the stripes is the amber of Favourites, for the "Playing? Press Y"
suggestion. Credits are Dust 21 under what they credit ("Text: Wikipedia, …", "Facts: Wikidata, CC0").

### Info page (`src/game_info.rs`)
X on a game in the Split look (Shelf and Cabinet keep the box: the collector's looks). One
screen, Chalk and Dust on the page: the cover at the left in the room `game_info::cover_room` gives it (a printed
title card with the console when there is none, the label's lift shadow in Light), the player's lines under it (the
status with its mark across the column, then Played, Last, Rating, Unlocked, a port's Speed and notes, a note), the
text column beside the cover or the player's lines, whichever is wider. In it the title starts at Title 50, with up to three main/subtitle lines fitted inside its fixed band, then system · year in Dust (and "Favourite" in amber), the facts one line each with their keys in Dust, and the
description below them. Facts and description share the scroll area below the fixed title/year (up/down, L1/R1), with the card's 36 px fade and 4 px bar. A picked fact scrolls into view. The data is the box back's (`CardData`, `game_box::about` for the description and its credit). Narrower than
900 px the cover goes on top and the player's lines under the facts. Hints: A Play, B Back, Y Status, START Game options,
SELECT Details (the full page; SELECT there comes back). Snapshots: `info:<look>:<system>:<name>`.

## Console page (`src/console_page.rs`)
X on a system with a fact sheet (`assets/data/consoles.json`). Built like the game card, without the paper label:
the system's stripe runs down the whole left edge, the console's name is Title 67 with the fact sheet's headline
under it, and the rest is Chalk and Dust in two columns. Left: the summary, **Timeline** (release per region, written
out as dates, then Discontinued with its note in Dust 21, then Sold), **On this Pocket** (games and the last one
played, time, emulator, BIOS). Right: the console's picture on a box of its colour (none when there is no picture),
**Hardware**, **Launch price**. Under both, across the page: **Family** and the note on the **Sales figure**.
Headings are Title 37. Only the part under the headline scrolls, with the card's fade and bar. The page takes the
Split look's page colour in Split and the plain page elsewhere. The publishers of the sources are named at the
bottom right in Dust 21; Y lists every source. Under a selected system the Split look shows the headline and up to
six label/value rows (46 px apart, values at 28 px, 24 px if that is what fits); rows the room can't take go by
importance (Inside first, Released last).

## Credits & links (`src/credits_page.rs`)
X on a console page. The console page's frame (stripe down the left edge, the status corner at the top right, hints at the
bottom left), "Credits & links" in Title 67 with the console's name under it in the quiet colour, then one scrolling
column: our two-sentence note in Chalk 28, and **People**, **Made by**, **Chips**, **Family**, **Best-selling game**,
**By the makers, in your library** as Title 37 headings with label/value rows (labels in Dust, a 300 px column). The
links are spines as on the game card (64 px, 8 apart, the target's stripe, its relation or shared chip in Dust 21 at the
right end) that turn to paper when selected, each group introduced by a line of Dust 21 ("On this Pocket"). There is
always a selected link while one is on screen: up/down go from link to link and scroll past the text between them, a
link is scrolled clear of the 36 px fades. "Facts: Wikidata (CC0), Wikipedia · summaries written for pocket-ui" in
Dust 21 at the bottom right. No toggle in Settings: the page only exists behind X, and the console page gains one
hint ("X Credits").

## Finding a game (`src/app_search.rs`, `src/search.rs`, `src/search_page.rs`, `src/letters.rs`)
**Search** is the row of Home above Continue in the list looks (under Curator's, which is on top since 2026-10-26), a
plain spine ("All games" at its right end); Home opens on Continue, so Search is one press up and nothing moved for
the player who doesn't use it. The Cabinet
has no row for it: Up on its top shelf opens it. The shelf counter says so there, "▲ Search  1 / 7" in Dust 24
("▲ Search" alone with one shelf; the "▲" it draws for the shelf above anyway).

**SELECT** opens the search from every shelf in every look (`select_key`: a tap, counted on release; held for half a
second SELECT opens Recent games instead, while it is still down; with another button it is a modifier and opens
nothing). Every shelf's bar names it, "SELECT Search", right after X Details. Without games on the card (and in Kids
Mode) SELECT keeps opening Recent games and the bar says that. The search opens on the keyboard with the last query
typed and its games listed (`Recent::last`, saved in `search.json` when the search closes or starts a game); the query
is marked like selected text (a tint of the ink under the letters, no caret after it), the first letter typed replaces it and B clears it at once ("B Clear"). SELECT closes the
search again from the keyboard and from the results, whatever is typed ("SELECT Close"); R2 switches between the shelf's
games and all of RomM's ("R2 All RomM"), only where there are some to switch to.

The search screen is built from the shelf's own parts. "Search" in Dust 28 where a list's title goes, the query
in Title 50 on a paper field (the label: this is what is being worked on) with an ink caret, the count of games
found at its right end in label Dust ("3 close matches" when a typo in the first letter had to be forgiven to find
anything). Under it the results as spines (88 px while typing, four of them over the
keyboard; 100 px when the keyboard has stepped aside): the system's stripe, the cover in a 72/84 px box (a tile in
the system's colour, darkened towards the spine, with the first letter, while there is none or it is still being
read), the name in Title 37, and the system as a badge at the right end: a pill in the keycap colour with a dot of
the stripe colour and the short name in Body 21. In the list, the selected result is paper like a pulled-out
label, with the label's lift shadow in Light. The keyboard is the setup keyboard's grid (spine keys, the selected
one paper), shorter (66 px keys) and without Shift and symbols: Space, Delete and Results on the last row. With
nothing typed the list is "Recent searches" (Dust 28) over plain 60 px spines, or two lines saying what can be
typed; nothing found is said in words ("No game matches “xyz”", Title 37, and a Dust line), not as an empty list.

**The letter of a jump** (L2/R2) is a 260 px square with 44 px corners in the middle of the screen, the inverse
of the page (text colour, `pal().text`, at 94 %; the letter in the page colour, Title 200), like the selected
row of the plain list: it reads over spines, labels and cases alike. It stays 700 ms after the last jump and
fades over the last 220 ms; nothing else moves.

## Appearance: dark and light (`src/palette.rs`, `src/appearance.rs`)
Settings → Look → Appearance (Y on the look page): Dark (default; the AMOLED's black pixels are off, so it is the battery-friendly one),
Light, or Automatic. Light is warm paper, not white: the same restraint, the polarity turned around. The
pulled-out label stays the brightest sheet; on the paper page it lifts off with a 6 px soft shadow (the label
alone would be only 1.1:1 against the page), and pickers get a paper sheet with a hairline edge.

| Token | Dark | Light | Use |
|---|---|---|---|
| void | `#000000` | `#F3EFE7` | page |
| spine | `#1F1F22` | `#E6E1D6` | unselected spine, row, tile |
| label | `#ECE9E1` | `#FFFDF8` | pulled-out label, selected row |
| ink | `#151515` | `#1A1916` | text on the label |
| chalk | `#D9D6CE` | `#2B2925` | text on the page |
| dust | `#8A877F` | `#625E56` | secondary text, hints |
| label_dust | `#5A5852` | `#5F5B53` | secondary text on the label |
| keycap | `#2A2A2E` | `#DCD6CA` | hint key caps |
| alert / on_alert | `#E0705C` / `#151515` | `#A63A28` / `#FFFDF8` | errors; text on an alert band (a row asking to confirm) |
| text / quiet / soft | `#FFFFFF` / `#AAA79F` / `#D2CEC6` | `#1F1D1A` / `#57534C` / `#3C3A35` | Settings-style lists, pills |
| pill / chip | `#272523` / `#938E85` | `#E3DED3` / `#5E5A53` | status and hint pills, their key chips, scroll bars, panels |
| band / select | `#77736B` / `#ECE9E1` | `#CFC8BA` / `#FFFDF8` | select: the selected row of the Settings-style lists (the label's paper); band: a slider's track on it |
| amber / star | `#D39A2C` / `#F2C14E` | `#8F5E0C` / `#B07A12` | Favourites, "Playing? Press Y", stars |
| split_bg / split_dim | `#12161B` / `#AAB3BD` | `#ECE7DD` / `#58544D` | Split look |

System stripes, cover art and console pictures are the same in both (the pictures' dark outlines read well on
paper; checked for every console on page, spine and label). Washes that went towards black (Split's panel, the switcher's glow, dimmed neighbours, the game card's scroll fade and the scrim
under pickers) go towards the page colour instead. `palette::tests` require WCAG AA (4.5:1) for every text/background
pair the palette is used for, in both appearances and without exceptions (a new token for text, or for something text
sits on, goes into that list). Dark had four pairs below it until 2026-10-24: Dust on a spine and on Split's page (3.5 and
3.9:1: the count at a spine's end, Curator's rows, Split's top line), the white value on the Settings band (3.3:1) and the key letters on
the hint chips (3.8:1). Dust went from `#77746D` to `#8A877F` (the Pixel Path strip's grey; 4.6:1 on a spine, 5.9:1
on black), the band from `#8A8F96` to `#71757B` (4.6:1) and the chip from `#7F7F7F` to `#8F8F8F` (4.7:1); the
rest of Dark is as it was. Light needed nothing but `on_alert` (ink on its red was 2.7:1). On 2026-10-29 Dark's
neutrals turned warm at the same contrast (see [Design language](#design-language)): the band `#77736B` (4.7:1 under
white), the chip `#938E85` (4.7:1 under the pill's letters), the pill `#272523`, its text `#D2CEC6`, and the
selected name's pill is the label's paper `#ECE9E1` instead of a bluish white.
Key caps (`kit::key_cap`, every hint key, Settings' L1/R1, the manual's chips) always have light letters on a darker
cap, at least 4.5:1 (`kit::cap_colours`): where a page asks for the light chip with the pill's dark letters (the dark
appearance), the cap becomes the lightest mix of the two that holds 4.5:1 under the page's text colour. Thin dark pixel
letters on a light cap vanished on the TrimUI Brick's bright panel (blank white L1/R1 in Retro, pale MENU/START,
17.11.2026); `kit::tests::every_key_cap_has_light_letters_that_stand_out_from_it` checks every set of colours, Retro's
too, dark and light.

**Which surfaces follow the appearance:** every full screen of pocket-ui: the six looks (Cabinet turns from
walnut on black to light oak on paper, same grain and shading; its spines, cases and brass name cards stay),
game lists, the search and the letter of a jump, the game card and its pickers, the switcher (also over a game: it covers the screen), Settings and its pages (Battery,
Updates, About, Store, Sync, Manual), quick settings and Time, the first start. **Which stay dark in both:**
what is drawn over the game or over another screen: the pause menu and its pages (`palette::scoped(0, …)`),
the power menu panel, the volume/brightness OSD, notices and toasts, the "Saving…" message pill, and everything
pocket-core draws (it never sets an appearance). The switcher's screen bezel stays dark too: it is the
handheld's own screen.

**Theme** (Settings → Look → Theme, `palette::Colours`, shared identically across Barlow and Retro; the row was called Colours until 0.9.1, settings.json keeps `"colours"` and migrates legacy `"warm"` and `"retro_colours"`): **Cocoa** is the default (the table above in Barlow, dark chocolate with tangerine focus in Retro).
Ten more colour sets give every token a dark and a light value of their own, named after a feeling, not a product: **Pea** (classic four-green monochrome handheld screen, tuned for both Barlow and Retro), **OLED Black** (true `#000000` black with warm ivory ink and amber accents), **Indigo Cube** (indigo page and surfaces, lavender paper, a lilac accent), **Grey Brick** (a grey handheld's plastic, its dark green for the chips, the band and the accent), **Green X** (green on near-black: the label itself bright green with dark ink; on paper, white with deep green), **Blue Station** (cool grey plastic with a deep blue). Four soft colour themes follow: **Rose** (dusty pink and cream), **Berry** (deep crimson on blush paper), **Lagoon** (sea turquoise on mint paper) and **Honey** (golden ochre on buttery paper); each keeps the page low in glare and carries one hue through the band, chips, accents and the Cabinet's stain, plate and slot light. Each console set also gets a dedicated Retro selection bar in dark and light so Retro's flat bar pops cleanly on the page. A set tints the
selection (label, band, select), frames and key caps (keycap, chip, pill), accents (amber, star) and the page and its
surfaces, and in the Cabinet the wood (stained towards the set's colour with its grain and shading kept), the name
plates (holder, card, ink) and the slot's light; covers, case art, console pictures and system stripes keep their own.
Each set passes the same 4.5:1 test in both styles and both appearances, its plates too, and has a page colour of its own. The
overlays over a game stay dark (following Retro's dark scheme while Retro is on).

**Era themes** (`palette::Colours::era`, `src/era_room.rs`; 0.9: the **80s**, **90s** and **2000s**): a set that
also changes the room. Behind the Cabinet and the Shelf look a wall is painted once into a picture (`era_room::wall`,
kept in `CabinetUi::backdrop` per size, board line, page and room light) and copied where the plain page colour was
filled: plaster with a gradient and fine grain above a moulded rail, a lower wall of panels (a 128 px PixelLab texture,
mirrored at its edges) down to the board, soft shadows, all quantised with a 4x4 Bayer dither. The rail sits near the
showcase's top in the Cabinet and under the shown case in the Shelf look, never at a fixed line; the plaster behind the
header stays calm (a test holds neighbouring blocks within 12 steps). In the Shelf look the band behind the spines is one
colour a row, so its scrolling tiles start as the wall and stay opaque. The room's lamp stands on the top board left of the console (`era_lamp_spot`, placed after the TV; when
that place changes the frame is painted once more), its light and a glow behind the TV baked into the wall
(`era_room::light`, dithered, fading out up the plaster); the room's other pieces (`media::Prop::beside_in`) stand where
the plant, the lamp or the cactus would. The wall is copied as the screen's buffer once painted (one copy per frame,
replacing the plain fill). `era_cabinet_taken` gives the room's pieces as rects for the seasons' placement to keep clear of. The 2000s cabinet is brushed aluminium
(`era_room::metal` in `cabinet_art::wood`, its grain run across instead of up).
Retro and Barlow share the active theme and room, so switching Style keeps the room in place. The TV keeps following each console's era.

**Night Express** paints a mountain railway into the cached backdrop. The art grid is four canvas pixels
in either style, two physical pixels on half-size panels. The locomotive stays at its original scale.
Shelf keeps a strip of window above a fabric blind and uses uniform rows behind the scrolling spines.
The station clock uses the status corner's minute and time zone. Its hands update independently of the backdrop.

**Firefly** shares the room cache. Its lake (`src/era_room/firefly.rs`) fills the view above the cherry sill.
The sky fades into the page behind the header. A veil follows the width of the Shelf caption so a short game
name leaves the cabin in full colour. Dark shows a crescent moon and amber windows, Light a sunny morning.
The Cabinet, lower desk and tour previews use the same lantern. Its flame lights the wall and desk in Dark.
In Light the unlit glass keeps the same footprint and casts no glow. Both scenes are still and need no timer.

**Automatic** is light from 07:00 to 20:00 local time (`localtime_r`, so the zone from the first start), fixed
times rather than a sunrise guess from a zone name. It looks at the clock every 30 s and switches only after
8 s without input (or at once, unseen, while a game hides the menus). The change crossfades over 600 ms by
painting the frame in both palettes and mixing the pictures. `POCKETUI_CLOCK_SHIFT=<seconds>` moves the clock
it reads, to try it on the virtual device.
## Cabinet look (`src/cabinet.rs`, `src/cabinet_art.rs`, `src/media.rs`, `src/app_cabinet.rs`)
The physical idea taken literally: a dark walnut cabinet, one shelf per system (the recent games on top,
then Favourites), every game standing in its real case.

### Media (`src/media.rs`, `assets/media`)
**Shelf and Cabinet always show cases** (0.1.4): never a bare cartridge. Twenty-one kinds of case, one
pixel-art template each (spine and front, `assets/media/<kind>-spine.png`, `-front.png`), shared by the Cabinet and the
Shelf look (`Medium::of`):
- **Own cases for the popular systems:** the cardboard boxes of the Super Nintendo / Super Famicom, the Nintendo 64 (both
  lie wide and stand on their short side on the shelf, as collectors keep them: the spine is 184 mm long), the NES /
  Famicom (standing), the Game Boy / Color and the Game Boy Advance; the Mega Drive's clamshell, the thin PlayStation
  jewel case, the light Dreamcast case (also Saturn and Mega-CD), the tall black PS2 case, the GameCube's, the white Wii
  case, the PSP's UMD case, the DS case, the original Xbox's black case with its green band. Kept because they already
  look right: the Master System's and Game Gear's case with the white grid, the 3DS case, the Vita case with its blue
  band; a plain DVD case stays for Curator's boxes.
- **One generic pocket-ui case for every other system** (`Medium::is_generic`): warm dark plastic, the
  cover in a clear sleeve, a band at the top of the front in the system's colour with its console picture and short name
  (`media::system_band`; the band alone on the spine). One size per kind of medium: a cartridge system's
  (`GenericCart`, 130 × 180 mm, a generic cartridge inside), a disc system's (`GenericDisc`, DVD size, a disc inside),
  and one for what comes on no medium (`GenericDigital`, 105 × 136 mm, a memory card inside: Ports, PICO-8, TIC-80,
  ScummVM, OpenBOR, WiiWare, PSP minis…, `media::is_digital`).
- **The plastic cases from photos** (0.1.4, `assets/media/case/SOURCES.md`): the PS1 jewel case, the PS2, GameCube,
  Wii, Xbox, DS, 3DS and PSP cases, the Dreamcast / Saturn case and pocket-ui's own generic cases are PixelLab conversions
  of public-domain / CC0 photos (a CD jewel case, a DVD case, Evan Amos's Wii case; Commons has none of a GameCube,
  Xbox, PSP, DS or 3DS case, so those are the DVD and Wii case fitted to their own size and plastic), at twice the
  template size (`Template::res`), the cover's and title's places one flat grey (`case/<kind>.json`). A cover of
  another shape (a European Saturn cover) is fitted whole. A DS or 3DS insert may trim up to
  `cabinet_art::CASE_TRIM` of its longer side only through a plain scan border. The rest of the insert takes
  the cover's own edge colour (`cover_fit_case`). The cardboard boxes, the Mega Drive's
  and the Master System's cases are still drawn (`draw_media.py`). The table is printed by
  `assets/media/case/tools/table.py`.
- **What is inside** (`media::Game`, `assets/media/game/<kind>.png`): every cartridge and game card is made from a
  photo of the real thing (Evan Amos and other public-domain / CC0 photos on Wikimedia Commons, listed with their URLs
  in `assets/media/game/SOURCES.md`), logos and lettering painted out, converted with PixelLab `image-to-pixelart`
  (2–3 variants each, the closest to the photo kept; drawn cartridges did not read
  like the originals): the Super Famicom / PAL and the US SNES cartridge (`Game::of` picks the US one for a game whose
  file says USA or Canada), N64, NES, Game Boy, Game Boy Color, GBA, the DS card, Mega Drive, Master System, Game Gear,
  the PC Engine HuCard, and a neutral cartridge for every other cartridge system (grey, taking the system's plastic).
  No public-domain photo exists of a 3DS card, a Neo Geo Pocket, WonderSwan or Lynx cartridge: those use the DS card and
  the neutral cartridge. The label area of each picture is one flat grey (its bounding rectangle in `<kind>.json`; only
  that grey is printed on, so a label's rounded corners stay plastic); the cover is
  fitted whole inside that shape. The spare paper takes the cover colour. Without a cover the title is written to fit
  (`label_title`: smaller, up to three lines, without the subtitle, only then "…"). Discs and UMDs are printed (below);
  the memory card of the digital systems is still drawn. The table in `src/media.rs` is printed by
  `assets/media/game/tools/table.py`.
- **The game's own label** (0.8, `src/real_label.rs`, `media::game_pic_labelled`, `media::disc_pic_labelled`): where
  ScreenScraper's run has brought the game's label ([SCREENSCRAPER.md](SCREENSCRAPER.md): the flat label scan,
  `support-texture`, else the photo of the whole cartridge, `support-2D`, its label cut where the template has it; for a
  disc its photo, else its scan), the cartridge, card or disc carries the real label in place of the cover's art, in the
  game box, on the way into the console (the rig maps the whole picture onto its slot, so the label lies in the
  slot's perspective: on the Mega Drive's front as it goes in from above, on the NES cartridge's top as it lies flat)
  and wherever else the medium is drawn. It keeps its own full colours (owner 26.11.2026: a muted, posterised label
  looked paler than the cover's art it replaced) and is made `media::LABEL_DETAIL` times finer than the template, so it
  is scaled down to the screen sharp, from the picture itself. The full label scan sits in the middle on its own edge
  colour at its original proportions. A disc's face is cut by the disc's own circles: the print between its hub and its rim, the
  hole and the clear hub as the template has them, no title written on it. Every physical medium (including DS and 3DS
  game cards, Mega Drive cartridges, and PSP UMD labels inside their plastic caddy) uses its scraped `support-texture`
  or `support-2D` label when available and falls back cleanly to the cover art when absent; only the digital memory card
  has no physical label. For 3DS `support-2D` photos that include the right-hand cartridge tab, the extra right width is
  trimmed before cropping the sticker area so the label sits cleanly inside the card recess. Made on the `real-labels`
  thread the first time a frame asks (`real_label::Labels`), sampled straight at the size it is used at (a huge picture
  costs no more memory than its label); a frame is asked for when it is there (`UserEvent::RealLabel`). The cover stands
  in until then, a game without one is looked for again after `real_label::MISSING_AGAIN`, at most `real_label::KEEP`
  labels stay made, and a ScreenScraper run that brought pictures makes them again (`covers_changed`).
- **Printed discs** (0.1.5, `media::DiscKind`, `media::disc_pic`, `assets/media/disc/<kind>.png`): a disc or a UMD shows
  its label side printed like a real one. Each system has its own disc template, a PixelLab `image-to-pixelart`
  conversion of a public-domain photo of a disc (`assets/media/disc/SOURCES.md`; the libretro collection has no disc
  art, ScreenScraper needs an account), every logo and the publisher's print painted out, its hub and rim kept: the
  PlayStation, PS2, GameCube (the 8 cm mini disc, `Game::MiniDisc`), Wii, Dreamcast, Saturn, Xbox, a plain CD for every
  other disc system, and the UMD's shell. Its print is one flat magenta (`#FF00FF`) that the code finds. The cover's art
  sits above or beside the hub, with all four corners inside the printable circle (`media::disc_cover`).
  The UMD uses the full circle inside its shell. A clean ring at the
  rim carries the title along its lower arc, upright (`ring_title`; only from 12 px type, smaller the ring stays plain).
  The ring is the system's own where it has one: the PlayStation's black disc showing past its label, the PS2's blue, the Dreamcast's
  silver GD-ROM area with its line, the Wii's white disc, the dark rims of Saturn and Xbox labels; the others take the
  cover's colour darkened. No cover: the print in the cover's colour with the title above the hole (a UMD: on its
  label), none where it would be under 14 px. The disc is composed at the size it is shown, not scaled up from the template's pixels: a disc's hub rings and rim come from the template's colours by distance from its middle (`DiscTemplate::profile`), a UMD's shell is sampled between its pixels, and the rim, the hole, the print's edges and the ring are anti-aliased circles, so it is as smooth as the case beside it; the launch scales it smoothly (`Pic::scaled_smooth`). It is made once per case and size (`App::box_game`, warmed with the
  box; the launch's first frame) from the cover already on the case's front, so nothing is decoded on the UI thread;
  the templates are decoded on the cabinet's reader thread (`media::warm_one`) once the first picture is there. The launch scales the made disc on its way
  to the drive, as a cartridge's picture; over the drive a GameCube disc and a UMD keep their size to a 12 cm one.
- **Real sizes, one scale**: every case is drawn from the real thing's millimetres at 0.63 template
  pixels a millimetre (a DVD case's 190 mm is 120 px; `Medium::mm`, `Game::mm`), so a GBA box stands lower than a Game
  Boy box, a jewel case is wider than tall, a PS2 case tall. What is inside keeps its real size to its case
  (`Game::size_beside`): a SNES cartridge nearly fills its box, a DS card is small in its case, never under 48 screen
  pixels high (`media::GAME_MIN`) so its label still shows on 640 × 480. Spines alone are thicker than life, so a title
  fits. The case out of the shelf is shown at one scale for all, the one the largest case needs to fit the room
  (`show_k`, `show_scale`), never under 0.6 of a case's own (`SHOW_LEAST`): a GBA box comes out smaller than a PS2 case.

| Case (W × H mm) | template px | Inside (W × H mm) |
|---|---|---|
| SNES box 184 × 133, N64 box 184 × 130 (spines 184 long) | 116 × 84 / 82 | Super Famicom / PAL cartridge 130 × 86, US SNES 130 × 84, N64 cartridge 116 × 75 |
| NES box 133 × 184 | 84 × 116 | NES cartridge 120 × 133 |
| Game Boy box 120 × 128, GBA box 118 × 118 | 76 × 81, 74 × 74 | GB cartridge 57 × 65, GBA cartridge 57 × 35 |
| Mega Drive / Master System case 135 × 190 | 85 × 120 | MD cartridge 112 × 84, Master System 108 × 69, Game Gear 68 × 68, HuCard 54 × 85, neutral cartridge 80 × 100 |
| PS1 jewel case 142 × 125, Dreamcast case 142 × 127 | 90 × 79 / 80 | disc Ø 120 |
| PS2 / Wii / Xbox / generic disc case 135 × 190, GameCube 135 × 184 | 85 × 120 / 116 | disc Ø 120, GameCube disc Ø 80 |
| PSP UMD case 104 × 175 | 66 × 110 | UMD 64 × 65 |
| DS / 3DS case 125 × 137, Vita / generic digital case 105 × 136 | 79 × 86, 66 × 86 | game card 35 × 33, memory card 24 × 32 |
| generic cartridge box 130 × 180 | 82 × 113 | neutral cartridge 80 × 100 |
- **Drawn, not generated.** The templates come from `assets/media/tools/draw_media.py` (plain shapes, no logo or
  lettering; it prints the table of label rectangles that `media.rs` keeps). PixelLab was tried for them first (bitforge
  and pixflux with the drawn shape as init image, the console pictures as style): it either returned the drawing
  unchanged or invented consoles, so the media are drawn by the script and only the props are PixelLab's.
- **One template pixel is 2.5 screen pixels** on the Cabinet's shelf (`media::SHELF_SCALE`; it was two until
  2026-10-28, when a cabinet of a few games looked empty), the Shelf look's own scale on its shelf; scaled by nearest
  pixel, so they stay pixel art.
  A cardboard box's front is its printed cover edge to edge: one pixel of card round it (`card_edge`), the tuck flap's
  fold and rubbed corners over the cover (`box_wear`). Its spine carries its system's printed band, the same on every box of
  the system (`spine_print`); the Super Nintendo's, Game Boy's and Game Boy Advance's spine under it is in the cover's
  colour (taken without the system's printed strip; printed white and grey on every box as the real ones, they made a
  shelf a white or grey wall, on the R36S), the NES's box black; a US Nintendo 64 box's spine is
  its own art, so it is printed in its cover's colour (taken without the cover's red strip) with the red block and its
  white logo square at the top (`n64_badge`, no logo; after the real boxes); the
  cartridges inside take their system's plastic (`cabinet_art::plastic`: Game Boy grey, GBA indigo-grey, N64
  charcoal…); cases are drawn in their own colours. Every template pixel is solid or empty (the decoder reads
  half-transparent as empty).
- **Sizes** are the real ones (above; in the Cabinet: GBA box 185 px high, PS1 198, Game Boy 203, DS 215, UMD 275,
  NES / SNES / N64 290, GameCube 290, Mega Drive, PS2 and Wii 300); thicknesses are exaggerated so a title fits (33 px for
  the thin jewel case, 60 for a SNES box). Each case stands at its own size, all on the board (one baseline); a shelf
  is as tall as its tallest case.
- **Spines** (`media::spine`): the template, the label in the cover's main colour with a thin printed edge, the title
  read top to bottom in ink or chalk by the colour's brightness, as large as the label takes up to 37 px (28 on a Game
  Boy Advance box, 24 on the thin jewel case; it was 21 to 24, too small at arm's length). A long title is never cut
  while there is another way (`media::spine_fit`, trailer frames of 2026-10-29: "Advance…", "Donkey Kon…"): a little
  smaller (seven tenths of its size); on two lines across a thick spine, a subtitle on a line of its own without its
  dash ("Prince of Persia" over "The Sands of Time"); smaller still, down to 21 px; in a font wider than Barlow Condensed
  (Theme → Font: Pixel) the same in Barlow Condensed; one size step down and another, 18 and 16 px; without a
  leading "The"; then the part of "Series - Subtitle" or "Series: Subtitle" that tells the games apart (the subtitle,
  "Ocarina of Time" for "The Legend of Zelda - Ocarina of Time", "Majora's Mask"; the main part when it ends in a number,
  "Donkey Kong Country 3", and without its first words if that is too long, "Kong Country 3"; a main part alone
  ("The Legend of Zelda") would stand on a shelf for several games, so it is never shown for a subtitle that does not
  fit); only then cut with "…", at 16 px (the Brick's Nintendo 64 shelf, 2026-11-07: "Conker's B…", "Mario Kar…" three
  times, "The Legend…" twice; tests/spine_names.rs: real Nintendo 64, SNES, GBA and DS names, both looks, four screen sizes,
  Barlow and Retro; tests/spine_titles.rs: long official titles at 640 × 480 and 1280 × 720 in all three fonts). Cases with a
  band at the top (Mega Drive, the light Sega case, the generic ones) paint it in the cover's **accent**
  (`media::cover_colors`: a clear colour of the cover far from the main one, at least 1.5 % of it; the main one again when
  there is none). Without a cover: the system's stripe, darkened. The colours are read on the `cabinet-art` thread
  and kept for the session; no frame decodes a cover.
- **Fronts** (`media::front`): the template with the real cover in its label, whole and undistorted
  (`cabinet_art::cover_fit`, on the thread): a cover of another shape than the label (a near-square Game Boy Advance
  box on its wide cartridge label) is scaled down until it fits, the rest of the label in the cover's edge colour a
  little darker, like a printed margin. A sheen of clear plastic over cases; without a cover a title card with the
  console and the name in two lines at most (a smaller size first, then "…").

### Props (`media::Prop`, `assets/media/props`)
A potted plant, a desk lamp, a small cactus and a bookend (PixelLab pixflux, seeds and prompts in
`assets/media/props/pixellab-assets.json`). Every shelf with room beside its games gets the bookend right after the
last case and a plant, lamp or cactus further along (`Prop::beside`; which one follows from the shelf, its system's
name, so it is the same every time), at least 60 px from the games, so a shelf of one game is not a bare board. At most four are painted per screen, only on a shelf that doesn't scroll, never taller
than the shelf's room. Never over a game. The Shelf look uses the same props at its own scale.

### The room: light and decorations (`room_light`, `room_deco`, `app_room_extras.rs`)
Three rows of Settings → Look → Cozy extras, all on from the start, Shelf look and Cabinet only.
- **Light by time of day** (`room_light::at`): the real clock lights the room. Morning (from 07:30) a little cooler and
  brighter, afternoon (13:00–16:30) as made, evening (18:30–21:00) warmer with the lamp glowing, night (22:30–05:00)
  dimmer with the lamp as the main light; between them it eases over one to two hours. It falls on the wood (the
  cabinet's walls, boards and plinth, the Shelf look's board): channel gains between 0.82 and 1.05, half of that on the
  Light appearance. Cases and props get half its dimming and no tint (`Light::case_shade`, at least 230/256); the
  showcase's cover, titles, the name cards and hints none. The lamp's glow is a soft warm ellipse in eight steps round
  its shade, inside its compartment. Cost: the wood is tinted once when it is made and kept in its cache; the light
  changes in steps of under 1 % a channel every few minutes, and only a change makes the wood again
  (`CabinetUi::room_changed`). The app looks once a minute while a Shelf or the Cabinet is on screen
  (`room_tick`); with Motion off it doesn't wake by itself. `POCKETUI_ROOM_TIME=HH:MM` sets the clock (snapshots).
- **Decorations that grow with play** (`room_deco::earned`, from `library.json`: each game's time, status and case
  stickers; no Play history needed): the plant grows from a sprout (under 2 hours in all) to a small plant (2 h), the
  plant as it was (15 h) and a big one with flowers (60 h); a trophy after the first completed game (the status or the
  "Completed" sticker); a framed "100 %" after the first "100 %" sticker (the words painted on the frame's empty paper,
  `media::FRAME_PAPER`); a figurine (robot, knight, dragon, cat, rocket, owl; `Figure::of` the system's name) on a
  system's own shelf after 10 hours on it. They stand in a row after the bookend, before the plant, lamp or cactus,
  each only where it fits whole (`room_deco::place`): never over a case, never cut at the shelf's end, never taller
  than the room. The Shelf look shows the trophy and the frame on every row with room; the Cabinet on the first shelf
  from the top with room for them (`awards_shelf`). Off: the shelves as they always were (the grown plant). Art:
  PixelLab pixflux in the props' style, warm, no characters of any game, no logos (`pixellab-assets.json`).
- **Window** (`room_window`, 19.11.2026; the rest of "the room grows with you" is parked): a window on the room's wall
  with the sky as it is outside now (`sky_at`: morning from 05:30, day from 10:00, evening from 17:30, night from 21:30,
  by the same clock as the light) and the season's piece on its sill (`season_of`: tulips March to May, a sunflower
  June to August, a pumpkin September to November, a snow globe December to February). One PixelLab frame, its four skies
  painted behind the glass (the frame stays the same pixel for pixel), the piece at 0.75 of the window. It hangs only on
  free wall and never moves with the selection: in the Shelf look over the free part of a row's shelf, in the upper
  third of the case's room, clear of the plant, lamp or cactus standing there (`shelf_spot`; a full row: no window); in
  the Cabinet on the wall over the top board, centred in the showcase's height, at the right of the wall left of the
  TV or its console (`cabinet_spot`), where the cases out of the shelf come least and pass in front of it. Painted
  into the Shelf look's tile (kept) and once a frame in the Cabinet (one blit and its shadow); the sky and season are
  read with the light (`room_sync`), a change makes the tiles again once. `scene_check`: it hangs (`Rests::Hung`) whole
  on a recorded wall, its piece stands on its sill. `POCKETUI_ROOM_TIME`, `POCKETUI_ROOM_MONTH` for snapshots.

- **The showcase** (`showcase`, a photo of 2026-10-28: the case held up in front of the shelf above hid the
  spines of two shelves, the bottom row was cut by the hints, the cover was cropped): the cabinet's top board sits
  right over the selected shelf, and the room between the title and that board is the showcase, as high as the case
  out of the shelf needs. Under the selected shelf come the next ones as far as they fit whole, then the plinth; no
  shelf is cut by the hints (only one taller than the whole room is, fading out). Room left under the last whole shelf
  is used (`cabinet_plan`, Mini V2 photo 2026-11-03: a 170-line empty strip): first the showcase grows, the case and the
  TV up to 1.4 times their base size (`show_grow`); what is still left lets the top of the next shelf look in at the
  bottom, fading into the hints' ground (at least 72 lines, else the plinth closes the cabinet); on the last shelf the
  plinth sits at the bottom. On a screen under 900 lines that has no scaled
  layout (1024x768, 1280x800) the shelf is drawn at 1.7 screen pixels a template pixel instead of 2.5
  (`media::shelf_scale_for`, one runtime scale every shelf size is measured from) and the scene moves up 33 lines
  (`lift`; 18 on the 960 lines of the 640x480 panels, the title a little less, `title_lift`), so the showcase gets at least 20 % of the height (`SHOW_MIN_SHARE`) for the case and the TV, and the spines
  keep their whole titles (a unit test checks it for the tallest shelf of every kind of case). Should a shelf still not
  fit, it sinks behind the top board (`showcase`'s `sink`, at most 45 % of it) rather than the case giving way.
  Under 1000 lines the tallest shelf's empty headroom goes behind the top board as well and a case is shown at 1.35 times
  its shelf size at least (`show_floor`; 1.2 on taller screens), so on the 4:3 panels it is 26 to 29 % of the height. The board glides with the cabinet when the room changes (`show_top`).
- **Selecting** pulls the case out and turns it to show its cover (240 ms; the last one goes back in 160 ms
  from wherever it had got to, so holding a direction never waits). Out, it stands in the showcase on the top
  board, above its own slot as far as the screen lets it: nothing of the shelves is under it. It is never taller
  than the showcase (`show_scale`). Simple perspective: each face is a run of columns whose height
  follows its distance; at rest the front is copied as it is, sharp.
- **Starting** a game (Settings → Look → Game start animation, Cabinet and Shelf looks; `app_cabinet::launch_animation`). The
  numbers below are Quick; Cozy plays the same shape over `cabinet::INSERT_COZY` (2000 ms, in at `IN_AT_COZY` 1200 ms, the fade from `FADE_AT_COZY` 1350 ms; sounds:
  the case opening at A, `ui_sound::going_in` seated at 1200 ms, `Sound::CrtOn` from pocket-core with the old-TV power-on), slows every timed animation by `motion::COZY_SLOWER` (1.4) and holds a pocket-core game's window
  until the fade has run (`startup::HOLD_UNTIL`; pocket-core draws nothing and is silent meanwhile, a button ends it):
  the game is started at A, and while it loads the console's pixel-art picture comes up, the case opens and the game
  slides out of it (the cartridge, card or disc, at its real size beside the case), the case fades (Cozy, Cabinet and
  Shelf looks: it shuts, turns its spine to you and goes back to its place, `insert_scene::Home`; a disc case's cover
  swings open in perspective, `cabinet_art::draw_hinged`) and the game goes into the console, the same way for every system (0.1.4; the cartridge is made in the first frame of the animation,
  after the game's process has started, from the cover on the case's front); in at 180 ms (`cabinet::IN_AT`) with a click (`Sound::Insert`, a
  short latch click, 6 dB under the other sounds, queued at A so that it lands at 170 ms, `ui_sound::play_after`) and a glow in the label's colour, done at
  300 ms (`cabinet::INSERT`). The launch fade waits for the click. Nothing waits for the animation: a game whose
  window comes up first covers it, and any button skips it. Until 2026-10-28 the game was started only when the
  cartridge reached the slot (260 ms after A), which added that to every start in these looks. Cartridges stay
  half out of the console, as they do.
- **After Quit** (Cozy, Motion Full, `src/eject.rs`): the live shelf is available as soon as the game hands back.
  The last game picture closes to a TV line and dot, or a handheld display darkens; the insertion scene then runs
  backwards. A disc's lid opens before the disc lifts, the case closes with the existing case sample once the medium
  is inside, then returns to its place. Cabinet, Shelf, Easy and the child's shelf share the same path. Any button,
  touch or active stick cancels before other gestures handle it. Reduced/Off and Quick skip the effect.
  Android's handheld view plays the same way back (the same code). The console comes up from wholly below
  the screen and goes back there, also on a phone held upright (its floor is high on the screen).

- **A console's real mechanism** (Cozy + Playful cases, `src/insert_rig.rs`, `insert_scene::Scene::paint`): PS1, GameCube,
  Dreamcast, Saturn (lid); PS2, Xbox (tray, the disc comes from the front lying flat); SNES (US and PAL/JP rigs by the cartridge's
  region), N64, Mega Drive, Game Boy, Game Boy Color, GBA (cartridge); Master System (cartridge, three fifths out of the top slot); Game Gear and Neo Geo Pocket / Color (the cartridge turns its back to the player and goes in behind the top edge, as on the Game Boy and the GBA; the power light and the display come on);  PC Engine (the HuCard slides in lying on the slot's ramp, contacts first, and stays half out); Neo Geo AES (its big black cartridge, `assets/media/game/neogeo.png`, goes straight down into the slot in its top, label to the front); Lynx and WonderSwan (the card or cartridge turns its back to the player and goes in behind the top edge, at the back, as on the Neo Geo Pocket; the display comes on; their own cartridge pictures are still the stand-in, no public-domain photo exists); 3DS (the card goes in behind, at the rear of the lower half, as on the DS; the DS card stands in for the 3DS card); PSP (it comes up showing its front and turns round to its back in 280 ms, `insert_rig::TURN_MS` and `front.png`, as the game box turns on the card; the UMD cover springs open, the UMD (its shell straight at the top and rounded at the bottom, as a real one looks with its label upright) slides down into the cover rounded end first, label to the player and readable, and the cover shuts over it, `Lid::medium_behind`; the way back turns it to its front again); DS (the card goes in behind the upper screen, where its slot is); Wii (the disc goes into its slot on the front, along the console's depth); NES (front-loader, `Mech::Door`: the door lifts about its hinge at the back, the cartridge turns round on its way from the case and slides in lying flat, label up and connector first, what of it is inside is in the console's shadow and shows only through the opening, `rig.json`'s `mouth`; it is pressed down with the cartridge's click at `IN_AT_COZY` and the door drops shut with the lid's clunk `Sound::DiscShut`; the way back opens the door first; the Famicom keeps the plain animation); 3DO (the GoldStar model: the tray slides out of the slit under its drawer front and the disc is laid on it from above); Virtual Boy (the Game Pak goes up into the slot under the front of its visor, contacts first, `Rig::bottom_slot`; it stands on its own stand, and its displays are inside the visor, unseen); Pokemon mini (the cartridge turns its back to the player and goes in behind the top edge, as on the Game Boy; the display comes on); Famicom Disk System (the yellow Quick Disk, `assets/media/game/quickdisk.png`, slides flat into the slot in the drive's front, read window first, label up, all the way in; Quick takes it into the drive's front too); SuperGrafx (the HuCard slides flat into the slot in its front, contacts first, half of it staying out); SG-1000 and ColecoVision (straight down into the slot in the top, label to the front); Vectrex (flat into the slot low in its right side, label up, connector first). The console alone is shown larger than its system picture (2 screen pixels an art pixel). One timeline,
  `insert_rig::pose`, a pure function of the time since A: in at `IN_AT_COZY` with the sound's hit (`Sound::DiscDrop`), a disc rests on its
  spindle for 110 ms, the lid or tray shut 280 ms after it is down with the clunk (`Sound::DiscShut`; the two are `disc-in.wav`
  cut in two at its quiet point, `scripts/ui-sounds/split_disc_in.py`, the other systems keep the whole sound); a cartridge clicks at
  `IN_AT_COZY` and stays in view; the launch fade keeps its end and runs after the clunk; the game's window comes up at
  1600 ms (`FADE_AT_COZY` + the fade). Any button ends all that at once: the hold, the fade and the sounds still waiting. A lid is one picture turned in 3D about its hinge (`Lid::map`, `cabinet_art::blit_affine`),
  a printed disc lies down along the seat's two axes, parts in front of the medium are `over.png`. A disc comes the way the
  consoles' manuals have it (checked 08.11.2026 against the PlayStation manuals and photos of open consoles): its jewel case
  opens (the cover swings away about its left hinge between 120 and 420 ms, `insert_scene::paint_rig`, the case's black tray
  under it), the disc lies on the tray and is lifted off, carried flat with its label up (`Rig::medium_at`: over its place it
  already lies as it will in its seat, it is never held upright) and lowered onto the spindle or tray. A PlayStation's and a
  Saturn's disc is printed to the rim (`media::DiscKind::has_ring`) and every disc is as wide beside its console as the real
  one (`insert_rig` tests), a lid's underside is the console's own plastic (the Saturn's is black). The PSP turns round to its
  back for its UMD (its rig, above); without
  the rig (Quick) its start shows no medium, the case fades and the console lights up (`insert_scene::lights_up_only`), never a
  disc dropped on its screen. A lid is hinged under its console's rear lip
  (`Lid::tuck` in `rig.json`: the hinge sits a few art pixels in from the lid's rear edge, on the rim of the opening): open,
  what is behind the hinge has gone down into the console (`Lid::trimmed`) and the rest is drawn over the console, so its
  foot stands on the top and it stands up out of the console as a real PlayStation's, Saturn's or Dreamcast's lid does,
  never behind the console (`an_open_lid_stands_on_its_console_and_the_console_never_hides_its_foot`); it is one slab (its far face drawn again towards the near one, never two plates) and never thinner than 3 screen pixels edge-on, and the console's light comes on with the clunk of its lid, tray or door (open-lid photos on Commons: "Playstation opened.jpg", "Lettore CD PS.jpg"), not as a grey disc above it. Art from public-domain photos
  through PixelLab (`assets/media/rig/SOURCES.md`), read on the first frame, gone with the animation (at most 6 MB).
  Front-view GB/GBC/GBA and DS cartridges turn label-away on their flight, showing a separate photographed rear
  shell before entering the rear slot. SNES/N64 keep the label facing the player and discs keep their printed face up.
  `tests::every_insert_uses_the_real_slot_direction_and_label_side` checks each rig's physical direction and face.
  Look → Cozy extras → GBA console can select Game Boy Advance SP, with the original GBA as default.
  Every hardware picture resolves through `system_art::picture_id`; changing the choice drops fitted icons and
  already-painted system-case fronts. The photo-derived SP clamshell opens before insertion and remains open;
  its cartridge rotates contacts-first into the bottom/front slot, label to the underside. Quick and reduced
  motion keep this slot geometry with the screen already open and without adding a hold.
  `POCKETUI_RIG_ASSETS=<dir>` reads rigs from disk for working on them. Vita and all others: the
  plain animation below (the PSP: no medium, see above); Quick, a frozen game, and Motion Reduced or Off:
  no rig except the SP's bottom-slot geometry, and no hold (`cabinet::starts_cozy`).
- **Old computers' floppy disks** (0.9, `media::floppy_of`, `insert_scene::way_in`): a DOS PC's, an Amiga's and an Atari
  ST's games come on a 3.5-inch disk (`assets/media/game/floppy35.png`), a C64's, a C128's, an Apple II's and an X68000's
  on a 5.25-inch one (`floppy525.png`), both PixelLab from public-domain photos with a flat paper label: the game's own
  label from ScreenScraper, else its box art (the 5.25-inch label's wide strip shows the top of the art), else its name
  written by hand as on a copied disk (`tape_label::write_on`; a label too small for letters gets a stroke of ink,
  `tape_label::scribble`, never blank paper or letters broken into dots). In the plain animation (Cozy and Quick alike,
  these machines have no rig) the disk goes all the way in (`slot_depth`, as wide against its machine as the real one,
  `slot_share`, no minimum size), scaled smoothly on its way so its writing stays writing, without the cartridges'
  seating squash. It turns on its flight so its leading edge faces the drive (`insert_angle`, `disk_axes`: metal
  shutter first for a 3.5-inch disk, read/write window first for a 5.25-inch disk), lies down over the second half of
  its flight (`FLAT`, 0.3 of its height, as a disk lying flat looks from the pictures' height) and is pushed in away
  from the player (`Way::IntoTheFront`, cut at the slot's line, `slot_clip`): into the DOS PC's drive (`pc.png`, an IBM
  PS/1 with its drive in its base, its room a sixth taller, `insert_scene::scene_room`) and into the 1541's door beside
  the C64 (`system_art::scene_get`: `assets/systems/scene/c64.png`, the C64's own picture unchanged with its drive behind
  it to the right, its room a third wider; the C64's card and TV keep `c64.png`). The Amiga 500's turns a quarter
  counter-clockwise so its metal shutter enters its right side (`Way::FromTheRight`) first: on an arc high over the
  machine (`flight`), then in to the left, cut at the side's edge and behind the machine's outline, never over the
  machine (on the RG DS deck it comes from the table: up over the machine first). In the open game box (`game_box.rs`),
  only bare optical discs (`Game::spins_in_box`) spin; floppy disks and tapes stay still with their corners intact. The
  Atari ST, the Apple II and the others without a picture put theirs into the crate of games like every system without
  one. The drive's sound (`Sound::FloppyIn`, the 5.25-inch drive's latch `Sound::Floppy525In`,
  real CC0 recordings levelled like the set) hits as it is in. The ZX Spectrum's games come on a tape (`Game::Tape`,
  `tape.png`, CC0 photo): it goes down into the +2's deck behind its door, with `Sound::TapeIn`. Computer cartridges
  (MSX, Atari 800) and arcade boards keep the lights-up start (`lights_up_only`). The console deck (RG DS) puts the disk in the same way.
- **The game box** (X on a game; SELECT switches to the page and back, `game_box.rs`): the card as the game's box in its case's style, front and
  back, turned over with Left/Right in 280 ms (Motion Off: at once) by narrowing one face to its edge and widening
  the other. The front is the case as it stands on the shelf, opened: its game slides out of it to its right in
  300 ms (`game_box::OPEN`, Motion Off at once) and comes all the way out beside it, a little apart, at its real size, so its label shows whole
  (`case_height` makes the case smaller where both would not fit across the screen, a SNES box on 640 × 480). The
  frames of the backs (and, while the case's front is not made yet, the cardboard box's front) are PixelLab pixel art
  (`assets/media/back`, `tools/` there), nine-slice at a whole number of screen pixels a template pixel; the back's
  paper is the cover's colour, deep, with white type; missing pictures and text get their own plain places. Where
  ScreenScraper's run has brought the box's real back (`box-2D-back`, `App::real_back`, read on the picture thread) and
  Real box backs is On (Off unless switched, so pocket-ui's own back with the player's progress stays the usual),
  turning the box over shows it first, under the title band, across the back's width and at most
  `game_box::REAL_BACK_VIEWS` views tall (scaled once, `BoxView::back_scaled`; whole in the
  view it was small); its top at rest, the rest of it, the pictures, the description and the facts as the back scrolls. Without
  one the back is as before. R2 zooms a real back (owner 26.11.2026: too small to read on a small handheld;
  `BoxView::zoom_toggle`, `paint_zoom`): it fills the room between the top line and the hints at about twice the
  screen's fit, read on the picture thread from the file itself only then (`Inputs::back_zoom`) and scaled by whole
  source pixels, so it is sharp; until it is read, the back at rest stands in at twice its size. The D-pad moves the
  view by `ZOOM_STEP` of the picture, never past its edges; B or R2 leaves the zoom first (B again leaves the box).
  The hints say B Back, D-PAD Move, R2 Zoom out; at rest, R2 Zoom takes the places of SELECT and START in the bar's four (both still work).
- **Sealed new games** (Settings → Look → Cozy extras → Sealed new games, `src/shrink_wrap.rs`, `app_shrink_wrap.rs`;
  on): a game never played (no time, sessions or status in `library.json`, not in the recent games, never torn open)
  stands in the shop's clear film on the Shelf, the Cabinet, Easy, Split's box art, the card's cover and the box's front
  and back. The film is clear: two slanted glare bands with the profile of the glare in a public-domain photo of
  shrink film (`assets/media/shrink-wrap/glare.png`: a sharp edge, a soft fade, the edge not ruled straight), in screen
  pixels so they are crisp at any size, a hint of milkiness, a fine light rim round the case's outline and the sealed
  seam near the top with creases into the top corners; the cover reads as before. The box (X) of a sealed game shows
  the case shut, its game inside. All of it is made into the case's cached pictures where they are made (`sealed` in `CaseKey`): nothing per frame. At its
  first start (Cozy, Motion Full) the film is pulled taut for 203 ms, rips with a CC0 recording of plastic wrap
  (`Sound::WrapTear`, its crack on the rip) and flies off in two ragged halves, turning and fading by 560 ms; the
  launch's own scene starts 20 frames (333 ms) later than usual, once, and goes on under the pieces. Quick or Motion
  below Full: the film is simply gone. Unwrapped for good either way (`GameMeta::unwrapped`).
- **Playful animations** (Settings → Look → Cozy extras → Playful cases, `src/playful.rs`; on with Cozy, off with Quick until the
  player switches it, nothing with Motion Reduced or Off), after Socket's playful feel in our 2D pixel style. Every one is
  a transform of a picture already made (an offset, a row shear, a nearest-pixel scale, the box disc's turn), nothing
  is made or decoded per frame:
  - *Pulled out*, a case springs a touch past its place and back (`playful::back_out`, about 5 %): the Cabinet's case
    into the showcase, the Shelf's spine up out of the row. Out and turned, it rocks once on its bottom edge
    (`playful::wiggle`, a row shear of at most 2 % of its height, 420 ms).
  - *Going in*, each medium its own way (`playful::Loader`), the medium in at `IN_AT` as before so its sound
    (`ui_sound::going_in`) still lands on it: a cartridge is pushed into its slot and seats flatter and wider for a
    moment with the click, then springs back out a hair (`playful::seat`); a game card clicks all the way in and its
    edge springs back out for a moment; a tray (PS2, Xbox and every disc console not named here) slides out under the
    drive's slot, the disc comes over it, drops in lying down and rides in as the tray shuts with the disc-in sound's
    clunk (126 ms after it is in, `playful::SHUT_AFTER`); a lid (GameCube, PlayStation, Saturn, Dreamcast, Sega CD,
    PC Engine CD, Neo Geo CD) flips up behind the disc, the disc drops in over the console's top edge and the lid
    shuts with the same clunk; a slot-loader (Wii, Wii U, PS3) and the PSP's UMD take it in as before.
  - *In the open box* a disc (not a UMD, in its shell) turns slowly, one turn in 9 s, for 12 s after the box opens or
    turns back to its front, slowing to a stop over the last 2 s (`playful::spin`): no frames after that. A frame per
    refresh, or every other one where the box costs more than half a refresh (the H700, `BoxView::spin_wake`).
  - *Pressing a sticker on*, in the game box, when the card's Stickers sheet closes (`src/sticker_press.rs`,
    `app_case_stickers`; the sheet's panel is over the case while it is open, so the landing waits until the case is in
    view): each sticker put on while the sheet was open is let go above the case, 35 % large and about 8 degrees more
    crooked than it will sit, falls evenly for 120 ms, is pressed a few percent into the case, springs back past its
    place once and sits (320 ms; 448 ms at Cozy's pace). The fall and the case's surface as a damped spring are one
    motion with the same speed at the touch (`sticker_press::press`); its shadow and extra tilt are gone as it touches.
    The click is the Quick launch's seat sound (`Sound::Insert`, 6 dB down, under Case sounds) timed to the touch. Each
    one taken off lifts, floats up a third of its height, grows a hair and fades in 200 ms (`sticker_press::peel`). The
    front under them is the case without the stickers that land, made once when the sheet closes
    (`case_stickers::on_front_but`); any button ends it and the case's own picture, which has them already, shows. The
    sheet is on the card's page, which the box reaches with SELECT: a sticker put on or taken off there takes the card
    back to the box when the sheet closes (`App::card_back_to_box`, only when the page was turned to from the box), so the
    press is seen. A sheet closed with no sticker changed, a Game of the year's year changed, Stickers on cases off, or a
    card that is not the box (a card opened as its page): nothing moves. No setting of its own.
  - *Scrolling fast* on the Shelf, the spines lean against the move, at most about 2 degrees, and swing back when it
    stops (`playful::Lean`: a spring pulled by the row's speed, so a single step barely tips them). Each row of the
    strip is copied a little sideways.
- Names of the shelves are on small paper cards in brass holders on the board edges, Body 20 px; a sticker's
  shelf has the sticker itself there instead (round, in the stickers' colour).
- **Curator** (between Favourites and the systems): a shelf of DVD-size boxes in Curator's colour for the Lens, the
  smart shelves and the stickers, the list opened from it as a shelf of its own under it, and the pinned smart
  shelves and stickers as shelves (CURATOR.md, "Curator 2 as built").
- Everything around stays as in the other looks: black around the cabinet, the shelf's name and the battery
  in Dust, the game's title in Title 50 Chalk with its meta line under it, the hint pills at the bottom.

### Case stickers (`src/case_stickers.rs`)
The collector's marks on a case (0.1.4): **Completed** (a green round sticker with a white tick), **100 %** (a gold
seal with a scalloped edge), **Favourite** (an amber star), **Playing now** (an orange-red round one with a pad) and
**Game of the year** (a gold banner with a laurel wreath and the player's year). Printed stickers with a white die-cut
edge, PixelLab pixel art in our style (`assets/media/stickers`, prompts and seeds in `pixellab-assets.json`; the Game of
the year banner's frame drawn around a generated wreath, the two generated banners were unusable); no lettering in the
pictures: "100 %", "Game of the year" and the year are Barlow (Title for the numbers, Body for the words), in a dark
gold ink, centred on the sticker's plain print, as large as it takes. Too small for the words (a case out of a 640 x 480
shelf), Game of the year shows only its year.

- **On the front** (the case out of the shelf, the Shelf look's front, the game box): a round sticker is 15 % of the
  front's width (a 20 mm sticker on a 135 mm case), scaled by nearest pixel; the round ones stand in a row from the
  cover's top right corner leftwards, a second row under it when the cover is narrow; Game of the year at the cover's
  bottom left. Each is turned 3-9 degrees, alternately left and right, and stays a little off the line, the same for a
  game every time (from its file), with a one-pixel shadow under its lower edge. Never off the cover.
- **On the spine**: one small sticker in the spine's top above the title (where its band is), without words, as large
  as the spine's width lets it: the first of Game of the year (as the gold seal), 100 %, Completed, Playing now,
  Favourite. The title keeps all its room.
- The cartridge, card or disc inside has none: they are on the case (`app_case_stickers::bare_front`).
- Set on the card's Stickers row (its sheet's first five rows, before the player's own Curator stickers; Left/Right
  on Game of the year change its year, from the game's release year or this year).
  The sheet's row window fits the available height and text size, including its title and padding above the hints;
  more rows scroll through it (at most eight visible).

### The TV on the cabinet (`src/cabinet_tv.rs`)
A small 1990s portable CRT in warm beige stands on the right end of the top board, in the showcase, and shows the
selected game (`cabinet_tv` module doc). PixelLab pixel art generated from text (Wikimedia Commons had no clean
public-domain photo of a 90s portable; `assets/media/tv/SOURCES.md`), its glass one flat magenta that the code finds.

- **Size**: a fifth of the screen's height, a whole number of screen pixels a template pixel from two on (three on the
  Mini V2: 243 x 213 px), at most a quarter of the screen's width and the showcase's height; left out when its glass
  would be under 60 px high. It is not sized by the case, so it stays put as the selection moves between shelves.
  Dense screens of 1080 lines and more painted natively (RG556, Pocket 5) go half a template pixel over the next whole
  one (four and a half: 365 x 320 px, a template pixel four and five screen pixels by turns, as on the Brick), up to a
  third of the width, but step back a whole template pixel at a time towards the old size where the console beside it
  would leave the case out of the shelf too little room (the Mini V2's 1240 columns: three and a half, 284 x 249 px).
  The 720 x 720 square (RG Rotate, RG CubeXX; laid out at 1440 x 1440) is not held to a quarter of its width: its TV
  takes 0.35 of the height in whole template pixels (seven: 567 x 497 px, 284 x 249 of the panel, as tall as the
  tallest box), a handheld game's handheld in its place a step less (six: a box of 486 x 426, 243 x 213 of the panel;
  both chosen on 01.12.2026), never over the scene's top under the shelf's position (short boxes only, N64 and SNES:
  five, the handheld too), stepping back a whole template pixel at a time, never under the old size, while the console that
  stood beside the old TV would no longer
  fit (a library of Mega Drive and PlayStation games alone keeps the old TV beside its console), or, where no console
  fits anyway (a SNES box in the library), while the widest case would come closer to it than 64 px. There the case
  out of the shelf keeps 64 px from the TV (32 of the panel; 28 elsewhere and from a console), so a full shelf's
  rightmost game never stands against the bigger TV.
- **The TV by the console's era** (`cabinet_tv_art::TvModel`, 0.9): an 80s wood TV for consoles up to the 16-bit
  generation (Atari, NES, Master System, PC Engine, Mega Drive, SNES, Neo Geo), a 90s black one for the 32/64-bit
  generation and the Dreamcast (PlayStation, Saturn, N64, 3DO, Jaguar, 32X, Neo Geo CD, Virtual Boy), a 2000s silver one
  for PS2, GameCube, Xbox, Wii and later; arcade, ports, computers and fantasy consoles keep the beige portable above.
  The era TVs are drawn at twice the template's density and fitted into the beige TV's box at its size (aspect kept,
  bottom and middle as placed), so the case and the console beside it keep their room; under one screen pixel a
  template pixel (the RG35XX Plus) they are averaged down with glass and body apart, so no marker colour bleeds into the
  bezel and the grille does not shimmer, and between whole factors (the Brick's 1.16, the Mini V2's 1.63) each screen
  pixel takes the template pixels it covers by their share, so thin lines keep one width instead of one and two pixels by
  turns (`body_for`).
- **A handheld in its place**: the TV's height and up to 1.25 times its width, reaching into the console's place (empty
  on a handheld's shelf), so a GBA or a PSP is not fitted to the TV's narrow box.
  Its game lies in its glass as the glass stands in the picture (`cabinet_tv::glass_quad`, `lcd_in`: the four corners,
  in perspective), so a tilted GBA's game tilts with it; the live showcase too (`warp_map`). The DS's two screens keep
  one straight picture.
- **The picture**: the player's own last moment (the resume state's preview or the frame kept at Quit: where Continue
  takes them), else the downloaded screenshot, else the cover, else the console's picture on the dark tube; cut to fill the glass from its middle. The CRT look: the corners
  pulled in a little (a curved tube), every second line darker (scanlines at the picture's scale), darker towards the
  rim, a little warmer, and a soft glow from each pixel's neighbours. Never animated: no flicker, no noise.
- **Changing**: the next game's picture crossfades in over 220 ms once it is made (Motion Off: at once); until then
  the last one stays. The case out of the shelf keeps left of the TV, and so does the game an open case shows at its side (Continue): the case moves left by as much as the game stands out (`tests/cabinet_case_clear_of_tv.rs`).
- **Freshness**: picture downloads/library changes and returning from a game discard the TV loader's cache,
  including its pending replies. Jobs and replies carry a generation; invalidation keeps the same single decoder
  thread, and an old reply cannot clear a new request for the same picture. The current picture stays until its
  replacement arrives, even when a resume preview
  or screenshot was replaced at the same path.
- **Waiting**: the common event loop drains completed TV jobs even while Settings, a card or another look hides
  the Cabinet. A hidden TV stops requesting frames once its job ends; returning to the Cabinet uses the ready screen.

## Shelf look (`app_cabinet.rs`, "the Shelf look")
The default look; its layout is under [Layout](#layout-12401080-left-aligned-72-px-margin).
- **Cost.** A spine per entry and scale (`stand`), made the first time it is in view and kept (about 0.2 ms each);
  the shown front per entry and size (`shelf_shown`), made once its cover is read on the `cabinet-art` thread; the
  board and the props once per size. A frame only copies pictures. The row's places are worked out again only when
  the list changes. Covers' colours come from the same thread as the Cabinet's and are kept for the session.
- **Launch:** the shown front stays lit while the rest of the shelf fades to black.
- **Touch:** a tap on a spine selects it, a tap on the selected one (or its front) starts it; a sideways swipe moves
  along the shelf a spine at a time.

## Self-review against defaults
- A black background with one acid accent is a known default. Here black is required by the AMOLED panel,
  and there is **no** single accent; colour comes only from per-system stripes and the paper label.
- Cream is used only as the label sticker, never as the page (in Light the page is a warmer, darker paper and
  the label stays the brightest sheet on it).
- No all-caps eyebrows, no middle-dot meta strings on the shelf (the label meta uses one, since it reads as
  printed label text; revisit), no numbered markers, no mono data labels.


### SM8550 power settings

On experimental Pocket 6 and Nova, Sleep & power uses the existing row pattern with three rows:
Screen off after, Switch off after, and fixed Screen off short press. A muted line explains why real sleep
is unavailable. The normal five-row page stays unchanged on SM8250. The 1280×960 and 1920×1080 layouts
reuse the earlier device work; no shared page dimensions or Mini V2 geometry change.
