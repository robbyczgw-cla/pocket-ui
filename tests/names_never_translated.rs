//! Compare the real name painters with their literal-language reference. The reference uses
//! exactly the same fitting/truncation, so this checks names rather than prescribing layout.
use pocket_ui::{cabinet_art::Look, game_card::CardData, gamedb::GameDb, gfx::Canvas, i18n::{self, Lang}, media::{self, Medium}, text::{Face, Text}, title_block};
use std::collections::BTreeSet;

fn corpus() -> BTreeSet<String> {
    let mut names = BTreeSet::from(["Golden Sun".into(), "Game Boy".into(), "Game Boy Advance".into(), "Game Boy Color".into(), "Black: Sun".into(), "Time to Play".into()]);
    let mut db = GameDb::embedded();
    let systems: Vec<_> = db.systems().into_iter().map(str::to_string).collect();
    for system in systems {
        for game in &db.system(&system).unwrap().games {
            names.insert(game.label.clone());
            names.extend(game.aliases.iter().cloned());
        }
    }
    // Read fixture declarations without loading a library: load() teaches names globally,
    // which would hide metadata titles encountered before a library has learned them.
    let out = std::process::Command::new("python3").args(["-I", "tests/name-corpus.py"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for line in String::from_utf8(out.stdout).unwrap().lines() {
        let path = std::path::Path::new(line);
        let rom = path.extension().and_then(|s| s.to_str()).is_some_and(|ext| ["gb", "gbc", "gba", "sfc", "smc", "zip", "z64", "n64", "nds", "3ds", "cia", "nes", "md", "bin", "gen", "chd", "cue", "m3u", "iso", "cso", "rvz", "sh", "ps3", "wua", "wud", "rpx", "xiso", "sms", "gg", "pce", "ngp"].contains(&ext));
        let stem = if rom { path.file_stem().and_then(|s| s.to_str()).unwrap_or(line) } else { line };
        names.insert(pocket_ui::library::display_name(stem));
    }
    for part in include_str!("../deploy/brick/es_systems.cfg").split("<fullname>").skip(1) {
        names.insert(part.split("</fullname>").next().unwrap().into());
    }
    for console in pocket_ui::consoles::all() {
        names.insert(console.name.clone());
        names.extend(console.aka.iter().cloned());
    }
    names.retain(|n| !n.is_empty());
    names
}

fn paint(text: &mut Text, title: &str, path: usize, buf: &mut [u32]) {
    buf.fill(0);
    let mut c = Canvas::new(buf, 240, 240);
    match path {
        0 => pocket_ui::game_info::paint_title_card(&mut c, text, &CardData { title: title.into(), ..Default::default() }, None, (0, 0, 120, 180)),
        1 => {
            let (px, lines) = text.card_name(title, 100);
            for (i, line) in lines.iter().enumerate() {
                let w = text.literal(|text| text.width(Face::Title, px, line));
                text.draw_name(&mut c, Face::Title, px, 120 - w / 2, 50 + i as i32 * 44, 0xffffff, line);
            }
        }
        2 => {
            let p = media::spine(text, Medium::Gb, 0.5, Look { color: 0x555555, band: 0x777777, plastic: 0xaaaaaa, tape: false }, title);
            for (to, from) in c.pixels_mut().iter_mut().zip(p.px) { *to = from; }
        }
        3 => {
            let lines = title_block::name_layout_in(text, Face::Title, 50, title, 160, 170);
            title_block::paint(text, &mut c, Face::Title, &lines, 120, 55, 0xffffff, 0xaaaaaa, true);
        }
        _ => {
            let p = media::front(text, Medium::GenericCart, 0.5, Look { color: 0x555555, band: 0x777777, plastic: 0xaaaaaa, tape: false }, title, None, None, title);
            for (to, from) in c.pixels_mut().iter_mut().zip(p.px) { *to = from; }
        }
    }
}

#[test]
fn every_database_fixture_and_system_name_stays_literal_in_de_and_es() {
    let _language = i18n::for_this_thread(Lang::En);
    let names = corpus();
    for name in &names { assert_eq!(media::printed_title(name, true), name.as_str()); }
    eprintln!("name corpus: {} names, 5 painters, DE + ES", names.len());

    let mut all_names: Vec<&str> = vec!["Black", "Sun", "Golden Sun", "Game Boy Advance", "Black: Sun"];
    all_names.extend(names.iter().map(String::as_str));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
    let chunk_size = all_names.len().div_ceil(threads).max(1);
    for lang in [Lang::De, Lang::Es] {
        lang.table().unwrap();
        std::thread::scope(|s| {
            for chunk in all_names.chunks(chunk_size) {
                s.spawn(move || {
                    let _lang = i18n::for_this_thread(lang);
                    let mut actual = Text::builtin();
                    let mut reference = Text::builtin();
                    reference.set_translate(false);
                    let mut a = vec![0; 240 * 240];
                    let mut b = a.clone();
                    for &name in chunk {
                        assert_eq!(actual.fit_name(Face::Title, 37, name, 100), reference.fit_name(Face::Title, 37, name, 100), "compact metadata name: {lang:?}: {name}");
                        assert_eq!(actual.wrap_name(Face::Title, 37, name, 100), reference.wrap_name(Face::Title, 37, name, 100), "wrapped metadata name: {lang:?}: {name}");
                        for path in 0..5 {
                            paint(&mut actual, name, path, &mut a);
                            paint(&mut reference, name, path, &mut b);
                            assert!(a == b, "translated name: {lang:?} path {path}: {name}");
                            assert!(actual.translating(), "name painter changed its caller");
                            assert!(!reference.translating(), "literal caller changed");
                        }
                    }
                });
            }
        });
        i18n::set(lang);
        let mut ui = i18n::Cache::default();
        assert_ne!(&*ui.get("Settings"), "Settings", "our UI still translates");
        assert_ne!(&*ui.get("Sun"), "Sun", "a title fragment must not teach the UI a weekday name");
    }
}

#[test]
fn wrapped_names_keep_their_language_at_both_fonts_and_text_sizes() {
    use pocket_ui::{font_style::FontStyle, type_scale::{self, TextSize}};
    let _language = i18n::for_this_thread(Lang::En);
    for lang in [Lang::De, Lang::Es] {
        i18n::set(lang);
        lang.table().unwrap();
        for font in [FontStyle::Barlow, FontStyle::Retro] {
            for size in [TextSize::Normal, TextSize::Large] {
                type_scale::set(size);
                let mut actual = Text::builtin().pinned_to(font);
                let mut reference = Text::builtin().pinned_to(font);
                reference.set_translate(false);
                let mut a = vec![0; 240 * 240];
                let mut b = a.clone();
                for name in ["Golden Sun", "Game Boy Advance", "Game Boy Color", "HOME Pocket - Black"] {
                    assert_eq!(actual.literal(|text| text.translated(name).to_string()), name);
                    for path in 0..5 {
                        paint(&mut actual, name, path, &mut a);
                        paint(&mut reference, name, path, &mut b);
                        assert!(a == b, "{lang:?} {font:?} {size:?} path {path}: {name}");
                        assert!(actual.translating());
                        assert!(!reference.translating());
                    }
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
}

#[test]
fn our_labels_on_cases_still_translate_while_names_with_the_same_words_do_not() {
    use pocket_ui::shelf::Item;
    let _language = i18n::for_this_thread(Lang::En);
    for item in [Item::Game(0, 0), Item::Recent(0), Item::System(0), Item::Sticker(1)] {
        assert!(item.title_is_name());
    }
    // A smart shelf's case gets its name as the heading does (`curator::lens::shelf_shown_name`): the Lens's own words
    // translated, under the heading's "Rennspiel" (the case said "Racing"); a typed name comes marked to stay.
    for item in [Item::Favorites, Item::Search, Item::JustPlay, Item::Streaming, Item::SmartShelf(0)] {
        assert!(!item.title_is_name());
    }
    let look = Look { color: 0x555555, band: 0x777777, plastic: 0xaaaaaa, tape: false };
    for (lang, labels) in [
        (Lang::De, [("Search", "Suchen"), ("Favourites", "Favoriten"), ("Just Play", "Einfach spielen")]),
        (Lang::Es, [("Search", "Buscar"), ("Favourites", "Favoritos"), ("Just Play", "Jugar ya")]),
    ] {
        i18n::set(lang);
        lang.table().unwrap();
        let mut text = Text::builtin();
        for (source, translated) in labels {
            // The same word can be a game name or our UI wording. Its origin decides.
            i18n::learn_names([source]);
            assert_eq!(media::printed_title(source, true), source);
            let label = media::printed_title(source, false);
            assert_eq!(label, translated, "our own UI label in {lang:?}");
            let actual = media::spine(&mut text, Medium::Keep, 0.5, look, &label);
            let expected = media::spine(&mut text, Medium::Keep, 0.5, look, translated);
            assert!(actual.px == expected.px, "rendered UI label in {lang:?}: {source}");
            assert!(text.translating());
        }
        // A smart shelf the Lens named "Racing": its case and spine read as its heading, in the interface's language.
        let shelf = Item::SmartShelf(0);
        let heading = i18n::tr("Racing");
        assert_ne!(heading, "Racing", "{lang:?} has the word");
        assert_eq!(media::printed_title("Racing", shelf.title_is_name()), heading, "smart shelf's case in {lang:?}");
        let typed = i18n::as_typed("Racing");
        assert_eq!(media::printed_title(&typed, shelf.title_is_name()), typed, "a typed name stays as typed in {lang:?}");
    }
}

#[test]
fn mixed_card_metadata_and_the_no_match_choice_still_translate_our_words() {
    use pocket_ui::{game_card::{Card, ChoiceRow}, gamedb::Choice};
    let _language = i18n::for_this_thread(Lang::En);
    for lang in [Lang::De, Lang::Es] {
        i18n::set(lang);
        lang.table().unwrap();
        let paint = |players: &str, no_match: Option<(&str, &str)>| {
            let mut card = Card::new(CardData {
                title: "Black: Sun".into(), system: "Game Boy".into(), year: Some(2001),
                players: Some(players.into()), ..Default::default()
            });
            if let Some((title, meta)) = no_match {
                card.open_chooser(vec![ChoiceRow { title: title.into(), meta: meta.into(), choice: Choice::NoEntry, current: true }]);
            }
            let mut pixels = vec![0; 1280 * 800];
            card.paint(&mut Canvas::new(&mut pixels, 1280, 800), &mut Text::builtin(), None, None);
            pixels
        };
        let players = i18n::tr("1 player or more");
        assert_ne!(players, "1 player or more", "the player count is UI copy");
        let player_copy = paint("1 player or more", None) == paint(&players, None);
        let no_match = i18n::tr("None of these");
        let no_facts = i18n::tr("No facts for this game");
        assert_ne!(no_match, "None of these");
        assert_ne!(no_facts, "No facts for this game");
        let choice_copy = paint(&players, Some(("None of these", "No facts for this game"))) == paint(&players, Some((&no_match, &no_facts)));
        assert!(player_copy && choice_copy, "{lang:?}: player-count UI translated={player_copy}, no-match UI translated={choice_copy}; only names are literal");
    }
}

#[test]
fn card_and_info_meta_translate_experimental_note_in_all_nine_languages() {
    use pocket_ui::{game_box::{BoxView, Inputs}, game_card::Card, game_info::InfoView};
    let source = "Sega Dreamcast (experimental)";
    let look = Look { color: 0x555555, band: 0x777777, plastic: 0xaaaaaa, tape: false };
    let inputs = Inputs { medium: Medium::of("dreamcast"), kind: Medium::of("dreamcast").game(), look, front: None, game: None, cover: None, console: None, back: None, back_zoom: None, moving: &[] };
    let nine = Lang::ALL.into_iter().filter(|&l| l != Lang::En);
    for lang in nine {
        // Per-iteration thread guard ignores POCKETUI_LANG; CJK fonts in assets/fonts are required for pixel checks.
        assert!(lang.paintable(), "{lang:?}: CJK fonts required in assets/fonts for pixel comparison");
        let _lang = i18n::for_this_thread(lang);
        lang.table().unwrap();
        let expected = i18n::tr_system_in(lang, source);
        let paint_card_label = |system: &str, translate: bool| {
            let mut card = Card::new(CardData {
                title: "Virtua Tennis 2".into(),
                system: system.into(),
                year: Some(2001),
                ..Default::default()
            });
            let mut text = Text::builtin();
            text.set_translate(translate);
            let mut pixels = vec![0; 1280 * 800];
            card.paint(&mut Canvas::new(&mut pixels, 1280, 800), &mut text, None, None);
            // Isolate the paper-label meta line (meta_y = 258 on 1280x800, clear of title at 208 and foot at 364).
            pixels[225 * 1280..280 * 1280].to_vec()
        };
        let paint_info_meta = |system: &str, translate: bool| {
            let data = CardData {
                title: "Virtua Tennis 2".into(),
                system: system.into(),
                year: Some(2001),
                ..Default::default()
            };
            let mut view = InfoView::default();
            let mut text = Text::builtin();
            text.set_translate(translate);
            let mut pixels = vec![0; 1280 * 800];
            view.paint(&mut Canvas::new(&mut pixels, 1280, 800), &mut text, &data, None, None);
            // Isolate the title + metadata header band (top 260 rows, excluding facts/hints).
            pixels[0..260 * 1280].to_vec()
        };
        let paint_box_back = |system: &str, translate: bool| {
            let mut card = Card::new(CardData {
                title: "Virtua Tennis 2".into(),
                system: system.into(),
                year: Some(2001),
                ..Default::default()
            });
            let mut bx = BoxView::new();
            bx.back = true;
            card.boxed = Some(bx);
            let mut text = Text::builtin();
            text.set_translate(translate);
            let mut pixels = vec![0; 1280 * 800];
            card.paint_box(&mut Canvas::new(&mut pixels, 1280, 800), &mut text, &inputs, None);
            // Return (box top header band, box back body+footer excluding hints).
            (pixels[0..100 * 1280].to_vec(), pixels[100 * 1280..720 * 1280].to_vec())
        };
        // With translation on, passing the English "(experimental)" system name must paint the
        // exact same pixels as passing the already-translated system name in all 9 languages.
        assert!(paint_card_label(source, true) == paint_card_label(&expected, true), "{lang:?}: card label meta left (experimental) untranslated (expected {expected})");
        assert!(paint_info_meta(source, true) == paint_info_meta(&expected, true), "{lang:?}: info meta left (experimental) untranslated (expected {expected})");
        let (box_head_src, box_body_src) = paint_box_back(source, true);
        let (box_head_exp, box_body_exp) = paint_box_back(&expected, true);
        assert!(box_head_src == box_head_exp, "{lang:?}: box top bar left (experimental) untranslated (expected {expected})");
        assert!(box_body_src == box_body_exp, "{lang:?}: box back footer left (experimental) untranslated (expected {expected})");
        // In every language where "(experimental)" differs from English, it must actually change the painted pixels.
        if expected != source {
            assert!(paint_card_label(source, true) != paint_card_label(source, false), "{lang:?}: card label meta painted English {source}");
            assert!(paint_info_meta(source, true) != paint_info_meta(source, false), "{lang:?}: info meta painted English {source}");
            let (box_head_raw, box_body_raw) = paint_box_back(source, false);
            assert!(box_head_src != box_head_raw, "{lang:?}: box top bar painted English {source}");
            assert!(box_body_src != box_body_raw, "{lang:?}: box back footer painted English {source}");
        }
        // A console name without "(experimental)" stays literal even when the word is in the UI table ("Arcade" in ja/ko/zh).
        let arcade_ui = i18n::tr_in(lang, "Arcade");
        if arcade_ui != "Arcade" {
            assert!(paint_card_label("Arcade", true) != paint_card_label(&arcade_ui, true), "{lang:?}: card label translated plain console name Arcade -> {arcade_ui}");
            assert!(paint_info_meta("Arcade", true) != paint_info_meta(&arcade_ui, true), "{lang:?}: info meta translated plain console name Arcade -> {arcade_ui}");
        }
    }
}

#[test]
fn printed_card_lines_fit_at_the_uniform_size_returned_to_the_painter() {
    use pocket_ui::{font_style::FontStyle, type_scale::{self, TextSize}};
    let _language = i18n::for_this_thread(Lang::En);
    for font in [FontStyle::Barlow, FontStyle::Retro] {
        for size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(size);
            let mut text = Text::builtin().pinned_to(font);
            for room in [100, 222] {
                for title in ["Need for Speed - Hot Pursuit 2", "007: Licence to Kill", "The Legend of Zelda - Ocarina of Time"] {
                    let (px, lines) = text.card_name(title, room);
                    for line in lines {
                        let width = text.literal(|text| text.width(Face::Title, px, &line));
                        assert!(width <= room, "{font:?} {size:?}: {title}: {line} at {px}px is {width}px, room {room}");
                    }
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
}

/// A name the player typed out of our own words (a smart shelf called "Racing", `curator::lens::shelf_shown_name`) is
/// painted as typed by the translating painter, in every language: the same width and pixels as the literal name,
/// though the table has the words.
#[test]
fn typed_names_made_of_our_words_paint_as_typed() {
    let _language = i18n::for_this_thread(Lang::En);
    for lang in [Lang::De, Lang::Es, Lang::Fr] {
        i18n::set(lang);
        lang.table().unwrap();
        let mut text = Text::builtin();
        for typed in ["Racing", "All games", "Rated 4 and up", "Racing · Couch co-op", "Shoot 'em up"] {
            let marked = i18n::as_typed(typed);
            assert_eq!(marked.replace(i18n::NAME_MARK, ""), typed);
            if typed == "Racing" {
                assert_ne!(i18n::tr(typed), typed, "the table has it in {lang:?}: the test means something");
            }
            let (w, h) = (560usize, 64usize);
            let (mut a, mut b) = (vec![0u32; w * h], vec![0u32; w * h]);
            let painted = text.draw(&mut Canvas::new(&mut a, w as u32, h as u32), Face::Title, 30, 4, 44, 0xffffff, &marked);
            let literal = text.literal(|t| t.draw(&mut Canvas::new(&mut b, w as u32, h as u32), Face::Title, 30, 4, 44, 0xffffff, typed));
            assert_eq!(painted, literal, "{typed} in {lang:?}: width");
            assert!(a == b, "{typed} in {lang:?}: painted as typed");
            let literal_width = text.literal(|t| t.width(Face::Title, 30, typed));
            assert_eq!(text.width(Face::Title, 30, &marked), literal_width, "{typed} measures the same in {lang:?}");
        }
    }
}
