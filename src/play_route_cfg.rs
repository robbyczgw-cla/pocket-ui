//! The choices of `play_route` in the language of the "Runs on" page: system.cfg keys. The page (`emu_choice_page`) reads and
//! writes keys like ROCKNIX's (`<system>.emulator=<emulator>`, `<system>["<file>"].emulator`); on Android they are made from
//! launcher.json's `plays_with` and `plays_with_game` and go back into them, so the Mobile view's Plays with and this page
//! are one choice. Only the handheld view has the page, so only its module set has this file.

use crate::emu_choice::{Cfg, POCKET_CORE};
use crate::play_route::{choice_key, system_choice, Prefs, OWN};

/// A game the library has: ROCKNIX's system name, its file name and its key in the player (the Mobile view's `Game::key`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRef {
    pub system: String,
    pub file: String,
    pub key: String,
}

/// A core of our own player that is a choice of its own for `system` (DS's two, armGBA for the Game Boys): kept as
/// `own:<core>` in launcher.json, as `<subject>.core=<core>` on the page (`play_route::named_own_core`).
fn named(system: &str, core: &str) -> bool {
    crate::play_route::named_own_core(system, &format!("own:{core}")).is_some()
}

/// The choices as system.cfg keys, the language of the "Runs on" page: `<system>.emulator=<package>` for a system's app,
/// `<system>["<file>"].emulator=<package or pocket-core>` for a game's.
pub fn cfg_from_prefs(prefs: &Prefs, systems: &[&str], games: &[GameRef]) -> Cfg {
    let mut text = String::new();
    for system in systems {
        if let Some(package) = system_choice(&prefs.plays_with, system) {
            if let Some(core)=package.strip_prefix("own:").filter(|c| named(system, c)) {
                text.push_str(&format!("{system}.emulator={POCKET_CORE}\n{system}.core={core}\n"));
            } else {text.push_str(&format!("{system}.emulator={package}\n"));}
        }
    }
    for g in games {
        if let Some(chosen) = prefs.plays_with_game.get(&g.key) {
            let core=chosen.strip_prefix("own:").filter(|c| named(&g.system, c));
            let emulator = if chosen == OWN || core.is_some() { POCKET_CORE } else { chosen };
            let subject=crate::emu_choice::game_config_name(&g.system, &g.file);
            text.push_str(&format!("{subject}.emulator={emulator}\n"));
            if let Some(core)=core {text.push_str(&format!("{subject}.core={core}\n"));}
        }
    }
    Cfg::parse(&text)
}

/// What the page saved (system.cfg keys, None removes one) as choices: the emulator keys only, `pocket-core` meaning the
/// own player (no entry for a system, `OWN` for a game).
pub fn apply_edits(prefs: &mut Prefs, edits: &[(String, Option<String>)], games: &[GameRef]) {
    for (key, value) in edits {
        let Some((subject, name)) = key.rsplit_once('.') else { continue };
        if name != "emulator" {
            continue;
        }
        let value = value.as_deref().filter(|v| !v.is_empty());
        let core_key=format!("{subject}.core");
        let system=subject.split("[\"").next().unwrap_or(subject);
        let own_value=edits.iter().find(|(k,_)|k==&core_key).and_then(|(_,v)|v.as_deref())
            .filter(|c|named(system,c)).map(|c|format!("own:{c}"));
        if subject.contains("[\"") {
            let Some(game) = games.iter().find(|g| crate::emu_choice::game_config_name(&g.system, &g.file) == subject) else { continue };
            match value {
                None => prefs.plays_with_game.remove(&game.key),
                Some(POCKET_CORE) => prefs.plays_with_game.insert(game.key.clone(), own_value.clone().unwrap_or_else(||OWN.to_string())),
                Some(package) => prefs.plays_with_game.insert(game.key.clone(), package.to_string()),
            };
        } else {
            let id = choice_key(subject);
            if id.is_empty() {
                continue;
            }
            match value {
                None => prefs.plays_with.remove(id),
                Some(POCKET_CORE)=>if let Some(own)=own_value {prefs.plays_with.insert(id.to_string(),own)} else {prefs.plays_with.remove(id)},
                Some(package) => prefs.plays_with.insert(id.to_string(), package.to_string()),
            };
        }
    }
}

/// A folder's path as XML text: a games folder named "Games & ROMs" must not break the whole system list.
fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Lowercase letters and digits of a folder or system name, for matching names written with spaces or dashes.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Device and inode of a directory, so duplicate roots or links to the same folder are listed once.
#[cfg(unix)]
fn dir_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn dir_identity(_path: &std::path::Path) -> Option<(u64, u64)> {
    None
}

/// Which Android system `(id, default_folder, fullname)` a folder named `dir_name` belongs to.
/// Exact case-insensitive id or default folder wins first, then normalized id/folder or full name,
/// then the first system id `layouts::system_ids` returns that Android lists, then the system Android's library and first
/// start know the folder as (`famicom`, `superfamicom`): what they count is never a folder without a system here.
fn system_for_dir<'a>(dir_name: &str, systems: &[(&'a str, &'a str, String)]) -> Option<&'a str> {
    if dir_name.starts_with(['.', '_']) {
        return None;
    }
    if let Some((id, ..)) = systems.iter().find(|(id, folder, _)| dir_name.eq_ignore_ascii_case(folder) || dir_name.eq_ignore_ascii_case(id)) {
        return Some(id);
    }
    let wanted = [plain(dir_name), plain(crate::layouts::split_tag(dir_name).0)];
    if wanted[0].is_empty() {
        return None;
    }
    for w in &wanted {
        if let Some((id, ..)) = systems.iter().find(|(id, folder, _)| plain(folder) == *w || plain(id) == *w) {
            return Some(id);
        }
    }
    for w in &wanted {
        if let Some((id, ..)) = systems.iter().find(|(_, _, full)| plain(full) == *w) {
            return Some(id);
        }
    }
    crate::layouts::system_ids(dir_name)
        .into_iter()
        .chain(crate::document_library::system(dir_name).map(|s| s.0))
        .find_map(|cand| systems.iter().find(|(id, ..)| *id == cand).map(|(id, ..)| *id))
}

/// Matching system folders across every ROMs root, in root order (exact default folder first within each root,
/// then aliases sorted by name), with no duplicate paths for the same directory.
fn system_dirs<'a>(roots: &[std::path::PathBuf], systems: &[(&'a str, &'a str, String)]) -> std::collections::HashMap<&'a str, Vec<std::path::PathBuf>> {
    let mut by_system: std::collections::HashMap<&'a str, Vec<std::path::PathBuf>> = std::collections::HashMap::new();
    let mut seen_paths: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
    let mut seen_ids: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        let mut found: Vec<(&'a str, bool, String, std::path::PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && path.is_dir()));
            if !is_dir {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
            let Some(id) = system_for_dir(&name, systems) else { continue };
            let exact = systems.iter().find(|(s, ..)| *s == id).is_some_and(|(_, folder, _)| name.eq_ignore_ascii_case(folder));
            found.push((id, exact, name.to_lowercase(), path));
        }
        // Exact default folder first within each root, then other aliases in deterministic name order.
        found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)).then_with(|| a.3.cmp(&b.3)));
        for (id, _, _, path) in found {
            if !seen_paths.insert(path.clone()) {
                continue;
            }
            if let Some(ident) = dir_identity(&path) {
                if !seen_ids.insert(ident) {
                    continue;
                }
            }
            by_system.entry(id).or_default().push(path);
        }
    }
    by_system
}

