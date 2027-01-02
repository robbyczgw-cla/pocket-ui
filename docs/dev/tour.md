# Feature tour

*Part of [DEVELOPING.md](../DEVELOPING.md). Read this when you add a feature that needs a tour card.*

## Adding a feature to the tour

Every optional feature has one entry in `features::FEATURES` (`src/features.rs`). The first start's "How do you like to
play?" and "New in this version" read only that list, so a new feature needs no code in either of them (Settings → Help & tools → Tour is not
this list: it shows the six explained basics of `features::BASICS`, then the Big text choice; other new features do not go there):

```rust
Feature {
    id: "night_light",                   // (an example) stable; kept in settings.json (`tour_later`), used by the snapshots
    title: "Night light",                // the card's title, sentence case
    plain: "warmer colours after sunset", // what it does in everyday words, lower case, no feature names: the first start's "On: …, …" lists these
    line: "Warmer colours after sunset.",  // one sentence, ends with a full stop
    place: "Settings › Screen & sound › Night light", // where it is changed later (the fonts have no →, the UI writes ›)
    guide: "settings-sound.md#night-light",    // its section in docs/user/, checked by doc_checks
    since: "0.3.0",                      // the version it ships in: "New in this version" shows it after that update
    switch: Some(Switch { get: |s| s.night_light, set: |s, on| s.night_light = on }),
    values: None,                        // or, for more than On/Off, instead of `switch` (see below)
    simple: Pick::Off,                   // what the profiles do with it: On, Off or Keep
    enthusiast: Pick::On,
    preview: pv::night_light,            // fn(&mut Canvas, &mut Text) in feature_previews.rs
    todo: None,
    try_it: None,                        // Some("Try Night light"): after an update, A says this once On is chosen
},
```

`plain` is what the first start's profile page lists under "On:" and "Off:" instead of the title (a new user does not
know "Echoes" or "Pixel Path"): short, lower case, no feature names; `features::tests` checks it for every entry with a
switch, and its German line goes into `assets/i18n/de.tsv`. An entry without a switch repeats its title there.

1. **The switch** reads and writes `features::Switches`, a copy of what Settings keeps. When the feature's setting is
   not in `Switches` yet, add the field, fill it in `App::switches` and use and save it in `App::adopt_switches`
   (`app_tour.rs`) exactly as its Settings page does. A feature without a switch (`switch: None`, both picks `Keep`) is a
   card that says where it is; it is shown after an update and in "Choose for yourself", never in the Tour.
