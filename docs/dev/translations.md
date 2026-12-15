# Translations

*Part of [DEVELOPING.md](../DEVELOPING.md). Read this when you add or change UI text, German/Spanish/Portuguese/French/Italian lines or the i18n snapshots.*

## Translations

The interface is in English, German, Spanish, Brazilian Portuguese, French or Italian (Settings → System → Language, `src/i18n.rs`). Nothing in the code is wrapped for
translation: the text painter (`Text::draw`, `width`, `fit`, `wrap`, `draw_right`, `draw_clipped`) looks every string
up by its exact English wording in the language's table (`assets/i18n/de.tsv`, `es.tsv`, `pt.tsv`, `fr.tsv`, `it.tsv`) and paints that line instead. A new page needs no code
for it, only lines in the tables. A new language is a `Lang` value, a line of `TRAITS`, and a table with every line (`i18n`'s
release check `every_language_has_every_line`; the gate's `every_line_keeps_its_placeholders_and_german_has_every_line`). Words and tone: [i18n-glossary.md](../i18n-glossary.md). pocket-core reads the
same setting, so its notes over the game are German too. The one line put together in code is FPS + sensors
over the game: its numbers change twice a second, so `osd_sensors` looks up each part with words ("Fan {n}%") itself,
on its reading thread. The manual (`docs/user/`) stays English: the painter is
switched off while its pages are drawn (`Text::set_translate`).

Android's player start-error dialog uses `PlayerActivity.nativeTranslate` to read the same tables after `nativeCreate`
has selected the player's language. Its accessibility labels for slot and option arrows call `i18n::tr` too, because
native dialogs and screen-reader labels do not pass through the text painter. Audit Android sources explicitly with
`scripts/i18n-extract.py android/player/src/*.rs android/handheld/app_android.rs`: the default scan only covers `src/`, and its Android results also contain
JNI method names, diagnostic errors and test assertions that never reach the player. The system card's
`{t} · last: {s}` translates its game count while preserving the last game's name.

On the Brick, the snapshot translation check applies the renderer's device wording to recorded translations before
matching wrapped lines (Pocket → Brick, HOME → MENU), retaining raw wording for states that select another device.
It recognizes rejoined pieces of known translations and wrapped tails of fact sentences already kept in English.
Untranslated pattern parts are still checked separately;
status-file page identifiers belong in `skip.txt`, and the literal hostname `pocket-brick` belongs in `keep.txt`.

| File | What it holds |
|---|---|
| `assets/i18n/de.tsv` | `English<TAB>German`, one line each, compiled into both programs. Placeholders for strings with numbers or names: `{n}` `{m}` `{k}` `{n2}`… a number, `{s}` `{s2}`… text kept as it is (a game, a network), `{t}` `{t2}`… text looked up in the table in turn ("Set to {t}" makes "Set to Dark" "Auf Dunkel gestellt"). The German side may put them in any order. `\n` is a line break. A `!` in front of the English (`!{t} and {t2}`) uses a pattern only when every `{t}` is a line of the table, so a short one doesn't take a game's name apart ("Rock and Roll Racing"). A `{s}` never takes in " · " or the end of a sentence; a paragraph of sentences the table has is translated sentence by sentence. Lines that don't parse are left out (and printed); the unit tests refuse them |
| `assets/i18n/es.tsv` | `English<TAB>Spanish`, the same lines as `de.tsv` in the same order (complete before a release), the same placeholders |
| `assets/i18n/pt.tsv` | `English<TAB>Brazilian Portuguese` (language code `pt`, shown as "Português (Brasil)"), the same lines and placeholders; any `pt` locale starts it. |
| `assets/i18n/fr.tsv` | `English<TAB>French` (language code `fr`, shown as "Français"; "tu", « guillemets » and `? ! : ; %` after a no-break space U+00A0, which `Text::wrap` never breaks at), the same lines and placeholders; any `fr` locale starts it. `brick-de.tsv`, `brick-es.tsv`, `brick-pt.tsv` and `brick-fr.tsv` hold the few lines only the Brick build adds |
| `assets/i18n/it.tsv` | `English<TAB>Italian` (language code `it`, shown as "Italiano"; "tu"), the same lines and placeholders; any `it` locale starts it. `brick-it.tsv` holds its Brick-only lines |
| `assets/i18n/ko.tsv` | `English<TAB>Korean` (language code `ko`, shown as "한국어"), started empty: `Lang::Ko` is on the row with `complete: false`, so every line it lacks is English and the checks that want every line in every language (`Lang::complete`, `SHIPPED` in `src/i18n.rs`) leave it out until it is translated; set `complete: true` then: the completeness checks (`shipped` in `src/i18n.rs`) and the Korean text-fit matrix (`tests/text_size.rs`, with `ko.tsv`'s lines; `KO_PLACEHOLDER_MATRIX=1` runs it with placeholder lines before) take it by themselves. Until then it is not offered (`Lang::offered`: not on the Language row, the welcome's pills or Android's first start, and a Korean system or phone starts in English); `POCKETUI_LANG_PREVIEW=1` or `POCKETUI_I18N_TABLE=ko:<file>` show it. `brick-ko.tsv` for its Brick-only lines |
| `assets/i18n/zh.tsv` | `English<TAB>Simplified Chinese` (language code `zh`, shown as "简体中文"), started empty like `ko.tsv` (`Lang::Zh`, `complete: false`): not offered until it is complete, and only where the Chinese font files are (`Lang::paintable`); `POCKETUI_LANG_PREVIEW=1` or `POCKETUI_I18N_TABLE=zh:<file>` show it, `ZH_PLACEHOLDER_MATRIX=1` runs the text-fit matrix with placeholder lines. A `zh_CN`, `zh_SG` or `zh-Hans` system starts in it; `zh_TW`, `zh_HK`, `zh_MO` and `zh-Hant` (Traditional Chinese) start in English. `brick-zh.tsv` for its Brick-only lines |
| `assets/i18n/keep.txt` | Strings shown in English on purpose: names, brands, addresses; `re:` lines are patterns (`^` `$` `.*`, `\d` digits, `\` for a literal character) |
| `assets/i18n/skip.txt` | Strings the extraction script finds that are never painted on their own: log lines, keys of other programs' files, pieces of longer strings the table translates whole. The script itself already leaves out test-only modules (declared under a `cfg` that needs `test`, also through `#[path]`), `key=value` log lines, HTTP headers with q-values, file names of fonts, pictures and archives, and option keys with `_` or a CamelCase part after a hyphen (`scripts/test-i18n-extract.py`) |
| `scripts/i18n-extract.py` | Lists the strings of `src/` that read like words for a person and the ones without a German line (`--stub`: as table lines to fill in; `--summary`: only the numbers; `--check`: exit 1 if one is missing, and a warning for lines `de.tsv` has and `es.tsv`/`pt.tsv`/`fr.tsv`/`it.tsv` lack; `--stale`: table lines whose English the source no longer has) |
| `tests/i18n_snapshots.rs`, `tests/i18n-states.txt`, `tests/spanish.rs`, `tests/portuguese.rs`, `tests/french.rs`, `tests/italian.rs` | The test (above) and the snapshot states it renders in each language; the Spanish, Portuguese and French specifics |
| `tests/settings_value_text.rs` | Settings at 640x480 in Large text (Barlow and Retro): no string with a translation is painted in English, nor a piece of one cut with "…". A row's value that doesn't fit is cut from its translation (`settings_values::fit_translated`), never from the English, because the painter looks the painted piece up and a piece of a sentence has no line |
| `scripts/i18n-shots.sh` | The same states as contact sheets (`SHOT_LANG=es` for Spanish, `SHOT_LANG=pt` for Portuguese, `SHOT_LANG=fr` for French, `SHOT_LANG=it` for Italian), dark and light; lists what is cut short or runs past the edge only in German |

### Adding or changing a string

1. Write the English string in the code as usual.
2. Run `scripts/i18n-extract.py`. It prints the numbers and every string without a German line, with its file and
   line; `scripts/i18n-extract.py --stub` prints them as table lines to fill in.
3. Translate in `assets/i18n/de.tsv`, in the section of its page, with the words of the
   [glossary](../i18n-glossary.md). German is required in the merge gate (German is the test language), and every line keeps
   its placeholders. Add `es.tsv`, `pt.tsv`, `fr.tsv` and `it.tsv` too when you can; a missing Spanish, Portuguese, French or Italian line shows English, is
   only a warning (`i18n-extract.py --check`, `sh scripts/bookkeeping.sh` in the nightly run) and is filled before a
   release: all gaps are filled in one commit, then `scripts/release-check.sh` holds every language complete. A format string comes out of the script with `{s}` for each hole: make it `{n}` for a
   number and `{t}` for a value the table translates, keep `{s}` for a name. Put a name into `keep.txt` and a log
   line or a key into `skip.txt` instead. Every string painted is looked up, game names and descriptions too: a line
   of only `{s}` holes and a short word (`{s} of {s2}`) turns "The Legend of Zelda" into "The Legend von Zelda".
   Anchor it with a number or more words (`{n} {s} of {n2} {s2}` for "41.2 GB of 63.9 GB"); `i18n`'s test
   `the_names_kept_in_english_stay_english` runs `keep.txt`'s names through the table. Game names have a structural
   guard besides: the places that make a game's name (`library::load_with`, `library_cache::read`,
   `library::shelf_name`, the play history) hand it to `i18n::learn_names`, and a learned name is painted as it is,
   whatever the table has for the same words ("Black" is the Look page's word, "Time to Play" fits "{t} to {t2}";
   `tests/game_names.rs`). A name made only to be compared (`library::display_name` for the picture catalogue's
   matching) teaches nothing, and a new place that paints names it makes itself should call `learn_names` or
   `shelf_name`. The price: a word of the interface that is also the name of a game on this Pocket stays English.
4. Run `cargo test --release --test i18n_snapshots`. It fails, naming the strings (and the states), when a string
   of `src/` has no line, or when a German snapshot of `tests/i18n-states.txt` paints a string without one. The
   second catches what the script can't see: strings put together at run time. Add the states of a new page to
   `tests/i18n-states.txt`.
5. Look at the page in German, dark and light: `scripts/i18n-shots.sh` writes contact sheets of every state to
   `screenshots/i18n-de/`, with `cut-de-only.txt` and `overflow-de-only.txt` (strings cut short with "…", or drawn
   past the right edge, in German but not in English). German runs about a third longer than English. The text has
   to fit where the English fits; cut short only where the English is cut short too. Shorten the German before you
   touch the layout. Overlaps (a long label running into its value) only show on the sheets.

A changed English string loses its German line until the table is changed with it; the test says so. After merging
a branch with new pages, do the same: `scripts/i18n-extract.py --stub`, translate, add the new pages' states, run the
test, look at the contact sheets.

### What it costs

English costs one atomic load per painted string (4-5 ns). In German a string painted in the frame before costs one
hash look-up and no allocation: 23-30 ns for a line of the table, 27-32 ns for one a pattern made, 45-50 ns for a
name that isn't in it (build computer, a shared x86 machine, `cargo run --release --example i18n_cost`; measuring the
same string's width takes 360-420 ns). Only the first sight of a string that is not a line of the table runs the
patterns, 6-9 µs, once per painter (`i18n::Cache`). `build_i18n.rs` packs the nine tables at build time into one
deduplicated English key list and nine zlib-compressed language value lists (~0.9 MiB total instead of 5.1 MiB raw),
plus a tiny two-string table for `pocket-splash`. When a non-English language is chosen, only the shared keys and that
language are unpacked lazily on a background thread (about 2-4 ms on the build computer), so English costs nothing; if
the first frame needs translated text before the worker finishes, it waits only for that single language rather than all
nine. The Mini V2 is slower; measure there before relying on these numbers.

## Korean and Chinese letters

Barlow, Departure Mono and Pixelify have no hangul. `src/text_fallback.rs` ships two Korean fonts, compiled in and read with
ttf-parser one glyph at a time (never loaded whole through fontdue): **Galmuri11** for the Retro style (both letter sets:
whole screen pixels per Galmuri pixel, the syllable on the baseline, one pixel down next to Departure Mono's capitals; at
Departure Mono's half step on 640x480 and 720x720 one screen pixel, 11 px next to its 12 px capitals) and
**Noto Sans KR** for Barlow and store themes (fitted to the capitals like the system's CJK font). Both are cut to the 2,350
syllables of KS X 1001, the jamo and a few marks by `scripts/korean-fonts.py` (474 + 265 KB). A Korean letter goes to them
before the system's CJK font, so it looks the same on every handheld; a syllable outside the set falls back to the system
font, else to Latin letters (`latinise`). Their glyphs share the fallback cache's limit (`FALLBACK_BYTES`, 8 MB).

Ideographs, kana, CJK punctuation and full-width forms (`is_cjk`) come from two Chinese fonts: **Fusion Pixel Font 12px**
(Simplified Chinese forms) for Retro, on the same pixel grid and line as Galmuri, and **Noto Sans SC** for Barlow, cut to
GB 2312's 6,763 hanzi, JIS X 0208's 6,355 kanji, the kana and the marks by `scripts/cjk-fonts.py` (1.5 + 2.3 MB). Too big
to compile into each of the three programs, they are **files** next to the programs (`fonts/` in a release's folder, the
Brick's `app/fonts`, Android's files folder; `text_fallback::shipped_dir`, `POCKETUI_FONTS_DIR` to point elsewhere or
`off`), put there by `scripts/shipped-fonts.sh` in every package (app archive, install zip, card install, SD image, Brick
card, `dev.sh deploy`). They paint the Chinese interface and every Japanese or Chinese game name on every handheld, the
Brick too (before, Latin letters there). A Japanese interface takes the same fonts in their Japanese forms first (`FusionPixel12-ja-CJK.otf`, `NotoSansJP-Regular-CJK.otf`, `scripts/cjk-fonts.py --ja`: JIS X 0208's kanji and the kana; `Text` draws ideographs anew when the language changes), a hanzi they lack from the Chinese pair. Chinese is offered only where the files are (`Lang::paintable`); a card without
them gets English, and names written in Latin letters as before. Tests of that case use `Text::without_own_cjk`.

Lines break between words (`line_units` in `src/text.rs`), and a word wider than the line between letters. Inside a word of
Chinese or Japanese a line breaks between any two ideographs or kana, with kinsoku (no line starting with 。，、」） or a
small kana, none ending with 「（): `zh.tsv` needs no spaces between words, and wants none. Latin letters in such a word
("Wi-Fi设置") stay together; keep a space around key names ("按 A 继续"), as the other tables do.