/// The systems the APK's player has a core for, from the Brick's es_systems.cfg (the same names as ROCKNIX's), with
/// their folders under `roms`, and the systems only another app plays (`EXTRA_SYSTEMS`). A folder that isn't there is a
/// system without games, as on Linux.
pub fn es_systems(roots: &[std::path::PathBuf]) -> String {
    let template = include_str!("../deploy/brick/es_systems.cfg");
    let mut bundled: Vec<(&str, &str, &str, String, &str)> = Vec::new();
    for line in template.lines().filter(|l| l.trim_start().starts_with("<system>")) {
        let name = line.split("<name>").nth(1).and_then(|s| s.split("</name>").next()).unwrap_or_default();
        if crate::play_route::bundled_core(name).is_none() {
            continue;
        }
        let template_path = line.split("<path>").nth(1).and_then(|s| s.split("</path>").next()).unwrap_or_default();
        let folder = std::path::Path::new(template_path).file_name().and_then(|n| n.to_str()).unwrap_or(name);
        // The name never says "(experimental)" (the template's Brick note included): on the shelf and the system menu it read as
        // a warning about the whole system (the Odin hand test, 15.11.). What is still being tested is said once, in the manual's
        // "Which systems play where".
        let (full, note) = (line.split("<fullname>").nth(1).and_then(|s| s.split("</fullname>").next()).unwrap_or_default(), " (experimental)");
        let named = full.strip_suffix(note).unwrap_or(full).to_string();
        bundled.push((name, folder, template_path, named, line));
    }
    let mut known: Vec<(&str, &str, String)> = bundled.iter().map(|(name, folder, _, named, _)| (*name, *folder, named.clone())).collect();
    known.extend(EXTRA_SYSTEMS.iter().map(|(name, full, _)| (*name, *name, (*full).to_string())));
    let mut by_system = system_dirs(roots, &known);

    let mut out = String::from("<?xml version=\"1.0\"?>\n<systemList>\n");
    // One entry for each ROMs folder (internal storage, each card) that has the system's folder, with its real name: the
    // library joins a system's entries into one (`library::load`), and the game's key needs the real name (`android_handheld`).
    for (name, folder, template_path, named, raw_line) in bundled {
        // Where no root has it yet, under the first: a folder made later is read when the library is read again.
        let mut dirs = by_system.remove(name).unwrap_or_default();
        if dirs.is_empty() {
            dirs.extend(roots.first().map(|r| r.join(folder)));
        }
        let full = raw_line.split("<fullname>").nth(1).and_then(|s| s.split("</fullname>").next()).unwrap_or_default();
        let mut line = raw_line.replace(&format!("<fullname>{full}</fullname>"), &format!("<fullname>{named}</fullname>"));
        // Archive types Android's folder list takes (`document_library::takes`): both direct scan and folder picker
        // use the same system extension policy (.zip wherever allowed including DS; .7z wherever allowed, excluding DS
        // because DSperate sets `block_extract = true` and opens only .nds/.zip).
        let types = line.split("<extension>").nth(1).and_then(|s| s.split("</extension>").next()).unwrap_or_default().to_string();
        let has = |t: &str| types.split_whitespace().any(|e| e.eq_ignore_ascii_case(t));
        let takes = crate::document_library::takes(name);
        let mut more = String::new();
        if !has(".zip") && takes.contains(&"zip") {
            more.push_str(" .zip .ZIP");
        }
        if !has(".7z") && takes.contains(&"7z") {
            more.push_str(" .7z .7Z");
        }
        // No picture is a game file here: a PICO-8 cartridge saved as one (`Celeste.p8.png`) is read as a `.p8`
        // (`document_library::game_type`, as the folder import reads it), so without `.png` every cart stays on the
        // shelf and a cover beside the games (`cover.png`) never stands there as one.
        let kept: Vec<&str> = types.split_whitespace().filter(|e| !e.eq_ignore_ascii_case(".png")).collect();
        let wanted = format!("{}{more}", kept.join(" "));
        if wanted != types {
            line = line.replace(&format!("<extension>{types}</extension>"), &format!("<extension>{wanted}</extension>"));
        }
        for dir in dirs {
            out.push_str(&line.replace(template_path, &xml_text(&dir.to_string_lossy())));
            out.push('\n');
        }
    }
    // Always listed where its folder is: a folder of PS2 games with no app installed still shows them, and Play says which app is
    // missing. Alias folder names (such as "Wii U", "Nintendo 3DS", "gc") are resolved through `layouts::system_ids`.
    for (name, full, types) in EXTRA_SYSTEMS {
        let mut dirs = by_system.remove(*name).unwrap_or_default();
        if dirs.is_empty() {
            dirs.extend(roots.first().map(|r| r.join(name)));
        }
        for dir in dirs {
            out.push_str(&format!(
                "  <system><name>{name}</name><fullname>{full}</fullname><path>{}</path><extension>{types}</extension><command>true</command></system>\n",
                xml_text(&dir.to_string_lossy())
            ));
        }
    }
    out.push_str("</systemList>\n");
    out
}

/// What no core of ours plays: another app does (`play_route::Phone::way`). ROCKNIX's names; folder aliases live in `layouts`.
const EXTRA_SYSTEMS: &[(&str, &str, &str)] = &[
    ("ps2", "PlayStation 2", ".iso .ISO .chd .CHD .cso .CSO .bin .BIN .m3u .M3U"),
    // One Dolphin reads every disc format in either folder, so both take the same ones (a Wii game in the GameCube
    // folder still starts); Wii adds its channels (.wad), GameCube its multi-disc lists (.m3u).
    ("gamecube", "GameCube", ".rvz .RVZ .iso .ISO .gcm .GCM .gcz .GCZ .ciso .CISO .wbfs .WBFS .m3u .M3U"),
    ("wii", "Wii", ".rvz .RVZ .iso .ISO .gcm .GCM .gcz .GCZ .ciso .CISO .wbfs .WBFS .wad .WAD"),
    ("3ds", "Nintendo 3DS", ".3ds .3DS .cci .CCI .cxi .CXI .3dsx .3DSX"),
    ("xbox", "Xbox", ".iso .ISO .xiso .XISO"),
    ("wiiu", "Wii U", ".wua .WUA .wud .WUD .wux .WUX .wuhb .WUHB"),
    // Arcade sets stay zips (`document_library::takes`). RetroArch plays them with the core the catalog names: MAME for
    // `arcade` and `mame`, FinalBurn Neo for the others.
    ("neogeo", "Neo Geo", ".zip .ZIP"),
    ("arcade", "Arcade", ".zip .ZIP"),
    ("mame", "MAME", ".zip .ZIP"),
    ("fbneo", "FinalBurn Neo", ".zip .ZIP"),
    ("cps1", "Capcom Play System", ".zip .ZIP"),
    ("cps2", "Capcom Play System II", ".zip .ZIP"),
    ("cps3", "Capcom Play System III", ".zip .ZIP"),
];

#[cfg(test)]
mod tests {
    /// A games folder named "Games & ROMs" (a picked or first-start folder) went into the system list as it
    /// was, and the list no longer read as XML: every system was gone. Its path is written as XML text and reads back whole.
    #[test]
    fn a_folder_with_xml_marks_in_its_name_keeps_the_system_list_readable() {
        let d = crate::testutil::TestDir::new("es-xml-marks");
        let root = d.join("Games & <ROMs>");
        std::fs::create_dir_all(root.join("gba")).unwrap();
        let list = super::es_systems(&[root.clone()]);
        let doc = roxmltree::Document::parse(&list).expect("the list reads as XML");
        let gba = doc.descendants().find(|n| n.has_tag_name("name") && n.text() == Some("gba")).and_then(|n| n.parent()).unwrap();
        let path = gba.children().find(|n| n.has_tag_name("path")).and_then(|n| n.text()).unwrap();
        assert_eq!(std::path::Path::new(path), root.join("gba"));
    }

