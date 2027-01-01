//! The 0.8.0 "New in this version" cards (Real box pictures from ScreenScraper, Shelves by series) keep every word whole
//! in every language, both type styles and both text sizes, at 640x480, on the Brick's 1024x768 and a 1920x1080 screen:
//! the title, the line, the way to the setting and, on ScreenScraper's card, what it sends (`features::NOTES`), its four
//! kinds and its example's game and credit. A player who reads
//! half of the privacy line has not been told what is sent.
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
};
use pocket_ui::i18n::{self, Lang};
include!("common/root.rs");

#[derive(Clone)]
struct ShotSpec {
    state: String,
    resolution: &'static str,
    lang: &'static str,
    font: &'static str,
    size: &'static str,
    android: bool,
}

impl ShotSpec {
    fn new(state: impl Into<String>, resolution: &'static str, lang: &'static str, font: &'static str, size: &'static str) -> Self {
        Self::on(state, resolution, lang, font, size, false)
    }

    fn on(state: impl Into<String>, resolution: &'static str, lang: &'static str, font: &'static str, size: &'static str, android: bool) -> Self {
        Self { state: state.into(), resolution, lang, font, size, android }
    }
}

struct Scene {
    dir: tempfile::TempDir,
    stub: std::process::Child,
}
impl Drop for Scene {
    fn drop(&mut self) { let _ = self.stub.kill(); let _ = self.stub.wait(); }
}
impl Scene {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let out = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(),
                // Proof pictures in the other appearance: `POCKETUI_TEXT_FIT_APPEARANCE=light`.
                &std::env::var("POCKETUI_TEXT_FIT_APPEARANCE").unwrap_or_else(|_| "dark".into())]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let socket = dir.path().join("wl");
        let stub = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap();
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
        Self { dir, stub }
    }

    fn binary() -> PathBuf {
        std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| env!("CARGO_BIN_EXE_pocket-ui").into())
    }

    /// Single-process render of one snapshot, used as the reference oracle in the batch-equivalence test.
    fn shot_single(&self, spec: &ShotSpec, with_png: bool) -> (String, String) {
        let root = self.dir.path();
        let name = format!(
            "single-{}-{}-{}-{}-{}-{}",
            spec.state.replace([':', ',', ' '], "-"),
            spec.resolution, spec.lang, spec.font, spec.size,
            if spec.android { "and" } else { "lin" }
        );
        let png = root.join(format!("{name}.png"));
        let seen = root.join(format!("{name}.txt"));
        let boxes = root.join(format!("{name}.box"));
        let mut cmd = Command::new(Self::binary());
        if spec.android { cmd.env("POCKETUI_ANDROID_PROFILE", "1"); }
        let out = cmd.args(["--snapshot", &spec.state]).arg(&png)
            .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SCREENSCRAPER_ROW", "1")
            .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
            .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", spec.resolution)
            .env("POCKETUI_SNAPSHOT_PNG", if with_png { "1" } else { "0" })
            .env("POCKETUI_LANG", spec.lang).env("POCKETUI_FONT", spec.font).env("POCKETUI_TEXT_SIZE", spec.size)
            .env("POCKETUI_RETRO", if spec.font == "barlow" { "off" } else { "cocoa" })
            .env("POCKETUI_RETRO_LETTERS", if spec.font == "pixelify" { "pixelify" } else { "departure" })
            .env("POCKETUI_VISIBLE_TEXT", &seen).env("POCKETUI_TEXT_BOXES", &boxes)
            .output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let res = (fs::read_to_string(&seen).unwrap(), fs::read_to_string(&boxes).unwrap());
        let _ = fs::remove_file(&png);
        let _ = fs::remove_file(&seen);
        let _ = fs::remove_file(&boxes);
        res
    }

    /// Renders every requested snapshot via grouped `--snapshot-batch` workers, skipping unused PNG encoding
    /// unless `POCKETUI_TEXT_FIT_PROOF` is set. Results are returned in the exact order of `specs`.
    fn shots(&self, specs: &[ShotSpec]) -> Vec<(String, String)> {
        if specs.is_empty() {
            return Vec::new();
        }
        let proof = std::env::var_os("POCKETUI_TEXT_FIT_PROOF").map(PathBuf::from);
        let want_png = proof.is_some();
        if let Some(dir) = &proof {
            fs::create_dir_all(dir).unwrap();
        }

        // Group by (android, state, font) so each worker keeps one Android profile, one state (no cross-state
        // globals), and one font (no font-cache flushes), then order by resolution and Japanese-last so the
        // glyph cache stays hot across every language and text size.
        let mut groups: BTreeMap<(bool, String, &'static str), Vec<usize>> = BTreeMap::new();
        for (idx, s) in specs.iter().enumerate() {
            groups.entry((s.android, s.state.clone(), s.font)).or_default().push(idx);
        }
        let mut batches: Vec<(usize, bool, Vec<usize>)> = Vec::with_capacity(groups.len());
        for (batch_id, ((android, _, _), mut indices)) in groups.into_iter().enumerate() {
            indices.sort_by_key(|&i| {
                let s = &specs[i];
                (s.resolution, s.lang == "ja", s.lang, s.size)
            });
            batches.push((batch_id, android, indices));
        }

        let root = self.dir.path().to_path_buf();
        let bin = Self::binary();
        let queue = Arc::new(Mutex::new(batches));
        let results: Arc<Mutex<Vec<Option<(String, String)>>>> = Arc::new(Mutex::new(vec![None; specs.len()]));
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(4)).min(queue.lock().unwrap().len().max(1));

        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers);
            for _ in 0..workers {
                let queue = Arc::clone(&queue);
                let results = Arc::clone(&results);
                let root = root.clone();
                let bin = bin.clone();
                let proof = proof.clone();
                handles.push(scope.spawn(move || loop {
                    let Some((batch_id, android, indices)) = queue.lock().unwrap().pop() else { break };
                    let mut tsv = String::new();
                    let mut paths = Vec::with_capacity(indices.len());
                    for &idx in &indices {
                        let s = &specs[idx];
                        let name = format!(
                            "b{batch_id}-{idx}-{}-{}-{}-{}-{}",
                            s.state.replace([':', ',', ' '], "-"),
                            s.resolution, s.lang, s.font, s.size
                        );
                        let png = root.join(format!("{name}.png"));
                        let seen = root.join(format!("{name}.txt"));
                        let boxes = root.join(format!("{name}.box"));
                        let retro = if s.font == "barlow" { "off" } else { "cocoa" };
                        let letters = if s.font == "pixelify" { "pixelify" } else { "departure" };
                        tsv.push_str(&format!(
                            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                            s.state, s.resolution, s.lang, s.font, retro, letters, s.size,
                            png.display(), seen.display(), boxes.display()
                        ));
                        paths.push((idx, png, seen, boxes));
                    }
                    let spec_file = root.join(format!("batch-{batch_id}.tsv"));
                    fs::write(&spec_file, &tsv).unwrap();

                    let mut cmd = Command::new(&bin);
                    if android { cmd.env("POCKETUI_ANDROID_PROFILE", "1"); } else { cmd.env_remove("POCKETUI_ANDROID_PROFILE"); }
                    let out = cmd.args(["--snapshot-batch"]).arg(&spec_file)
                        .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_SCREENSCRAPER_ROW", "1")
                        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
                        .env("POCKETUI_SNAPSHOT_FROZEN", "1")
                        .env("POCKETUI_SNAPSHOT_PNG", if want_png { "1" } else { "0" })
                        .env_remove("POCKETUI_SNAPSHOT_SIZE")
                        .env_remove("POCKETUI_LANG").env_remove("POCKETUI_FONT").env_remove("POCKETUI_TEXT_SIZE")
                        .env_remove("POCKETUI_RETRO").env_remove("POCKETUI_RETRO_LETTERS")
                        .env_remove("POCKETUI_VISIBLE_TEXT").env_remove("POCKETUI_TEXT_BOXES")
                        .output().unwrap();
                    assert!(out.status.success(), "batch {batch_id} failed: {}", String::from_utf8_lossy(&out.stderr));

                    // Verify every job in the batch actually rendered through `write_png`.
                    let marker_prefix = if want_png { "wrote " } else { "no png " };
                    let rendered: HashSet<String> = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .filter_map(|l| l.strip_prefix(marker_prefix).map(str::to_string))
                        .collect();

                    let mut local = Vec::with_capacity(paths.len());
                    for (idx, png, seen, boxes) in paths {
                        assert!(
                            rendered.contains(&png.display().to_string()),
                            "batch {batch_id} job {idx} ({}) did not reach write_png",
                            specs[idx].state
                        );
                        if want_png {
                            assert!(png.exists(), "batch {batch_id} job {idx} did not write {}", png.display());
                        }
                        let shown = fs::read_to_string(&seen).unwrap_or_else(|e| panic!("missing {}: {e}", seen.display()));
                        let box_text = fs::read_to_string(&boxes).unwrap_or_else(|e| panic!("missing {}: {e}", boxes.display()));
                        if let Some(dir) = &proof {
                            for path in [&png, &seen, &boxes] {
                                fs::copy(path, dir.join(path.file_name().unwrap())).unwrap();
                            }
                        }
                        let _ = fs::remove_file(&png);
                        let _ = fs::remove_file(&seen);
                        let _ = fs::remove_file(&boxes);
                        local.push((idx, (shown, box_text)));
                    }
                    let _ = fs::remove_file(&spec_file);
                    let mut guard = results.lock().unwrap();
                    for (idx, item) in local {
                        guard[idx] = Some(item);
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
        });

        Arc::try_unwrap(results)
            .unwrap()
            .into_inner()
            .unwrap()
            .into_iter()
            .map(|r| r.expect("every batch shot produced output"))
            .collect()
    }
}

/// Without any white space: wrapped CJK lines join without a space, Latin ones with one.
fn squeezed(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn snapshot_batch_matches_single_shot_renders() {
    let scene = Scene::new();
    let specs = vec![
        ShotSpec::new("tour-card:screenscraper,shelf_by_series", "640x480", "de", "barlow", "large"),
        ShotSpec::new("setup:first-games:ddda", "1024x768", "ja", "retro", "normal"),
        ShotSpec::new("multidisc:charging", "720x720", "en", "pixelify", "large"),
        ShotSpec::new("curator:card:snes:chrono:artwork", "1920x1080", "fr", "retro", "normal"),
        ShotSpec::new("this-game:snes:Chrono Trigger (USA).sfc", "640x480", "en", "barlow", "large"),
        ShotSpec::new("box:snes:chrono:x", "1280x720", "en", "pixelify", "normal"),
        ShotSpec::new("web:transfer", "720x720", "zh", "barlow", "large"),
        ShotSpec::new("controls:nds:7:mic", "1024x768", "ko", "retro", "large"),
        ShotSpec::on("tour-new:companion:", "640x480", "es", "pixelify", "large", true),
        ShotSpec::new("details:snes:chrono", "960x720", "de", "barlow", "large"),
        ShotSpec::new("details:snes:chrono", "960x720", "ja", "barlow", "large"),
    ];
    let batched = scene.shots(&specs);
    for (spec, got) in specs.iter().zip(batched) {
        let expected = scene.shot_single(spec, false);
        assert_eq!(got, expected, "batch differed from single-shot for {} {}/{}/{}/{} android={}",
            spec.state, spec.resolution, spec.lang, spec.font, spec.size, spec.android);
    }
}

#[test]
fn the_0_8_cards_keep_title_line_place_and_note_whole_in_every_language() {
    let scene = Scene::new();
    // The first start's Real box pictures page is the same painter (Your games › its row › A; the fixture's fourth row).
    let cards: [(&str, &str); 3] = [("tour-card:screenscraper,shelf_by_series", "screenscraper"), ("tour-card:shelf_by_series", "shelf_by_series"),
        ("setup:first-games:ddda", "screenscraper")];
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for (state, id) in cards {
            for resolution in ["640x480", "1024x768", "1920x1080"] {
                for font in ["barlow", "retro"] {
                    for size in ["normal", "large"] {
                        specs.push(ShotSpec::new(state, resolution, lang, font, size));
                        meta.push((lang, state, id, resolution, font, size));
                    }
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((lang, state, id, resolution, font, size), (shown, boxes)) in meta.into_iter().zip(outputs) {
        let l = Lang::from_locale(lang);
        let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap();
        let mut want: Vec<String> = vec![f.title.into(), f.line.into()];
        want.extend(pocket_ui::features::note(f).map(String::from));
        if id == "screenscraper" {
            // The four kinds to tick, the example's game and its art's credit. The way to the
            // setting may give way on a short screen: the rows are the setting's own rows.
            want.extend(pocket_ui::screenscraper::PICTURE_NAMES.iter().map(|n| n.to_string()));
            want.push(format!("Example: {}", pocket_ui::features::SAMPLE_GAME));
            want.push(pocket_ui::features::SAMPLE_CREDIT.into());
            want.push(pocket_ui::features::NOTHING_BEFORE_START.into());
        } else {
            want.push(f.place.into());
        }
        let at = format!("{lang}/{resolution}/{font}/{size} {state}");
        if state.starts_with("setup:") && !shown.contains(&i18n::tr_in(l, "Real spines")) {
            bad.push(format!("{at}: the first start's Real box pictures page did not open"));
        }
        bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
        let all = squeezed(&shown);
        for source in &want {
            let expected = if source == pocket_ui::features::SAMPLE_CREDIT { source.clone() } else { i18n::tr_in(l, source) };
            if !all.contains(&squeezed(&expected)) {
                bad.push(format!("{at}: missing whole {expected:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// 0.9: the update tour's "Also new" lines (the old computers' floppy disks and tapes; 0.9.1: where the 80s, 90s and
/// 2000s rooms are, and that SELECT now opens Search) keep their title and their sentence whole in every language and
/// both type styles at Large, on a 640x480 screen, the Smart Pro's 1280x720 and 1920x1080: a line that doesn't fit is
/// left out of the page, so a missing one is a line the player never sees.
#[test]
fn the_0_9_floppy_line_stays_whole_on_also_new_in_every_language() {
    let scene = Scene::new();
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for id in ["computer_media", "era_rooms", "select_search"] {
        let state = format!("tour-new:{id}");
        for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
            for resolution in ["640x480", "1280x720", "1920x1080"] {
                for font in ["barlow", "retro"] {
                    specs.push(ShotSpec::new(state.clone(), resolution, lang, font, "large"));
                    meta.push((id, lang, resolution, font));
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((id, lang, resolution, font), (shown, boxes)) in meta.into_iter().zip(outputs) {
        let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap();
        let l = Lang::from_locale(lang);
        let at = format!("{id} {lang}/{resolution}/{font}/large");
        bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
        let all = squeezed(&shown);
        for source in [f.title, f.line] {
            let expected = i18n::tr_in(l, source);
            if !all.contains(&squeezed(&expected)) {
                bad.push(format!("{at}: missing whole {expected:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn artwork_and_multi_disc_titles_fit_beside_their_neighbours() {
    let scene = Scene::new();
    let card = "curator:card:snes:chrono:artwork";
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for (page, title) in [("multidisc:charging", "Multi-disc games"), (card, "Look up artwork again")] {
            let translated = i18n::tr_in(Lang::from_locale(lang), title);
            if lang != "en" { assert_ne!(title, translated, "{lang}"); }
            for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
                for font in ["barlow", "retro", "pixelify"] {
                    for size in ["normal", "large"] {
                        specs.push(ShotSpec::new(page, panel, lang, font, size));
                        meta.push((panel, font, size, lang, translated.clone()));
                    }
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((panel, font, size, lang, translated), (seen, faults)) in meta.into_iter().zip(outputs) {
        if !squeezed(&seen).contains(&squeezed(&translated)) || !faults.trim().is_empty() {
            bad.push(format!("{panel} {font} {size} {lang} {translated}: {faults} {}", seen.lines().take(4).collect::<Vec<_>>().join(" | ")));
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn game_card_paths_are_visible() {
    let scene = Scene::new();
    // Game options stays reachable by START from the record; Artwork & match has its one place on Manual & media.
    let pages: [(&str, &[&str]); 6] = [
        ("curator:card:snes:chrono", &["Your game", "Game options"]),
        ("details:snes:chrono:dra", &["Manual & media", "Artwork & match"]),
        ("curator:card:snes:chrono:y", &["Status and rating", "My rating"]),
        ("this-game:snes:Chrono Trigger (USA).sfc", &["Game options", "Runs on"]),
        ("box:snes:chrono", &["Turn over", "START", "Game options"]),
        ("box:snes:chrono:x", &["Details", "Game options", "Note", "Console page"]),
    ];
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
        for font in ["barlow", "retro", "pixelify"] {
            for size in ["normal", "large"] {
                for (page, words) in pages {
                    specs.push(ShotSpec::new(page, panel, "en", font, size));
                    meta.push((page, words, panel, font, size));
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((page, words, panel, font, size), (seen, faults)) in meta.into_iter().zip(outputs) {
        let at = format!("{page} {panel} {font} {size}");
        if !faults.trim().is_empty() { bad.push(format!("{at}: {faults}")); }
        for word in words {
            if !seen.contains(word) { bad.push(format!("{at}: missing {word}")); }
        }
        if page.ends_with(":x") && ["Hide from the shelf", "Delete from the card", "Achievements", "Patch"].iter().any(|label| seen.contains(label)) {
            bad.push(format!("{at}: duplicate action in More"));
        }
        if page.ends_with(":y") && seen.contains("Wrong game?") { bad.push(format!("{at}: match in status")); }
        if page == "curator:card:snes:chrono" && seen.contains("Artwork & match") { bad.push(format!("{at}: Artwork & match repeated in the record")); }
        if page.starts_with("this-game") && seen.find("Runs on") >= seen.find("Picture") {
            bad.push(format!("{at}: emulator below picture"));
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn live_transfer_and_ds_mic_fit_in_every_language() {
    let scene = Scene::new();
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in Lang::ALL {
        let saved = i18n::tr_in(lang, "Files saved: 3");
        let mic = i18n::tr_in(lang, "Blow into mic");
        let help = i18n::tr_in(lang, "Hold to blow into the DS microphone.");
        if lang != Lang::En {
            assert_ne!(saved, "Files saved: 3");
            assert_ne!(mic, "Blow into mic");
            assert_ne!(help, "Hold to blow into the DS microphone.");
        }
        for resolution in ["640x480", "720x720", "1024x768", "1280x720", "960x720", "1920x1080", "2560x1600"] {
            for font in ["barlow", "retro", "pixelify"] {
                for size in ["normal", "large"] {
                    for (state, want) in [
                        ("web:transfer", vec!["NDS".into(), "38%".into(), "24.8 / 64.0 MB".into(), "4.2 MB/s".into(), ".nds".into()]),
                        ("web:saved", vec!["NDS".into(), saved.clone(), "64.0 MB".into(), ".nds".into()]),
                        ("controls:nds:7:mic", vec![mic.clone(), help.clone()]),
                    ] {
                        specs.push(ShotSpec::new(state, resolution, lang.code(), font, size));
                        meta.push((lang, resolution, font, size, state, want));
                    }
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((lang, resolution, font, size, state, want), (shown, boxes)) in meta.into_iter().zip(outputs) {
        let at = format!("{lang:?}/{resolution}/{font}/{size} {state}");
        bad.extend(boxes.lines().filter(|s| s.starts_with(['O', 'E', 'T', 'V'])).map(|s| format!("{at}: {s}")));
        for source in &want {
            if !squeezed(&shown).contains(&squeezed(source)) {
                bad.push(format!("{at}: missing {source:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn the_0_11_tour_keeps_titles_and_descriptions_on_all_three_pages() {
    use pocket_ui::features::{line_in, FEATURES};
    let scene = Scene::new();
    let ids = "companion,firefly,desk_charge_mode,game_details_011,art_011,romm_011,lower_table_011,card_achievements_011,discs_011";
    let groups: [&[&str]; 3] = [
        &["companion"],
        &["firefly", "desk_charge_mode"],
        &["game_details_011", "art_011", "romm_011", "lower_table_011", "card_achievements_011", "discs_011"],
    ];
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for android in [false, true] {
        for (page, _) in groups.iter().enumerate() {
            let state = format!("tour-new:{ids}:{}", "a".repeat(page));
            for lang in Lang::ALL {
                for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
                    for font in ["barlow", "retro", "pixelify"] {
                        for size in ["normal", "large"] {
                            specs.push(ShotSpec::on(state.clone(), panel, lang.code(), font, size, android));
                            meta.push((panel, lang, font, size, android, page));
                        }
                    }
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((panel, lang, font, size, android, page), (shown, boxes)) in meta.into_iter().zip(outputs) {
        let group = groups[page];
        let at = format!("{panel} {lang:?} {font} {size} android={android} page={page}");
        if !boxes.trim().is_empty() { bad.push(format!("{at}: {boxes}")); }
        let seen = squeezed(&shown);
        // "Also new" (docs/dev/tour.md): every name always; every line in Normal text, and in Large
        // every line or none (the names alone where six lines leave too little room).
        let mut lines = (0, 0);
        for id in group.iter() {
            let f = FEATURES.iter().find(|f| f.id == *id).unwrap();
            let title = i18n::tr_in(lang, f.title);
            if !seen.contains(&squeezed(&title)) { bad.push(format!("{at}: missing {title}")); }
            let line = i18n::tr_in(lang, line_in(f, android));
            if seen.contains(&squeezed(&line)) { lines.0 += 1; } else { lines.1 += 1; }
            if (page < 2 || size == "normal") && !seen.contains(&squeezed(&line)) { bad.push(format!("{at}: missing {line}")); }
        }
        if page == 2 && size == "large" && lines.0 > 0 && lines.1 > 0 {
            bad.push(format!("{at}: {} lines shown, {} left out", lines.0, lines.1));
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn game_details_sections_and_box_hint_fit_in_every_language() {
    let scene = Scene::new();
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for panel in ["640x480", "720x720", "960x720", "1024x768", "1280x720", "1920x1080", "2560x1600"] {
            for font in ["barlow", "retro", "pixelify"] {
                for size in ["normal", "large"] {
                    specs.push(ShotSpec::new("details:snes:chrono", panel, lang, font, size));
                    meta.push((lang, panel, font, size));
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((lang, panel, font, size), (seen, faults)) in meta.into_iter().zip(outputs) {
        let at = format!("{lang}/{panel}/{font}/{size}");
        if !faults.trim().is_empty() { bad.push(format!("{at}: {faults}")); }
        for label in ["Game details", "Play & options", "Saves", "Info", "Manual & media", "Cozy extras", "3D Box"] {
            let want = i18n::tr_in(Lang::from_locale(lang), label);
            // A stale language pack could make both the expected and displayed strings fall back to English.
            if lang != "en" && matches!(label, "Game details" | "Play & options" | "Manual & media" | "3D Box") {
                assert_ne!(want, label, "{lang}: missing translation for {label}");
            }
            if !seen.lines().any(|line| line == want) { bad.push(format!("{at}: missing {want}: {seen}")); }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

/// Each section's own page at the two smallest layouts (640x480, 720x720) in Large text, both type styles and every
/// language: the section's name and the line under it whole, no row's name, line or value cut short with "…", nothing
/// past an edge, and the hint bar still says how to turn to the next section.
#[test]
fn game_details_section_pages_fit_in_every_language() {
    let scene = Scene::new();
    let pages = [
        ("a", "Play & options", "Start the game and choose how it runs."),
        ("ra", "Saves", "Your progress, your save states and their backups."),
        ("da", "Info", "What the game is and how far you are."),
        ("dra", "Manual & media", "The manual, the 3D box and the pictures."),
        ("ua", "Cozy extras", "Your own touches, and tidying up."),
    ];
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in ["en", "de", "es", "pt", "fr", "it", "ko", "zh", "ja", "vi"] {
        for panel in ["640x480", "720x720"] {
            for font in ["barlow", "retro"] {
                for page in pages {
                    specs.push(ShotSpec::new(format!("details:snes:chrono:{}", page.0), panel, lang, font, "large"));
                    meta.push((lang, panel, font, page));
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((lang, panel, font, (keys, title, line)), (seen, faults)) in meta.into_iter().zip(outputs) {
        let at = format!("{lang}/{panel}/{font}/{keys}");
        let l = Lang::from_locale(lang);
        if !faults.trim().is_empty() { bad.push(format!("{at}: {faults}")); }
        for want in [title, line, "Switch section"] {
            let shown = i18n::tr_in(l, want);
            // The section names are older lines, some the same word in a language ("Info", Portuguese "Saves").
            if lang != "en" && want != title {
                assert_ne!(shown, want, "{lang}: missing translation for {want}");
            }
            if !seen.lines().any(|s| s == shown) { bad.push(format!("{at}: missing {shown}")); }
        }
        for cut in seen.lines().filter(|s| s.ends_with('…')) {
            bad.push(format!("{at}: cut short: {cut}"));
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

/// The 1.0.0 tour on Linux, on a TrimUI handheld with lights and on Android: both choices with every value, and "Also new",
/// whole in every language, type style and text size.
#[test]
fn the_1_0_tour_keeps_every_card_whole() {
    use pocket_ui::features::{line_in, FEATURES};
    let scene = Scene::new();
    let shared = ["box_backs_100", "cabinet_art_100", "custom_themes_100", "mystery_box_100", "pixel_looks_100"];
    // (Android's profile, the platform's own line). A snapshot leaves out what its build does not have.
    let platforms: [(bool, &str); 3] = [(false, "migrate_100"), (false, "ambient_leds_100"), (true, "dock_mode_100")];
    let there = |id: &str, android: bool| {
        pocket_ui::features::available_in(true, false, android).any(|(_, f)| f.id == id)
    };
    let mut specs = Vec::new();
    let mut meta: Vec<(String, Lang, &str, bool, Vec<&str>, Option<usize>)> = Vec::new();
    for (android, own) in platforms {
        let also: Vec<&str> = shared.into_iter().chain([own]).filter(|id| there(id, android)).collect();
        let all = format!("look_100,pocket_tv_100,{}", also.join(","));
        // Page 1 at each look, page 2 at each value of Pocket TV, page 3. The choices are the same on every platform.
        let mut pages: Vec<(String, Vec<&str>, Option<usize>)> = vec![("aa".into(), also.clone(), None)];
        if own != "ambient_leds_100" {
            pages.extend((0..4).map(|v| ("r".repeat(v), vec!["look_100"], Some(v))));
            pages.extend((0..3).map(|v| (format!("a{}", "r".repeat(v)), vec!["pocket_tv_100"], Some(v))));
        }
        for (keys, ids, value) in pages {
            for lang in Lang::ALL {
                for panel in ["640x480", "720x720", "1024x768", "1280x720", "1920x1080"] {
                    for font in ["barlow", "retro", "pixelify"] {
                        for size in ["normal", "large"] {
                            specs.push(ShotSpec::on(format!("tour-new:{all}:{keys}"), panel, lang.code(), font, size, android));
                            meta.push((format!("{panel} {lang:?} {font} {size} android={android} keys={keys:?}"), lang, size, android, ids.clone(), value));
                        }
                    }
                }
            }
        }
    }
    let outputs = scene.shots(&specs);
    let mut bad = Vec::new();
    for ((at, lang, size, android, ids, value), (shown, boxes)) in meta.into_iter().zip(outputs) {
        if !boxes.trim().is_empty() { bad.push(format!("{at}: {}", boxes.trim())); }
        if shown.contains('\u{2026}') { bad.push(format!("{at}: a line is cut")); }
        let seen = squeezed(&shown);
        let mut lines = (0, 0);
        for id in &ids {
            let f = FEATURES.iter().find(|f| f.id == *id).unwrap();
            let title = i18n::tr_in(lang, f.title);
            if !seen.contains(&squeezed(&title)) { bad.push(format!("{at}: missing {title}")); }
            let line = i18n::tr_in(lang, line_in(f, android));
            if seen.contains(&squeezed(&line)) { lines.0 += 1; } else { lines.1 += 1; }
            if (value.is_some() || size == "normal") && !seen.contains(&squeezed(&line)) { bad.push(format!("{at}: missing {line}")); }
            if let Some(v) = value {
                for name in pocket_ui::update_tour::names(f) {
                    if !seen.contains(&squeezed(&i18n::tr_in(lang, name))) { bad.push(format!("{at}: missing the value {name}")); }
                }
                // Your look has the page to itself: the chosen value's own line stands under the pills.
                if *id == "look_100" {
                    // The tour starts on the look in use and stops at the last one: every line belongs to a value.
                    let told = pocket_ui::update_tour::VALUE_LINES.iter().find(|(i, _)| i == id).unwrap().1;
                    if !told.iter().any(|l| seen.contains(&squeezed(&i18n::tr_in(lang, l)))) { bad.push(format!("{at}: no line for value {v}")); }
                }
            }
        }
        if value.is_none() && size == "large" && lines.0 > 0 && lines.1 > 0 {
            bad.push(format!("{at}: {} lines shown, {} left out", lines.0, lines.1));
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.into_iter().take(60).collect::<Vec<_>>().join("\n"));
}

/// The 1.1.0 tour's one page whole in every language on the small and the 4:3 screens, in both text sizes.
#[test]
fn the_1_1_tour_keeps_every_line_whole() {
    use pocket_ui::features::FEATURES;
    let scene = Scene::new();
    let four: Vec<_> = FEATURES.iter().filter(|f| f.since == "1.1.0").collect();
    let state = format!("tour-new:{}", four.iter().map(|f| f.id).collect::<Vec<_>>().join(","));
    let mut specs = Vec::new();
    let mut meta = Vec::new();
    for lang in Lang::ALL {
        for panel in ["640x480", "720x720", "1024x768"] {
            for font in ["barlow", "retro"] {
                for size in ["normal", "large"] {
                    specs.push(ShotSpec::on(state.clone(), panel, lang.code(), font, size, false));
                    meta.push((format!("{panel} {lang:?} {font} {size}"), lang));
                }
            }
        }
    }
    let mut bad = Vec::new();
    for ((at, lang), (shown, boxes)) in meta.into_iter().zip(scene.shots(&specs)) {
        if !boxes.trim().is_empty() { bad.push(format!("{at}: {}", boxes.trim())); }
        if shown.contains('\u{2026}') { bad.push(format!("{at}: a line is cut")); }
        let seen = squeezed(&shown);
        for text in four.iter().flat_map(|f| [f.title, f.line]) {
            let text = i18n::tr_in(lang, text);
            if !seen.contains(&squeezed(&text)) { bad.push(format!("{at}: missing {text}")); }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.into_iter().take(60).collect::<Vec<_>>().join("\n"));
}

#[test]
fn snapshot_batch_does_not_open_start_wait_window() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let scene = Scene::new();
    let root = scene.dir.path();
    let spec_file = root.join("empty-batch.tsv");
    let stdout_file = root.join("batch-wait.out");
    let stderr_file = root.join("batch-wait.err");
    fs::write(&spec_file, "").unwrap();

    let mut child = Command::new(Scene::binary())
        .args(["--snapshot-batch"])
        .arg(&spec_file)
        .env("WAYLAND_DISPLAY", root.join("wl"))
        .env_remove("SWAYSOCK")
        .env_remove("POCKETUI_START_WAIT")
        .env("POCKETUI_START_WAIT_TRY", "2")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg"))
        .env("POCKETUI_DATA", root.join("data"))
        .stdout(Stdio::from(fs::File::create(&stdout_file).unwrap()))
        .stderr(Stdio::from(fs::File::create(&stderr_file).unwrap()))
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let out = fs::read_to_string(&stdout_file).unwrap_or_default();
            let err = fs::read_to_string(&stderr_file).unwrap_or_default();
            panic!("--snapshot-batch hung during slow start:\nstdout:\n{out}\nstderr:\n{err}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    let out = fs::read_to_string(&stdout_file).unwrap_or_default();
    let err = fs::read_to_string(&stderr_file).unwrap_or_default();
    assert!(status.success(), "--snapshot-batch failed ({status}):\nstdout:\n{out}\nstderr:\n{err}");
    assert!(
        !out.contains("the boot picture shows meanwhile"),
        "--snapshot-batch requested an early start-wait window:\nstdout:\n{out}\nstderr:\n{err}"
    );
}