2. **The preview** paints the feature's screen at 1240 × 1080 in `pal()` with made-up data ("Sample game"), using the real
   model where there is one; the card scales it down. Things drawn over a game stay dark (`palette::scoped(0, …)`). No
   file, no network: a preview is painted when its card is first shown and must stay within a few milliseconds
   (`cargo run --release --example feature_cards` prints the times: 1 to 4 ms for a preview and 1.5 to 5 ms for a
   card's first paint with it on an M1 Max, 0.5 ms for each paint after that).
3. **The docs**: its section in `docs/user/` (the `guide` anchor), and a row in the table of `docs/user/tour.md` when
   it has a switch (in the registry's order), or its title in bold under the table when it has none. `cargo test`
   checks both.
4. **The order** of the entries is the order of the cards; switch cards come before the others.

**More than On and Off** (0.9.0). A setting with several values (Seasons: Off, Lights only, On) has `switch: None` and
`values: Some(Values { names: &["Off", "Lights only", "On"], get: |s| s.seasons as usize, set: |s, i| s.seasons = i as u8 })`:
the index of its value in `names`, the device's start value first. Its card offers each name and Later (`Cards::rows`),
starts on the value set, and A takes the row chosen; a profile's `Pick::Off` sets value 0 (`Pick::On` has no meaning
there, use `Keep`). It gets a row in the table of `docs/user/tour.md` like a switch card.

`todo: Some("branch: what is missing")` keeps an entry out of every list until it is wired (`text_size`, the 0.9 tour's Normal or Large, until the tour is in). To wire
one: give it its switch and picks, its preview, `since`, its own `guide` section, and set `todo: None`.

**The update tour ("New in this version", 0.9.0).** settings.json keeps `seen_version`, the version whose news was shown
(written by the first start and, once per new version, after the first frame). `features::due_all` takes the entries with
`since` newer than that and not newer than the running version, newest first. A `since` that names a beta
(`1.1.0-beta.2`) is compared as it stands, so a beta tester hears at the release only what came after their beta; a plain
one counts for its release and all that release's betas. `update_tour::pages` first gives each entry named in
`update_tour::CARDS` a page of its own with its picture (in that order, `MAX_CARDS` at most), then groups the rest into at
most three pages (`src/update_tour.rs`):

1. `Page::Big`: the first *choice* (a `switch` or `values`), or the one named in `update_tour::SHOWPIECE` when it is due
   (0.9.0: `seasons`): its preview large (painted at 1240 x 1080 by `features::render_preview_full`, scaled into the room
   the page leaves), its values as pills, the line of the chosen value (`update_tour::VALUE_LINES`) and the way to the
   setting. When the selection differs from the static picture, the badge names the value shown
   (`Values::preview_value`, or On for a switch). The lower screen picture shows Game info. A choice in
   `update_tour::LIVE` (0.9.0: `seasons`, 1.0.0: `look_100`) shows the player's own Home instead, with the value chosen, painted by the
   shelf's own code at the screen's size in the frame the value changes (`App::tour_live_preview`, `UpdateTour::wants_live`
   / `give_live`), so it shows exactly what Home will (no badge then); in a look Seasons doesn't decorate (Split, Easy)
   the registry's picture stays. `tests/seasons_calm.rs` checks its pieces against Home's.
2. `Page::Pair`: the next one or two choices as rows with a small preview (Text size shows its two sizes instead).
3. `Page::Also`: up to `MAX_ALSO` features without a switch, title and `line`, plus choices that did not fit and
   `update_tour::LINE_ONLY` (ScreenScraper: switched on only on its own page, where it says what it sends). Lines that
   don't fit whole are left out, never cut. `paint_also` tries, in order: up to two lines each, the same closer together,
   the same closer still without the footer, then the lines in smaller type (21 and 18 px: six entries on a 720-line screen, Large text, longer languages); the first where every entry fits with its line wins, else the names alone. A name too wide for the page gets smaller (28, 24, 22 px) before it is cut; so do the titles of the other two pages.
   So every entry has its line or none has. Keep each `line` one line on the Brick (1024x768) in Normal text in every
   language: six entries have room for one line each there. `tests/onboarding_share.rs`
   (`also_new_shows_every_line_or_none`) fails when some entries show their line and others don't, and in Normal text
   when any line is missing, also in the Retro style on the Brick.

A page with nothing on it is left out, and with nothing due there is no tour. Every choice starts on what is set, A only
goes on, Left/Right change the choice in focus at once (the App takes `take_switches` through `App::adopt_switches`), B and
START close it. A device set up before the registry has no `seen_version` and counts as `features::BASELINE` (0.1.0).
Dev builds report Cargo's version; to see the tour, build with `POCKETUI_VERSION` newer than an entry's `since`, use
`--snapshot tour-new:<id>[,<id>...][:<keys>]` (keys d u l r a b s, nothing saved), or (mock runs) `POCKETUI_NEW_IN`.
`TourUi::shown_this_run` tells other once-only notes (Your year's) to wait for the next start. The single cards of before
0.9 stay reachable as `--snapshot tour-card:<ids>` (the text-fit test of their ScreenScraper picker); `try_it` is not used
by the tour.
For an update with more than six notes and no choices, the tour uses up to three pages of three notes each. The 0.11.0 tour shows Room companion large (Off, Cat, Jack Russell, Maltese; its picture follows the value, `update_tour::BY_VALUE`), Firefly theme and Desk charge mode as rows, and six notes. Firefly's "Keep current" gives back the theme the tour started on (`Switches::colours_before`); the row is left out while Firefly is on already.
The 1.0.0 tour shows Your look large (`look_100`: Home in all four looks from `App::render_look_previews`, painted once and
kept; left out while the Cabinet is on, `App::tour_offers`), Pocket TV as the row under it, and at most six notes. The last
note is the platform's own: `features::in_this_build_for` gives `trimui_leds` handhelds the lights, Android TV dock mode and
every other Linux handheld the library import. An entry whose id is not its Settings row's key names that row in
`features::row_key`, so it is hidden wherever the row is.
The 1.1.0 tour is up to six cards and no choice. `features::in_this_build_for` keeps Saturn cheats to Android and the
fast-forward buttons to Linux; `App::tour_offers` leaves out the bigger covers on a screen that is not 4:3 with fewer than 1000 lines and Pocket Media
where the system has none. `features::card_hidden` also hides RomM's card where the Web companion is missing, because its
line names both.

**Writing an entry for the tour:** a title a beginner understands, a `line` of one sentence that says what it does (no
feature names, no emulator names), the place in Settings; a hint-only feature puts its place into `line` if it matters.
The first start's "How cozy should it be?" shows the first of `setup::COZY_EXTRA` (0.9.0: `seasons`) as a row under its
levels, on the value set (Off on a new device); Down from the last level reaches it, Up goes back to the last level, A
there finishes without taking a level (the one the page opened on is lit), and the App takes only that value
(`Setup::take_cozy_extra`).
Tests: `update_tour::tests` (pages, A changes nothing, Left/Right, never empty) and `tests/onboarding_share.rs` (every
first-start and tour page fills the screen on every screen size, measured on the picture).

**Mandatory release rule (`X.Y.0` releases):** every minor or major release (`0.10.0`, `0.11.0`, `1.0.0`, ...) MUST
carry update-tour entries in `features::FEATURES` with `since: "X.Y.0"` that are visible on **both Linux and Android**
(accounting for `device::ANDROID_HIDES`), with complete translations across all 9 languages in `assets/i18n/*.tsv`.
Two automated guards enforce this on every run so a minor release can never ship without an update tour again:
- `features::tests::every_minor_or_major_release_has_update_tour_entries` (`features::check_release_has_tour` against `CARGO_PKG_VERSION`), and
- `doc_checks::every_minor_release_in_changelog_has_update_tour_entries` (against every `## [X.Y.0]` section in `CHANGELOG.md`).

**Asked elsewhere, notes, builds** (0.8.0). A switch the first start asks on a step of its own (ScreenScraper under Box art,
Order on the look step) is in `features::FIRST_START_ASKS`: "Choose for yourself" leaves it out, and the setup's copy of
the switches never overwrites what those steps set (`App` takes `take_tour` with the App's own values for them). A card
that must say more than its line (what ScreenScraper sends) has a `features::NOTES` entry, painted whole under its line across
the page; the preview gives up the height it takes. `features::in_this_build` keeps a card out of "New in this version" where its
feature is not in the build (ScreenScraper without pocket-ui's developer id, `screenscraper::shown`; tests use
`screenscraper::shown_for_this_thread`).

**Real box pictures picker** (0.8.0, owner 27.11.2026). In "New in this version" the ScreenScraper card is no On/Off/Later
card: `Cards::picker` paints the four kinds (`screenscraper::PICTURE_NAMES`, the rows under ScreenScraper in Settings) as
rows with a tick box on the left and the chosen kind's real example on the right (`features::SAMPLES`, `assets/screenscraper-samples/`, Tobu Tobu
Girl's CC BY 4.0 print art, credited under the picture with `SAMPLE_CREDIT`; sources in `assets/screenscraper-samples/SOURCES.md`).
The ticks start at `Switches::screenscraper_show` (`screenscraper::Show::default` on a device that never changed them). A
flips the chosen kind in `Cards::picks` only; START takes them into `Switches` with ScreenScraper On (`Out::Changed`, nothing
ticked: stays off); B puts the card off like Later and goes to the next card. `App::adopt_switches` sets the kinds before
On, so the first run fetches only those. The first start shows the same page: A on Your games' Real box pictures row (while
it is off) opens `Step::Cards` with `Mode::Pictures`; START gives the setup the kinds and On (`take_screenscraper_pictures`
before `take_screenscraper`, also in that order in `main.rs`), B nothing; both go back to the row. When "New in this
version" opens, the shelf's touch targets are cleared and a gesture in progress is dropped (`touch_rec.reset`), so a late
tap on its START hint can't become the card's START; the same drop happens whenever a button changes the first start's
page (`main.rs`, `Setup::at` before and after the press).
Snapshots: `--snapshot tour-new:screenscraper:<keys>` (d, u, a, b, s START; pressed on the cards only, nothing saved) and
`--snapshot setup:first-games:<keys>`.