    /// Android device check 01.12.2026: Boktai (EU) as a .7z in ROMs/gba was not on the handheld view's shelf, and the
    /// shelf said "Some game files can't be read": the view's systems come from the Brick's es_systems.cfg, where only N64
    /// took .7z, so the GBA folder's .7z counted as N64's type in the wrong folder (`library::misfiled_count`). The player
    /// unpacks archives for these cores. No test compared the Brick list with the archives the Android folder list takes
    /// (`document_library::takes`); now every system that takes .zip takes .7z too (DS stays .nds: DSperate reads zips itself).
    #[test]
    fn a_7z_cartridge_is_on_the_android_shelf_and_never_counted_unreadable() {
        let roms = crate::testutil::TestDir::new("android-7z-shelf");
        std::fs::create_dir_all(roms.join("gba")).unwrap();
        std::fs::write(roms.join("gba/Boktai - The Sun Is in Your Hand (Europe).7z"), b"7z").unwrap();
        let cfg = roms.join("es_systems.cfg");
        std::fs::write(&cfg, super::es_systems(&[roms.to_path_buf()])).unwrap();
        let catalog = crate::library::all_systems(&cfg).unwrap();
        assert_eq!(crate::library::misfiled_count(&catalog), 0, "a .7z in gba is no stray");
        let shelf = crate::library::load(&cfg).unwrap();
        let gba = shelf.iter().find(|s| s.name == "gba").expect("gba on the shelf");
        assert!(gba.games.iter().any(|g| g.name.contains("Boktai")), "{:?}", gba.games);

        // The whole class: every system where Android's folder list takes .zip or .7z takes the exact same archive
        // extensions in direct scan too (including DS: .nds and .zip, never .7z).
        for s in &catalog {
            let takes = crate::document_library::takes(&s.id);
            if takes.contains(&"zip") {
                assert!(s.extensions.iter().any(|e| e == "zip"), "{}: direct scan leaves .zip games out ({:?})", s.id, s.extensions);
            }
            if takes.contains(&"7z") {
                assert!(s.extensions.iter().any(|e| e == "7z"), "{}: direct scan leaves .7z games out ({:?})", s.id, s.extensions);
            } else {
                assert!(!s.extensions.iter().any(|e| e == "7z"), "{}: direct scan admits .7z though takes() excludes it ({:?})", s.id, s.extensions);
            }
            assert!(!s.extensions.iter().any(|e| e == "png"), "{}: cover images must never scan as games ({:?})", s.id, s.extensions);
        }
        let nds = catalog.iter().find(|s| s.id == "nds").expect("nds");
        assert!(nds.extensions.iter().any(|e| e == "zip"), "nds must scan .zip ROMs on Android");
        assert!(!nds.extensions.iter().any(|e| e == "7z"), "DSperate opens archives itself and reads no .7z");
        assert_eq!(crate::document_library::takes("nds"), &["nds", "zip"]);
    }

    /// Zipped DS ROMs must appear on the Android shelf in direct scan just like in the folder picker, without
    /// treating cover images as games or admitting .7z archives that DSperate cannot open.
    #[test]
    fn zipped_ds_roms_appear_in_android_direct_scan_like_the_folder_picker() {
        let roms = crate::testutil::TestDir::new("android-nds-zip-shelf");
        let nds_dir = roms.join("nds");
        std::fs::create_dir_all(&nds_dir).unwrap();
        let files = [
            "Mario Kart DS.nds",
            "Chrono Trigger.zip",
            "New Super Mario Bros.ZIP",
            "CoverArt.png",
        ];
        for f in files {
            std::fs::write(nds_dir.join(f), b"data").unwrap();
        }
        let cfg = roms.join("es_systems.cfg");
        std::fs::write(&cfg, super::es_systems(&[roms.to_path_buf()])).unwrap();

        let catalog = crate::library::all_systems(&cfg).unwrap();
        assert_eq!(crate::library::misfiled_count(&catalog), 0, "zipped DS ROMs must never count as unreadable");

        let shelf = crate::library::load(&cfg).unwrap();
        let nds = shelf.iter().find(|s| s.name == "nds").expect("nds on the shelf");
        let mut direct_names: Vec<String> = nds.games.iter().map(|g| g.name.clone()).collect();
        direct_names.sort();

        // Compare against the document-provider scan (`document_library::scan`) for the same files.
        let docs: Vec<crate::document_library::Document> = files
            .iter()
            .enumerate()
            .map(|(i, f)| crate::document_library::Document {
                uri: format!("content://provider/doc/{i}"),
                id: format!("id-{i}"),
                authority: "provider".into(),
                relative: format!("nds/{f}"),
                root_name: "ROMs".into(),
                sheet: String::new(),
                size: 4,
            })
            .collect();
        let mut picker_names: Vec<String> = crate::document_library::scan(docs)
            .into_iter()
            .filter(|g| g.system_id == "nds")
            .map(|g| g.name)
            .collect();
        picker_names.sort();

        assert_eq!(direct_names, picker_names, "direct scan and folder picker must list the same .nds and .zip games");
        assert_eq!(direct_names.len(), 3, "all three .nds/.zip/.ZIP ROMs on shelf, no .png: {direct_names:?}");
        assert!(!direct_names.iter().any(|n| n.contains("CoverArt")), "cover art must not scan as a game");

        // .7z stays excluded from direct DS scan because DSperate opens .zip natively and does not read .7z.
        std::fs::write(nds_dir.join("SevenZipOnly.7z"), b"7z").unwrap();
        let shelf_after = crate::library::load(&cfg).unwrap();
        let nds_after = shelf_after.iter().find(|s| s.name == "nds").expect("nds on the shelf");
        assert!(!nds_after.games.iter().any(|g| g.name.contains("SevenZipOnly")), ".7z must stay excluded for DSperate");
    }
    #[test]
    fn swanstation_runs_on_and_the_launch_never_decide_differently() {
        use super::*;
        use crate::emu_choice::{self, Ctx, EsEmulator, Runner};
        use crate::play_route::{Phone, PhoneApp, Way, PCSX_REARMED_CHOICE, SWANSTATION_CHOICE};
        let system = "psx";
        let file = "Crash.chd";
        let named = [None, Some("com.github.stenzek.duckstation"), Some(SWANSTATION_CHOICE), Some(PCSX_REARMED_CHOICE)];
        for system_choice in named {
            for game_choice in [None, Some(OWN), Some("com.github.stenzek.duckstation"), Some(SWANSTATION_CHOICE), Some(PCSX_REARMED_CHOICE)] {
                let mut phone = Phone::default();
                phone.apps.insert("psx".into(), vec![PhoneApp { package: "com.github.stenzek.duckstation".into(), label: "DuckStation".into() }]);
                phone.cores.extend(["pcsx_rearmed".to_string(), "swanstation".to_string()]);
                let key = "qa:primary:ROMs/psx/Crash.chd".to_string();
                let mut prefs = Prefs::default();
                if let Some(c) = system_choice {
                    prefs.plays_with.insert("psx".into(), c.to_string());
                }
                if let Some(c) = game_choice {
                    prefs.plays_with_game.insert(key.clone(), c.to_string());
                }
                let games = [GameRef { system: system.into(), file: file.into(), key: key.clone() }];
                let cfg = cfg_from_prefs(&prefs, &[system], &games);
                let emulators: Vec<EsEmulator> = phone.apps_for(system).iter().map(|a| EsEmulator { name: a.package.clone(), cores: vec![], default_core: None }).collect();
                let ctx = Ctx { system, emulators: &emulators, pocket_core: phone.own_core(system), pocket_cores: &["pcsx_rearmed", "swanstation"], file_ok: true, fell_back: false, default_override: None, rocknix_first: false };
                let page = emu_choice::resolve(&ctx, &cfg, Some(file)).runner;
                let launch = match phone.way(system, game_choice, system_choice) {
                    Way::Own { core } | Way::NeedsCore { core } => Runner::new(POCKET_CORE, &core),
                    Way::App(a) => Runner::new(&a.package, ""),
                    Way::NoApp { .. } => Runner::default(),
                };
                let case = format!("psx system {system_choice:?} game {game_choice:?}");
                assert_eq!(page, launch, "{case}");
                let edits: Vec<(String, Option<String>)> = cfg_keys(&cfg);
                let mut again = Prefs::default();
                apply_edits(&mut again, &edits, &games);
                assert_eq!(again.plays_with, prefs.plays_with, "{case}");
                assert_eq!(again.plays_with_game, prefs.plays_with_game, "{case}");
            }
        }
    }

