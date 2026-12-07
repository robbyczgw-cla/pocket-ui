# Shelves by series

Settings › Look › Layout › **Order: By series** (settings.json `"shelf_order": "series"`; By console when unset): one
shelf per game series the player has two or more games of, ahead of Home's systems, and X on one opens its series card
in place of the console page. Every other game stays on its console's shelf (reukiodo, 01.12.2026: one Crazy Taxi is a
Dreamcast game; until 0.8.1 they stood together on "One of a kind" and the systems were gone). The player's side is in
[user/playing.md](user/playing.md#shelves-by-series).

## Where a game stands (`src/series_shelf.rs`)

Arranged with Connections' index (`connections::Index::build` → `Index::arranged`) on Curator's thread, after the
library is read. Per game, its series candidates in order: the game data's series (Wikidata, `gamedb`), then the
series ScreenScraper's cache gives (`familles`, `screenscraper::series_of`, read with the catalog on Curator's thread,
one file per system, never a request), then the series its title gives where the data has none
(`connections::derive_series`). ScreenScraper's `numeros` is `Entry::number`. Then:

1. The first candidate that is one of `series_facts::ALL` by name or alias (matched as `connections::key` matches
   series): aliases put sub-series on their big series' shelf ("Super Mario Land" on Super Mario's).
2. Else the first candidate that another title of the library shares.
3. Else none: the game stays on its console's shelf. So does a group of one title once counted: one game on two
   systems is one title.

A shelf is ordered by release year, then the number in the series (`Entry::number`, ScreenScraper's `numeros` once its
cache has them), then by name; games without a year last. Shelves by name ("The" does not count).

The App (`src/app_series.rs`) filters the arrangement in Home's rebuild (`Index::series_shelves`): hidden systems
(Systems on the shelf) and games in Shelf space's crate are off; a series left with one title goes, its game back on its
console. `Item::Series(i)` stands before the systems (`series_home`), A opens `Screen::Series(i)` (a mixed list like
Favourites: the system is on the spine and label), the cabinet gets `ShelfKey::Series(i)` shelves
(`Cabinet::build_keyed`) before the systems', each game in its own console's case. A system keeps the games on no series'
shelf (`App::on_console_shelf`, from `SeriesUi::grouped`, the files on the series' shelves): its Home row and count, its
list (`Screen::Games`) and its cabinet shelf; a system left with none goes from Home.

Home is by series only when chosen, the look is Shelf, Split or Cabinet (not Easy, not Kids Mode) and the index is
there: until then Home is by console, so it is never empty or waiting.

## Its cover and its spine

In `src/series_look.rs` (the pictures and choices) and `src/app_series_look.rs` (the App's side).

The Shelf look's series entry (`Item::Series`, `Medium::Keep`) stands as a case like a system's: its spine in the row and
its front large above the shelf (`App::stand_pic`, `stand_front`).

- **Which games:** `App::series_ranked` (`series_look::ranked`): the series' key games (`Facts::key`, matched as the card
  matches them, every edition) first, then the rest in shelf order (release year).
- **The cover** (`App::series_front`): the first four of them (`COLLAGE_MAX`) with box art on the card, one per title
  (`series_look::cover_games`: a title's first edition with box art; a cover whose cut can't be read is passed over;
  `cover_file`: the library's own pictures, ScreenScraper's included; nothing is downloaded for it). Each is read as a
  game's front is (its cover cut and colours on the cabinet's reader thread; the cuts held until all are in,
  `series_labels`) and made into its own case (`media::front`, in its console's case); `series_look::collage` stacks
  them on a thread of its own (`series-cover`), leaning a few degrees and overlapping, the first in front, each with a
  soft shadow. One box art: that game's case alone, straight. None: the series' plain front with its name, as before.
  While the covers are read and stacked the plain front shows (never a frame's wait; not on a turn's first frame).
  Kept per series and size (`CabinetUi::series_fronts`, at most 24); the series' cases are keyed by its name and
  `series_gen`, which new covers and a changed list of series or of their games raise (`CabinetUi::series_changed`; Home made again with the same series keeps them).
- **The spine:** the series' spine shows its name on the painted spine.
- **Speed:** a frame only looks the cover up in its cache; the four cases are made once
  (`made("series cover's cases")`), their stack on its own thread. Tests: `series_look::tests` (0, 1 and 4+ cases).

## The series card (`src/series_page.rs`)

`series_page::parts` lists what the card says, top to bottom: the story (`Facts::story`) or what the card is (a
series without facts), the series' facts (Since, Main games or the library's Years, You have "n of m main games",
Consoles), the key games with "On your Pocket" on the owned ones, then the player's games with year and console; "No
games yet" for an empty list. B back, A the shelf's games, Y "By console" (`Out::ByConsole`, `App::series_by_console`:
Order By console at once and saved, as the Layout row does it, Home with a console selected; where a player who turned
series on by chance looks, reukiodo 01.12.2026), Up/Down and L1/R1 scroll. Drawn with the console page's pieces (`console_page::scrolled`, `row`, `heading`).

## The facts (`src/series_facts.rs`, `series_facts_data.rs`)

One `Facts` per series: name, aliases, original maker, first year, main games as the source counts them (0: unknown,
left out), 3 or 4 key games, a story of 2 to 4 sentences. Sources: [SERIES-SOURCES.md](SERIES-SOURCES.md). Stories
are translated through `assets/i18n/*.tsv` like every painted line; names and titles are painted as they are
(`Text::literal`, `i18n::learn_names`). The tests hold every story to 2 to 4 sentences, no dash as punctuation, and no
alias in two series.

## Identity and speed

A series is kept by its name across a new index and a rescan (`app_series::series_make`, `series_follow_library`): the
open series, its card and Home's remembered row stay on the same series wherever it now stands, or go Home when it is
gone. A panel's tiles name each game without the series (`series_shelf::short_title`; a sequel keeps its number). The
Layout page's previews by series ask for the covers they lack from the picture loader's thread and are made once more
when the last is in (`series_previews_wait`, `series_cover_in`), never decoded on the UI thread. The card measures and
paints only the rows in view (`a_card_of_thousands_of_games_paints_only_what_is_in_view`). In Cabinet the
series are shelves, not rows: X on a game opens its card, as for consoles.