    #[test]
    fn ds_runs_on_keeps_the_system_choice_and_a_different_game_choice() {
        use super::*;
        let games=vec![GameRef {system:"nds".into(),file:"Game.nds".into(),key:"identity".into()}];
        let edits=vec![("nds.emulator".into(),Some(POCKET_CORE.into())),("nds.core".into(),Some("dsperate".into())),
            ("nds[\"Game.nds\"].emulator".into(),Some(POCKET_CORE.into())),("nds[\"Game.nds\"].core".into(),Some("melondsds".into()))];
        let mut prefs=Prefs::default();apply_edits(&mut prefs,&edits,&games);
        assert_eq!(prefs.plays_with.get("nds").map(String::as_str),Some("own:dsperate"));
        assert_eq!(prefs.plays_with_game.get("identity").map(String::as_str),Some("own:melondsds"));
        let cfg=cfg_from_prefs(&prefs,&["nds"],&games);
        for (key,value) in &edits {assert_eq!(cfg.get(key),value.as_deref(),"{key}");}
    }
    /// The Runs on page and the launch agree on armGBA for every Game Boy console: chosen for the console, for one game, or
    /// for a game while the console has an app; the page writes back what it read (01.12.2026).
    #[test]
    fn armgba_runs_on_and_the_launch_never_decide_differently() {
        use super::*;
        use crate::emu_choice::{self, Ctx, EsEmulator, Runner};
        use crate::play_route::{own_core, Phone, PhoneApp, Way};
        for (system, file, profile) in [("gba", "A.gba", "retroarch:mgba"), ("gb", "A.gb", "retroarch:gambatte"), ("gbc", "A.gbc", "retroarch:gambatte")] {
            // mGBA by name where armGBA is the Game Boy Advance default (05.12.2026).
            let named: &[Option<&str>] = if system == "gba" { &[Some("own:armgba"), Some("own:mgba"), Some("own:gba_ds")] } else { &[Some("own:armgba")] };
            for system_choice in [&[None, Some("x.one")][..], named].concat() {
                for game_choice in [&[None, Some(OWN), Some("x.one")][..], named].concat() {
                    let mut phone = Phone::default();
                    phone.apps.insert(profile.to_string(), vec![PhoneApp { package: "x.one".into(), label: "One".into() }]);
                    phone.cores.extend([own_core(system, false).unwrap().to_string(), "armgba".to_string(), "mgba".to_string(), "gba_ds".to_string()]);
                    let key = "qa:primary:ROMs/x/A".to_string();
                    let mut prefs = Prefs::default();
                    if let Some(c) = system_choice {
                        prefs.plays_with.insert(crate::play_route::system_key(system).to_string(), c.to_string());
                    }
                    if let Some(c) = game_choice {
                        prefs.plays_with_game.insert(key.clone(), c.to_string());
                    }
                    let games = [GameRef { system: system.into(), file: file.into(), key: key.clone() }];
                    let cfg = cfg_from_prefs(&prefs, &[system], &games);
                    let emulators: Vec<EsEmulator> = phone.apps_for(system).iter().map(|a| EsEmulator { name: a.package.clone(), cores: vec![], default_core: None }).collect();
                    // As `App::phone_inputs` / `phone_pocket_cores`: mGBA, armGBA and GBA DS on GBA.
                    let pocket_cores: &[&str] = if crate::play_route::armgba_default(system) { &["mgba", "armgba", "gba_ds"] } else { crate::armgba::with_armgba(&[]) };
                    let ctx = Ctx { system, emulators: &emulators, pocket_core: phone.own_core(system), pocket_cores, file_ok: true, fell_back: false, default_override: None, rocknix_first: false };
                    let page = emu_choice::resolve(&ctx, &cfg, Some(file)).runner;
                    let launch = match phone.way(system, game_choice, system_choice) {
                        Way::Own { core } | Way::NeedsCore { core } => Runner::new(POCKET_CORE, &core),
                        Way::App(a) => Runner::new(&a.package, ""),
                        Way::NoApp { .. } => Runner::default(),
                    };
                    let case = format!("{system} system {system_choice:?} game {game_choice:?}");
                    assert_eq!(page, launch, "{case}");
                    // The page saves what it shows: the same choices come back.
                    let edits: Vec<(String, Option<String>)> = cfg_keys(&cfg);
                    let mut again = Prefs::default();
                    apply_edits(&mut again, &edits, &games);
                    assert_eq!(again.plays_with, prefs.plays_with, "{case}");
                    assert_eq!(again.plays_with_game, prefs.plays_with_game, "{case}");
                }
            }
        }
    }

    /// The emulator and core keys `cfg_from_prefs` wrote, as the page's edits.
    fn cfg_keys(cfg: &crate::emu_choice::Cfg) -> Vec<(String, Option<String>)> {
        cfg.choice_lines().iter().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), Some(v.to_string()))).collect()
    }

    use super::*;
    use crate::play_route::Prefs;

    fn games() -> Vec<GameRef> {
        vec![
            GameRef { system: "psp".into(), file: "Alpha.iso".into(), key: "00000000000000a1".into() },
            GameRef { system: "psp".into(), file: "Be=ta #2.iso".into(), key: "00000000000000b2".into() },
            GameRef { system: "wii".into(), file: "Mario.rvz".into(), key: "00000000000000c3".into() },
        ]
    }

    /// The handheld view's system names carry no "(experimental)": PSP and Dreamcast said it on the shelf and in the system
    /// menu, and it read as a warning about the system (the Odin hand test, 15.11.). DS left the list on 12.11. already.
    #[test]
    fn the_system_names_say_no_experimental() {
        let cfg = es_systems(&[std::path::PathBuf::from("/storage/emulated/0/ROMs")]);
        let full = |id: &str| -> String {
            let line = cfg.lines().find(|l| l.contains(&format!("<name>{id}</name>"))).unwrap_or_else(|| panic!("{id} in {cfg}"));
            line.split("<fullname>").nth(1).and_then(|s| s.split("</fullname>").next()).unwrap().to_string()
        };
        assert_eq!(full("nds"), "Nintendo DS");
        assert_eq!(full("gba"), "Game Boy Advance");
        for id in ["n64", "psp", "saturn", "dreamcast"] {
            assert!(!full(id).to_lowercase().contains("experimental"), "{id}: {}", full(id));
        }
        assert!(!cfg.to_lowercase().contains("experimental"), "{cfg}");
    }

    #[test]
    fn the_runs_on_page_reads_and_writes_the_same_choices_mobile_does() {
        let mut prefs = Prefs::default();
        prefs.plays_with.insert("psp".into(), "org.ppsspp.ppsspp".into());
        prefs.plays_with.insert("gamecube".into(), "org.dolphinemu.dolphinemu".into());
        prefs.plays_with_game.insert("00000000000000a1".into(), OWN.into());
        prefs.plays_with_game.insert("00000000000000b2".into(), "org.ppsspp.ppssppgold".into());
        let cfg = cfg_from_prefs(&prefs, &["psp", "wii", "gba"], &games());
        assert_eq!(cfg.get("psp.emulator"), Some("org.ppsspp.ppsspp"));
        // Wii without a choice of its own follows GameCube's app (`play_route::system_choice`).
        assert_eq!(cfg.get("wii.emulator"), Some("org.dolphinemu.dolphinemu"));
        assert_eq!(cfg.get("gba.emulator"), None);
        assert_eq!(cfg.get("psp[\"Alpha.iso\"].emulator"), Some(POCKET_CORE));
        // ES's name of a game: `=` and `#` taken out.
        assert_eq!(cfg.get("psp[\"Beta 2.iso\"].emulator"), Some("org.ppsspp.ppssppgold"));

        // What the page saves goes back into the same two maps; `.core` and every other key are not ours.
        let mut saved = Prefs::default();
        apply_edits(
            &mut saved,
            &[
                ("psp.emulator".into(), Some("org.ppsspp.ppsspp".into())),
                ("psp.core".into(), None),
                ("gamecube.emulator".into(), Some("org.dolphinemu.dolphinemu".into())),
                ("psp[\"Alpha.iso\"].emulator".into(), Some(POCKET_CORE.into())),
                ("psp[\"Beta 2.iso\"].emulator".into(), Some("org.ppsspp.ppssppgold".into())),
                ("psp.ratio".into(), Some("4:3".into())),
            ],
            &games(),
        );
        assert_eq!(saved, prefs);
        // pocket-core for a console and a removed key are both "our own player"; a removed game key is "like the system".
        apply_edits(
            &mut saved,
            &[("psp.emulator".into(), Some(POCKET_CORE.into())), ("gamecube.emulator".into(), None), ("psp[\"Alpha.iso\"].emulator".into(), None)],
            &games(),
        );
        assert!(saved.plays_with.is_empty());
        assert_eq!(saved.plays_with_game.len(), 1);
        // A game the library doesn't have, or a system nobody knows, changes nothing.
        let before = saved.clone();
        apply_edits(&mut saved, &[("psp[\"Nope.iso\"].emulator".into(), Some("x".into())), ("zzz.emulator".into(), Some("x".into()))], &games());
        assert_eq!(saved, before);
    }

    /// The "Runs on" page resolves with `emu_choice::resolve`; the launch asks `Phone::way`. Two functions, so this test is the
    /// guard: for every system kind, set of apps and choice they name the same runner (our player, or the same package).
    #[test]
    fn the_page_and_the_launch_never_decide_differently() {
        use crate::emu_choice::{self, Ctx, EsEmulator, Runner};
        use crate::play_route::{own_core, Phone, PhoneApp, Way};
        let apps = |names: &[&str]| -> Vec<PhoneApp> { names.iter().map(|p| PhoneApp { package: p.to_string(), label: p.to_string() }).collect() };
        let mut checked = 0;
        // gba: a bundled core; psp: a download core; ps2: no player of ours.
        for (system, file, profile) in [("gba", "A.gba", "retroarch:mgba"), ("psp", "A.iso", "psp"), ("ps2", "A.iso", "ps2"), ("wii", "A.rvz", "dolphin")] {
            for installed in [&[][..], &["x.one"][..], &["x.one", "x.two"][..]] {
                for core_there in [false, true] {
                    for system_choice in [None, Some("x.one"), Some("x.two"), Some("gone.app")] {
                        for game_choice in [None, Some(OWN), Some("x.one"), Some("x.two"), Some("gone.app")] {
                            let mut phone = Phone::default();
                            phone.apps.insert(profile.to_string(), apps(installed));
                            if core_there {
                                phone.cores.extend(own_core(system, false).or_else(|| crate::play_route::optional_core(system)).map(str::to_string));
                            }
                            let mut prefs = Prefs::default();
                            if let Some(c) = system_choice {
                                prefs.plays_with.insert(crate::play_route::system_key(system).to_string(), c.to_string());
                            }
                            let key = "com.android.externalstorage.documents:primary:ROMs/x/A".to_string();
                            if let Some(c) = game_choice {
                                prefs.plays_with_game.insert(key.clone(), c.to_string());
                            }
                            let way = phone.way(system, game_choice, system_choice);
                            let emulators: Vec<EsEmulator> = phone.apps_for(system).iter().map(|a| EsEmulator { name: a.package.clone(), cores: vec![], default_core: None }).collect();
                            let games = [GameRef { system: system.to_string(), file: file.to_string(), key }];
                            let cfg = cfg_from_prefs(&prefs, &[system], &games);
                            // As `App::phone_inputs`: the phone's usual core (or optional core with app_first).
                            let pocket_core = phone.own_core(system).or_else(|| crate::play_route::optional_core(system));
                            let ctx = Ctx { system, emulators: &emulators, pocket_core, pocket_cores: &[], file_ok: true, fell_back: false, default_override: None, rocknix_first: crate::play_route::app_first(system, &phone) };
                            let page = emu_choice::resolve(&ctx, &cfg, Some(file)).runner;
                            let launch = match &way {
                                Way::Own { core } | Way::NeedsCore { core } => Runner::new(POCKET_CORE, core),
                                Way::App(a) => Runner::new(&a.package, ""),
                                Way::NoApp { .. } => Runner::default(),
                            };
                            assert_eq!(page, launch, "{system} apps {installed:?} core {core_there} system {system_choice:?} game {game_choice:?}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 4 * 3 * 2 * 4 * 5);
    }

    /// A card's folders are entries of the shelf as internal storage's are, with their real names:
    /// one entry per ROMs folder that has the system.
    #[test]
    fn each_roms_folder_s_system_folders_are_listed_with_their_real_names() {
        let dir = crate::testutil::TestDir::new("es-systems-roots");
        for d in ["a/ROMs/GBA", "b/roms/gba", "b/roms/PS2"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let cfg = es_systems(&[dir.join("a/ROMs"), dir.join("b/roms")]);
        for path in ["a/ROMs/GBA", "b/roms/gba", "b/roms/PS2"] {
            assert!(cfg.contains(&format!("<path>{}</path>", dir.join(path).display())), "{path}: {cfg}");
        }
        assert!(!cfg.contains(&format!("<path>{}</path>", dir.join("a/ROMs/ps2").display())), "PS2 is on the card only");
    }

    #[test]
    fn the_library_lists_our_systems_and_the_ones_only_an_app_plays_where_the_folders_are() {
        let dir = crate::testutil::TestDir::new("es-systems");
        std::fs::create_dir_all(dir.join("gc")).unwrap();
        let cfg = es_systems(&[dir.to_path_buf()]);
        let root = dir.display().to_string();
        let systems: Vec<(String, String)> = roxmltree::Document::parse(&cfg).unwrap().descendants().filter(|n| n.has_tag_name("system"))
            .map(|n| (n.children().find(|c| c.has_tag_name("name")).and_then(|c| c.text()).unwrap().to_string(), n.children().find(|c| c.has_tag_name("path")).and_then(|c| c.text()).unwrap().to_string())).collect();
        let at = |name: &str| systems.iter().find(|(n, _)| n == name).map(|(_, p)| p.as_str());
        // A system of our player is there, with the folder under the games folder.
        assert_eq!(at("gba"), Some(format!("{root}/gba").as_str()));
        assert_eq!(at("psp"), Some(format!("{root}/psp").as_str()));
        assert_eq!(at("pico-8"), Some(format!("{root}/pico-8").as_str()));
        assert_eq!(at("pc"), Some(format!("{root}/pc").as_str()));
        // The ones only an app plays are always there; GameCube takes the folder the library has (`gc`).
        assert_eq!(at("ps2"), Some(format!("{root}/ps2").as_str()));
        assert_eq!(at("gamecube"), Some(format!("{root}/gc").as_str()));
        assert!(at("wii").is_some() && at("3ds").is_some() && at("xbox").is_some() && at("wiiu").is_some(), "Wii U in Cemu (05.12.2026)");
        for id in ["arcade", "fbneo", "mame", "neogeo", "cps1", "cps2", "cps3"] {
            assert_eq!(at(id), Some(format!("{root}/{id}").as_str()), "arcade sets play in RetroArch");
        }
        // Nothing of ROCKNIX's that no player of ours or app has a way for (ports, ScummVM), and no Switch, ever.
        for none in ["ports", "scummvm", "switch"] {
            assert!(at(none).is_none(), "{none}");
        }
        assert!(!cfg.contains("/storage/roms"));
    }

    /// An unlock played from the Mobile view is a cup and a card count in the handheld view (and the other way round):
    /// the player keeps a game's tally under the system the view that started it gives the folder (`Summary::path`), the
    /// Mobile view by `document_library::folder_system`, the handheld view by its system list and, for another card's
    /// names, `library::system_for_folder`. Every folder name the handheld view reads (each system's folder, the other
    /// names it takes, other cards' tags, aliases and full names) is tried with real tallies, cups and card counts, both
    /// ways. Where the two names differ for the same games (`WSC`) the other view's tally is read
    /// (`snapshot::other_view`); the names that mean different consoles in the two views are listed by name,
    /// so a new difference fails.
    #[test]
    fn an_unlock_from_either_android_view_is_a_cup_in_the_other() {
        use crate::achievements::snapshot::Summary;
        let data = crate::testutil::TestDir::new("android-views-tallies");
        let roms = data.join("ROMs");
        std::fs::create_dir_all(&roms).unwrap();
        let cfg = data.join("es_systems.cfg");
        std::fs::write(&cfg, super::es_systems(&[roms.clone()])).unwrap();
        let catalog = crate::library::all_systems(&cfg).unwrap();
        let mut names: Vec<String> = catalog.iter().filter_map(|s| s.path.file_name().and_then(|n| n.to_str()).map(str::to_string)).collect();
        for (name, _, _) in super::EXTRA_SYSTEMS {
            names.push((*name).to_string());
        }
        for (tag, _) in crate::layouts::TAGS {
            names.push(tag.to_string());
            names.push(format!("Some System ({tag})"));
        }
        names.extend(crate::layouts::ALIASES.iter().map(|(a, _)| a.to_string()));
        names.extend(catalog.iter().flat_map(|s| [s.name.clone(), format!("{} ({})", s.name, s.id.to_uppercase())]));
        let mut once = std::collections::HashSet::new();
        names.retain(|n| once.insert(n.clone()));
        // ROMs/ngc: GameCube here (GCN, NGC), Neo Geo Pocket Color in the Mobile view (`.ngc` is its file type).
        const APART: &[&str] = &["ngc"];
        let (mut apart, mut seen) = (Vec::new(), 0);
        for (i, folder) in names.iter().enumerate() {
            let handheld = crate::library::system_for_folder(folder, &catalog).map(|s| s.id.clone());
            let mobile = crate::document_library::folder_system(&format!("{folder}/Game {i}.bin")).map(|s| s.0.to_string());
            let (Some(handheld), Some(mobile)) = (handheld, mobile) else { continue };
            seen += 1;
            let rom = roms.join(folder).join(format!("Game {i}.bin"));
            let mut meet = true;
            for (played, shown) in [(mobile.as_str(), handheld.as_str()), (handheld.as_str(), mobile.as_str())] {
                let _ = std::fs::remove_dir_all(data.join("achievements"));
                Summary { game_id: 7, total: 10, unlocked: 5, updated: 100, ..Default::default() }.save(&data, played, &rom);
                let cups = crate::trophies::cups(&crate::trophies::kept(&data), [(shown, rom.as_path(), "Game")].into_iter());
                let card = Summary::load(&data, shown, &rom).map(|s| (s.unlocked, s.total));
                let console = crate::achievements::snapshot::console_tally(&data, shown, [rom.as_path()].into_iter());
                meet &= cups.len() == 1 && cups[0].tier == crate::trophies::Tier::Silver && card == Some((5, 10)) && console == Some((5, 10, 1));
            }
            if !meet {
                apart.push(folder.as_str());
            }
        }
        assert!(seen > 60, "the folder names were read: {seen}");
        apart.sort_unstable();
        assert_eq!(apart, APART, "folders whose unlock from one Android view is no cup or count in the other");
    }

    /// Community folder names (with spaces, hyphens, full names or aliases) on a second SD card must put every
    /// EXTRA_SYSTEMS console and bundled console on the shelf and in Add games, never falling back to an empty
    /// internal-storage folder.
    #[test]
    fn every_extra_and_bundled_system_with_community_folder_names_on_sd_card_reaches_the_shelf() {
        let cases: &[(&str, &[(&str, &str)])] = &[
            ("wiiu", &[("Wii U", "Kart.wua"), ("wii-u", "World.wud"), ("Nintendo Wii U", "Maker.wux"), ("Cemu", "Home.wuhb")]),
            ("ps2", &[("PlayStation 2", "Racer.iso"), ("Sony PlayStation 2", "Quest.chd"), ("ps-2", "Arena.iso")]),
            ("gamecube", &[("GameCube", "Melee.rvz"), ("Nintendo GameCube", "Wind.iso"), ("GCN", "Prime.rvz"), ("gc", "Sunshine.rvz")]),
            ("wii", &[("Nintendo Wii", "Galaxy.rvz"), ("Wii", "Sports.wbfs")]),
            ("3ds", &[("Nintendo 3DS", "Link.3ds"), ("n3ds", "Kart7.cci"), ("New Nintendo 3DS", "Homebrew.3dsx")]),
            ("xbox", &[("Microsoft Xbox", "Halo.iso"), ("OG Xbox", "Jet.xiso")]),
            ("gba", &[("Game Boy Advance", "Advance.gba"), ("Game Boy Advance (GBA)", "Fusion.gba")]),
            ("snes", &[("Super Nintendo", "Chrono.sfc")]),
            ("megadrive", &[("Sega Genesis", "Sonic.md")]),
            ("nds", &[("Nintendo DS", "KartDS.nds")]),
            ("neogeo", &[("neogeo", "mslug.zip"), ("NEOGEO", "kof98.ZIP"), ("SNK Neo Geo", "garou.zip")]),
            ("arcade", &[("arcade", "sf2.zip"), ("ARCADE", "pacman.zip"), ("Arcade (FBN)", "dkong.zip")]),
            ("mame", &[("mame", "pacman.zip"), ("MAME", "galaga.zip"), ("mame2003", "dkong.zip")]),
            ("fbneo", &[("fbneo", "sf2ce.zip"), ("FBNEO", "1942.zip"), ("FinalBurn Neo", "1943.zip")]),
            ("cps1", &[("cps1", "ffight.zip"), ("CPS1", "ghouls.zip")]),
            ("cps2", &[("cps2", "ssf2t.zip"), ("CPS2", "avsp.zip")]),
            ("cps3", &[("cps3", "sfiii3.zip"), ("CPS3", "jojo.zip")]),
        ];
        // Structural guard: every EXTRA_SYSTEMS entry is covered.
        for (id, _, _) in super::EXTRA_SYSTEMS {
            assert!(cases.iter().any(|(c, _)| c == id), "missing multi-system case for EXTRA_SYSTEMS entry {id}");
        }
        let base = crate::testutil::TestDir::new("es-community-aliases-sd");
        for (i, (system, variants)) in cases.iter().enumerate() {
            for (j, (folder, file)) in variants.iter().enumerate() {
                let case_dir = base.join(format!("c{i}_{j}"));
                let internal = case_dir.join("internal/ROMs");
                let sd = case_dir.join("sdcard/ROMs");
                std::fs::create_dir_all(&internal).unwrap();
                let game_dir = sd.join(folder);
                std::fs::create_dir_all(&game_dir).unwrap();
                std::fs::write(game_dir.join(file), b"rom").unwrap();
                let cfg = case_dir.join("es_systems.cfg");
                std::fs::write(&cfg, es_systems(&[internal.clone(), sd.clone()])).unwrap();

                let catalog = crate::library::all_systems(&cfg).unwrap();
                let paths: Vec<&std::path::Path> = catalog.iter().filter(|s| s.id == *system).map(|s| s.path.as_path()).collect();
                assert_eq!(paths, vec![game_dir.as_path()], "{system} with SD folder '{folder}': Add games must point to SD card, not empty internal storage");
                assert!(!paths.iter().any(|p| p.starts_with(&internal)), "{system} with SD folder '{folder}' fell back to internal storage");

                let shelf = crate::library::load(&cfg).unwrap();
                let entry = shelf.iter().find(|s| s.name == *system).unwrap_or_else(|| panic!("{system} with SD folder '{folder}' missing from shelf"));
                assert_eq!(entry.games.len(), 1, "{system} with SD folder '{folder}': {:?}", entry.games);
            }
        }
    }

    /// The first start counted the games of `neogeo`, `arcade`, `fbneo` and `mame` and offered RetroArch for them, but the
    /// shelf's system list had none of them: the games were missing and Add games said "Folder without a system: neogeo".
    /// The class: every folder name Android's library knows (`document_library::system`) with a game the first start counts
    /// is on the shelf with that game, as the same system with the same launcher, and never a folder without a system.
    /// Where our player has no core and no app is there, Play names the app that is missing.
    #[test]
    fn every_folder_the_first_start_counts_is_on_the_shelf_as_the_same_system() {
        use crate::{android_first_start as first, document_library as docs, play_route};
        // Known to the library, left off the shelf on purpose.
        const LEFT_OUT: &[(&str, &str)] = &[("psvita", "no Vita app takes a game from another app, so nothing could start it")];
        // On the shelf under another name than the library's: `ngc` is GameCube there and the type of Neo Geo Pocket Color
        // files for the library, `WSC` is WonderSwan Color there and WonderSwan, with the same core, for the library.
        const APART: &[&str] = &["ngc", "NGC", "WSC"];
        let mut names: Vec<String> = docs::SYSTEM_IDS.iter().map(|s| s.to_string()).collect();
        names.extend(["arcade", "fbneo", "mame", "neogeo", "cps1", "cps2", "cps3"].map(String::from));
        names.extend(crate::systems::SYSTEMS.iter().filter_map(|s| s.catalog).flat_map(|c| c.lookup).filter(|n| !docs::shelf_type(n)).map(|n| n.to_string()));
        names.extend(crate::layouts::ALIASES.iter().map(|(a, _)| a.to_string()));
        names.extend(crate::layouts::TAGS.iter().map(|(t, _)| t.to_string()));
        names.sort();
        names.dedup();
        let base = crate::testutil::TestDir::new("first-start-shelf");
        let (mut wrong, mut seen) = (Vec::new(), std::collections::BTreeSet::new());
        for (i, name) in names.iter().enumerate() {
            let Some(known) = docs::system(name) else {
                if ["arcade", "fbneo", "mame", "neogeo", "cps1", "cps2", "cps3"].contains(&name.as_str()) {
                    wrong.push(format!("{name}: Android's library doesn't know it"));
                }
                continue;
            };
            if LEFT_OUT.iter().any(|(id, _)| *id == known.0) || APART.contains(&name.as_str()) {
                continue;
            }
            // A game of one file: a zip where the system takes one, and no sheet, which would need its tracks.
            let takes = docs::takes(known.0);
            let ext = takes.iter().find(|e| **e == "zip").or_else(|| takes.iter().find(|e| !matches!(**e, "cue" | "m3u" | "gdi" | "ccd"))).unwrap();
            let storage = base.join(format!("s{i}"));
            let roms = storage.join("emulated/0/ROMs");
            std::fs::create_dir_all(roms.join(name)).unwrap();
            std::fs::write(roms.join(name).join(format!("mslug.{ext}")), b"game").unwrap();
            let found = first::find_game_folders(&first::RealDisk, &storage, true);
            assert_eq!(first::systems_found(&found), [known.0], "{name}: the first start counts it");
            assert_eq!(found[0].games, Some(1), "{name}");

            let cfg = storage.join("es_systems.cfg");
            std::fs::write(&cfg, es_systems(&[roms.clone()])).unwrap();
            let catalog = crate::library::all_systems(&cfg).unwrap();
            let strays = crate::library::stray_folders(&roms, &catalog);
            if !strays.is_empty() {
                wrong.push(format!("{name}: Folder without a system"));
            }
            let shelf = crate::library::load(&cfg).unwrap();
            let Some(system) = shelf.iter().find(|s| !s.games.is_empty()) else {
                wrong.push(format!("{name}/mslug.{ext}: {} for the first start, not on the shelf", known.0));
                continue;
            };
            assert_eq!(system.games.len(), 1, "{name}: {:?}", system.games);
            if docs::system(&system.name).map(|s| (s.0, s.2)) != Some((known.0, known.2)) {
                wrong.push(format!("{name}: {} for the first start, {} on the shelf", known.0, system.name));
            }
            if play_route::bundled_core(&system.name).is_none() {
                let play_route::Way::NoApp { profile } = play_route::Phone::default().way(&system.name, None, None) else {
                    panic!("{name}: no app is installed");
                };
                assert_eq!(profile, known.2, "{name}: the app Play asks for is the one the first start offers");
                assert!(crate::document_check::app_missing(&profile).is_some(), "{name}: Play says nothing about the missing app ({profile})");
            }
            seen.insert(known.0);
        }
        assert!(wrong.is_empty(), "the first start and the shelf disagree:\n{}", wrong.join("\n"));
        for id in docs::SYSTEM_IDS {
            assert!(seen.contains(id) != LEFT_OUT.iter().any(|(out, _)| *out == id), "{id}: on the shelf, or left out with a reason");
        }
    }

    /// Each arcade folder starts the RetroArch core its sets are made for: MAME's in MAME, FinalBurn Neo's (Neo Geo and
    /// Capcom's boards as on the Linux handhelds) in FinalBurn Neo. Both cores are in RetroArch's own Android downloads.
    #[test]
    fn arcade_folders_start_the_core_their_sets_are_made_for() {
        use crate::play_route::{Phone, PhoneApp, Way};
        let ra = PhoneApp { package: "com.retroarch.aarch64".into(), label: "RetroArch".into() };
        for (system, profile) in [
            ("arcade", "retroarch:mame"),
            ("mame", "retroarch:mame"),
            ("fbneo", "retroarch:fbneo"),
            ("neogeo", "retroarch:fbneo"),
            ("cps1", "retroarch:fbneo"),
            ("cps2", "retroarch:fbneo"),
            ("cps3", "retroarch:fbneo"),
        ] {
            assert_eq!(crate::play_route::profile_of(system), Some(profile), "{system}");
            assert_eq!(crate::play_route::choice_key(system), system, "a choice for one arcade folder is not another's");
            assert!(crate::play_route::all_profiles().split(',').any(|p| p == profile), "{profile}: the phone is asked for it");
            let mut phone = Phone::default();
            phone.apps.insert(profile.into(), vec![ra.clone()]);
            assert_eq!(phone.way(system, None, None), Way::App(ra.clone()), "{system}");
            assert_eq!(Phone::default().way(system, None, None), Way::NoApp { profile: profile.into() }, "{system}");
        }
    }

    /// Duplicate roots or symlinks never emit duplicate paths; two distinct folders for the same system in one root
    /// keep both folders' games on one shelf; an ambiguous tag like NGPC maps only to its primary system (`ngpc`).
    #[test]
    fn duplicate_roots_and_ambiguous_tags_never_double_list_or_misfile_folders() {
        let dir = crate::testutil::TestDir::new("es-alias-dedup");
        let internal = dir.join("internal/ROMs");
        let sd = dir.join("sdcard/ROMs");
        std::fs::create_dir_all(&internal).unwrap();
        std::fs::create_dir_all(sd.join("wiiu")).unwrap();
        std::fs::create_dir_all(sd.join("Wii U")).unwrap();
        std::fs::create_dir_all(sd.join("NGPC")).unwrap();
        std::fs::write(sd.join("wiiu/Alpha.wua"), b"a").unwrap();
        std::fs::write(sd.join("Wii U/Beta.wua"), b"b").unwrap();
        std::fs::write(sd.join("NGPC/Match.ngc"), b"c").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(sd.join("Wii U"), sd.join("wii-u")).unwrap();

        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, es_systems(&[internal.clone(), sd.clone(), sd.clone()])).unwrap();
        let catalog = crate::library::all_systems(&cfg).unwrap();

        let wiiu_paths: Vec<&std::path::Path> = catalog.iter().filter(|s| s.id == "wiiu").map(|s| s.path.as_path()).collect();
        assert_eq!(wiiu_paths, vec![sd.join("wiiu").as_path(), sd.join("Wii U").as_path()], "exact folder first, alias second, symlink and duplicate root deduped");

        let ngpc_paths: Vec<&std::path::Path> = catalog.iter().filter(|s| s.id == "ngpc").map(|s| s.path.as_path()).collect();
        let ngp_paths: Vec<&std::path::Path> = catalog.iter().filter(|s| s.id == "ngp").map(|s| s.path.as_path()).collect();
        assert_eq!(ngpc_paths, vec![sd.join("NGPC").as_path()]);
        assert_eq!(ngp_paths, vec![internal.join("ngp").as_path()], "NGPC must not match ngp");

        let shelf = crate::library::load(&cfg).unwrap();
        let wiiu = shelf.iter().find(|s| s.name == "wiiu").expect("wiiu on shelf");
        assert_eq!(wiiu.games.len(), 2, "both folders' games merged into one shelf: {:?}", wiiu.games);
    }

    #[test]
    fn azahar_and_dolphin_runs_on_and_launch_agree_across_all_combinations() {
        use crate::emu_choice::{self, Ctx, EsEmulator, Runner};
        use crate::play_route::{app_first, optional_core, Phone, PhoneApp, Way, AZAHAR_CHOICE, DOLPHIN_CHOICE};
        for (system, file, profile, pkg, own_val, core) in [
            ("3ds", "Kart7.3ds", "3ds", "org.azahar_emu.azahar", AZAHAR_CHOICE, "azahar"),
            ("gamecube", "Melee.rvz", "dolphin", "org.dolphinemu.dolphinemu", DOLPHIN_CHOICE, "dolphin"),
            ("wii", "Galaxy.rvz", "dolphin", "org.dolphinemu.dolphinemu", DOLPHIN_CHOICE, "dolphin"),
        ] {
            let pocket_cores: &'static [&'static str] = if core == "azahar" { &["azahar"] } else { &["dolphin"] };
            for has_app in [false, true] {
                for has_core in [false, true] {
                    for system_choice in [None, Some(pkg), Some(own_val)] {
                        for game_choice in [None, Some(pkg), Some(own_val)] {
                            let mut phone = Phone::default();
                            if has_app {
                                phone.apps.insert(profile.to_string(), vec![PhoneApp { package: pkg.into(), label: "App".into() }]);
                            }
                            if has_core {
                                phone.cores.insert(core.into());
                            }
                            let key = format!("qa:primary:ROMs/{system}/{file}");
                            let mut prefs = Prefs::default();
                            if let Some(c) = system_choice {
                                prefs.plays_with.insert(crate::play_route::choice_key(system).to_string(), c.to_string());
                            }
                            if let Some(c) = game_choice {
                                prefs.plays_with_game.insert(key.clone(), c.to_string());
                            }
                            let games = [GameRef { system: system.into(), file: file.into(), key: key.clone() }];
                            let cfg = cfg_from_prefs(&prefs, &[system], &games);
                            let emulators: Vec<EsEmulator> = phone.apps_for(system).iter().map(|a| EsEmulator { name: a.package.clone(), cores: vec![], default_core: None }).collect();
                            let ctx = Ctx {
                                system,
                                emulators: &emulators,
                                pocket_core: optional_core(system),
                                pocket_cores,
                                file_ok: true,
                                fell_back: false,
                                default_override: None,
                                rocknix_first: app_first(system, &phone),
                            };
                            let page = emu_choice::resolve(&ctx, &cfg, Some(file)).runner;
                            let launch = match phone.way(system, game_choice, system_choice) {
                                Way::Own { core } | Way::NeedsCore { core } => Runner::new(POCKET_CORE, &core),
                                Way::App(a) => Runner::new(&a.package, ""),
                                Way::NoApp { .. } => Runner::default(),
                            };
                            assert_eq!(page, launch, "{system} app={has_app} core={has_core} sys={system_choice:?} game={game_choice:?}");
                            // Round-trip prefs -> cfg -> apply_edits -> prefs.
                            let edits = cfg_keys(&cfg);
                            let mut again = Prefs::default();
                            apply_edits(&mut again, &edits, &games);
                            assert_eq!(again, prefs, "round-trip {system} sys={system_choice:?} game={game_choice:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn android_es_systems_routes_sega32x_pcenginecd_and_fds_across_folder_aliases_and_extensions() {
        let base = crate::testutil::TestDir::new("android-32x-pcecd-fds");
        let cases: &[(&str, &[(&str, &[&str])])] = &[
            ("sega32x", &[
                ("sega32x", &["Virtua Racing Deluxe.32x", "Doom.bin", "Knuckles Chaotix.md"]),
                ("32x", &["Star Wars Arcade.zip", "Tempo.7z"]),
                ("Sega 32X", &["After Burner.32x"]),
            ]),
            ("segacd", &[
                ("segacd", &["Sonic CD.chd"]),
                ("megacd", &["Lunar.cue", "Lunar.bin"]),
                ("megacdjp", &["Silpheed.iso"]),
                ("Mega CD", &["Night Trap.m3u", "Night Trap (Disc 1).chd", "Night Trap (Disc 2).chd"]),
            ]),
            ("pcenginecd", &[
                ("pcenginecd", &["Rondo of Blood.chd"]),
                ("pcecd", &["Ys Book I & II.cue", "Ys Book I & II.bin"]),
                ("tg16cd", &["Lords of Thunder.ccd"]),
                ("tg-cd", &["Gate of Thunder.m3u", "Gate of Thunder (Disc 1).chd", "Gate of Thunder (Disc 2).chd"]),
            ]),
            ("fds", &[
                ("fds", &["Doki Doki Panic.fds", "Metroid.zip", "Zelda.7z"]),
                ("Famicom Disk System", &["Super Mario Bros 2.fds"]),
            ]),
        ];
        for (i, (system, variants)) in cases.iter().enumerate() {
            for (j, (folder, files)) in variants.iter().enumerate() {
                let root = base.join(format!("c{i}_{j}/ROMs"));
                let dir = root.join(folder);
                std::fs::create_dir_all(&dir).unwrap();
                for f in *files {
                    let body: &[u8] = if f.ends_with(".cue") {
                        if *f == "Lunar.cue" {
                            b"FILE \"Lunar.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n"
                        } else {
                            b"FILE \"Ys Book I & II.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n"
                        }
                    } else if f.ends_with(".m3u") {
                        if *f == "Night Trap.m3u" {
                            b"Night Trap (Disc 1).chd\nNight Trap (Disc 2).chd\n"
                        } else {
                            b"Gate of Thunder (Disc 1).chd\nGate of Thunder (Disc 2).chd\n"
                        }
                    } else {
                        b"rom"
                    };
                    std::fs::write(dir.join(f), body).unwrap();
                }
                let cfg = base.join(format!("c{i}_{j}/es_systems.cfg"));
                std::fs::write(&cfg, es_systems(&[root.clone()])).unwrap();
                let catalog = crate::library::all_systems(&cfg).unwrap();
                assert_eq!(crate::library::misfiled_count(&catalog), 0, "{system}/{folder}: no file should count as misfiled");
                let shelf = crate::library::load(&cfg).unwrap();
                let entry = shelf.iter().find(|s| s.name == *system).unwrap_or_else(|| panic!("{system} with folder '{folder}' missing from Android shelf"));
                assert!(!entry.games.is_empty(), "{system} with folder '{folder}' has no games");
                if *folder == "tg-cd" || *folder == "Mega CD" {
                    assert_eq!(entry.games.len(), 1, "multi-disc .m3u collapses its discs into one shelf entry: {:?}", entry.games);
                } else if *folder == "pcecd" || *folder == "megacd" {
                    assert_eq!(entry.games.len(), 1, ".cue hides its .bin track: {:?}", entry.games);
                } else {
                    assert_eq!(entry.games.len(), files.len(), "{system}/{folder}: expected all files on shelf: {:?}", entry.games);
                }
            }
        }
    }
}
