//! Tests that only need the library's public functions and real files in a scratch folder: importing another SD card
//! (`sd_import`) and naming games by their checksum (`rom_id`). They live in a program of their own, so that the compiler
//! doesn't hold them together with the whole library's unit tests; the modules keep the names the tests have there.

use std::ops::Deref;
use std::path::Path;

/// A scratch folder for one test, removed with everything in it when it is dropped, also when the test panics.
struct TestDir(tempfile::TempDir);

impl TestDir {
    fn new(label: &str) -> TestDir {
        TestDir(tempfile::Builder::new().prefix(&format!("pocketui-{label}-")).tempdir().expect("a scratch folder in the temp dir"))
    }
}

impl Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        // Background writers of the code under test (the gamelist cache) make their folder again when they are late.
        pocket_ui::gamelist::join_writers();
    }
}

// Named functions, not closures: the functions under test are generic over these arguments, and each closure of its own
// would be compiled as another copy of them.
fn never_stop() -> bool {
    false
}

const NEVER_STOP: fn() -> bool = never_stop;

// Where `src/linux_modules.rs` has the import.
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
mod sd_import {
    mod tests {
        use crate::{never_stop, TestDir};
        use pocket_ui::library::SysInfo;
        use pocket_ui::sd_import::{apply, plan, Plan, Receipt, Target};
        use std::fs;
        use std::path::{Path, PathBuf};

        fn ignore_progress(_: usize, _: usize) {}

        /// A made-up handheld (`here/`: `roms/<id>`, `roms/bios`, `data/`) and another card (`card/`).
        struct World {
            root: TestDir,
        }

        const PLENTY: fn(&Path) -> Option<u64> = |_| Some(1 << 40);

        impl World {
            fn new(label: &str) -> World {
                let w = World { root: TestDir::new(&format!("sd-import-{label}")) };
                for id in ["gba", "gbc", "snes", "psx", "nds", "psp", "bios"] {
                    fs::create_dir_all(w.here().join("roms").join(id)).unwrap();
                }
                fs::create_dir_all(w.data()).unwrap();
                fs::create_dir_all(w.card()).unwrap();
                w
            }

            fn here(&self) -> PathBuf {
                self.root.join("here")
            }

            fn card(&self) -> PathBuf {
                self.root.join("card")
            }

            fn data(&self) -> PathBuf {
                self.here().join("data")
            }

            fn roms(&self, rel: &str) -> PathBuf {
                self.here().join("roms").join(rel)
            }

            fn put(&self, rel: &str, bytes: &[u8]) -> PathBuf {
                let path = self.root.join(rel);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, bytes).unwrap();
                path
            }

            fn target(&self) -> Target {
                let sys = |id: &str, name: &str, exts: &[&str]| SysInfo {
                    id: id.into(),
                    name: name.into(),
                    folder: format!("roms/{id}"),
                    path: self.roms(id),
                    extensions: exts.iter().map(|e| e.to_string()).collect(),
                };
                Target {
                    roms_root: self.here().join("roms"),
                    bios_dir: self.roms("bios"),
                    data_dir: self.data(),
                    catalog: vec![
                        sys("gba", "Game Boy Advance", &["gba", "zip"]),
                        sys("gbc", "Game Boy Color", &["gbc", "zip"]),
                        sys("snes", "Super Nintendo", &["sfc", "smc", "zip"]),
                        sys("psx", "PlayStation", &["cue", "bin", "chd", "m3u"]),
                        sys("nds", "Nintendo DS", &["nds", "zip"]),
                        sys("psp", "PlayStation Portable", &["iso", "cso", "pbp"]),
                    ],
                    read_in_place: vec![self.here().join("roms")],
                }
            }

            fn plan(&self) -> Plan {
                plan(&self.card(), &self.target(), &PLENTY)
            }
        }

        fn png() -> Vec<u8> {
            let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
            b.extend_from_slice(&[7u8; 40]);
            b
        }

        #[test]
        fn a_save_beside_the_game_goes_beside_the_copy() {
            let w = World::new("beside");
            w.put("card/ROMS/SFC/Super Mario World.sfc", b"smw-rom");
            w.put("card/ROMS/SFC/Super Mario World.srm", b"smw-save");
            w.put("card/ROMS/gba/Golden Sun.gba", b"gs");
            w.put("card/ROMS/gba/Golden Sun.gba.sav", b"gs-save");
            let plan = w.plan();
            let out = apply(&plan, &w.data(), ignore_progress, never_stop);
            assert_eq!(out.failed, 0, "{plan:#?} {out:?}");
            assert_eq!(fs::read(w.roms("snes/Super Mario World.srm")).unwrap(), b"smw-save");
            assert_eq!(fs::read(w.roms("gba/Golden Sun.srm")).unwrap(), b"gs-save");
        }

        #[test]
        fn a_different_save_here_stays_and_is_named_an_equal_one_is_nothing_to_do() {
            let w = World::new("conflict");
            w.put("card/Roms/GBA/Pokemon Emerald.gba", b"emerald-rom");
            w.put("card/Roms/GBA/Golden Sun.gba", b"gs-rom");
            w.put("card/saves/gba/Pokemon Emerald.srm", b"card-save");
            w.put("card/saves/gba/Golden Sun.srm", b"same-save");
            w.put("here/roms/gba/Pokemon Emerald.srm", b"my-save-here");
            w.put("here/roms/gba/Golden Sun.srm", b"same-save");

            let plan = w.plan();
            assert_eq!(plan.save_conflicts(), 1, "{plan:?}");
            assert!(plan.conflicts.iter().any(|i| i.dst.ends_with("Pokemon Emerald.srm")));
            assert!(plan.same.iter().any(|i| i.dst.ends_with("Golden Sun.srm")));
            let out = apply(&plan, &w.data(), ignore_progress, never_stop);
            assert_eq!(fs::read(w.roms("gba/Pokemon Emerald.srm")).unwrap(), b"my-save-here");
            assert_eq!((out.kept_saves, out.copied_saves), (1, 0));
            assert!(out.sentences().iter().any(|s| s == "1 save here was different and stayed as it was."), "{:?}", out.sentences());
            let receipt = Receipt::from_json(&fs::read_to_string(out.receipt.unwrap()).unwrap()).unwrap();
            assert!(receipt.lines.iter().any(|l| l.status == "kept" && l.dst.ends_with("Pokemon Emerald.srm")));
        }

        #[test]
        fn a_different_game_of_the_same_name_stays() {
            let w = World::new("game-conflict");
            w.put("card/Roms/GBA/Advance Wars.gba", b"card-version");
            w.put("here/roms/gba/Advance Wars.gba", b"my-version!!");
            let plan = w.plan();
            assert_eq!(plan.conflicts.len(), 1);
            apply(&plan, &w.data(), ignore_progress, never_stop);
            assert_eq!(fs::read(w.roms("gba/Advance Wars.gba")).unwrap(), b"my-version!!");
        }

        #[test]
        fn a_different_game_here_gets_no_save_or_cover_from_the_other_card() {
            let w = World::new("other-version");
            w.put("card/Roms/GBA/Advance Wars.gba", b"card-version");
            w.put("card/Roms/GBA/Advance Wars.sav", b"card-save-beside");
            w.put("card/saves/gba/Advance Wars.srm", b"card-save");
            w.put("card/Roms/GBA/Imgs/Advance Wars.png", &png());
            w.put("here/roms/gba/Advance Wars.gba", b"my-version!!");
            let plan = w.plan();
            assert!(plan.copy.is_empty(), "{:?}", plan.copy);
            assert_eq!(plan.conflicts.len(), 1);
            apply(&plan, &w.data(), ignore_progress, never_stop);
            assert!(!w.roms("gba/Advance Wars.srm").exists());
        }
    }
}

mod rom_id {
    mod tests {
        use crate::{TestDir, NEVER_STOP};
        use pocket_ui::rom_id::{known, parse_dat, run_until, Cache};
        use std::path::Path;
        use std::time::Duration;

        fn dir(name: &str) -> TestDir {
            TestDir::new(&format!("romid-{name}"))
        }

        const GBA_DAT: &str = r#"clrmamepro (
	name "Nintendo - Game Boy Advance"
)

game (
	name "Mega Man & Bass (USA)"
	region "USA"
	rom ( name "Mega Man & Bass (USA).gba" size 4 crc 36C08112 md5 0 sha1 0 )
)
game (
	name "Mega Man & Bass (USA) (Virtual Console)"
	rom ( name "Mega Man & Bass (USA) (Virtual Console).gba" size 4 crc 36C08112 )
)
game (
	name "Advance Wars (USA)"
	rom ( name "Advance Wars (USA).gba" size 3 crc 352441C2 )
)
"#;

        fn write(path: &Path, bytes: &[u8]) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        #[test]
        fn the_dat_gives_the_cleanest_name_for_a_checksum() {
            let t = parse_dat(GBA_DAT);
            assert_eq!(crc32fast::hash(b"mmbs"), 0x36C0_8112);
            assert_eq!(t.get(&0x36C0_8112).map(String::as_str), Some("Mega Man & Bass (USA)"), "not the re-release");
            assert_eq!(t.get(&crc32fast::hash(b"abc")).map(String::as_str), Some("Advance Wars (USA)"));
            assert_eq!(t.len(), 2);
            assert!(parse_dat("<html>not a dat</html>").is_empty());
        }

        #[test]
        fn a_scene_named_file_gets_its_proper_name_from_the_checksum() {
            let d = dir("names");
            let rom = d.join("roms/gba/0902 - MM&B (U)(Venom).gba");
            write(&rom, b"mmbs");
            let games = vec![("gba".to_string(), rom.clone())];
            let asked = std::cell::RefCell::new(Vec::new());
            let fetch = |dat: &str| {
                asked.borrow_mut().push(dat.to_string());
                Some(GBA_DAT.to_string())
            };
            let run = run_until(&d, &games, &fetch, true, NEVER_STOP);
            assert_eq!(run.names.get(&rom).map(String::as_str), Some("Mega Man & Bass (USA)"));
            assert_eq!((run.hashed, run.lists_missing, run.stopped), (1, false, false));
            assert_eq!(*asked.borrow(), vec!["Nintendo - Game Boy Advance".to_string()]);
            // Later: from the card alone, no file read, nothing fetched.
            assert_eq!(known(&d, &games), run.names);
            let again = run_until(&d, &games, &|_| panic!("the list is on the SD card"), true, NEVER_STOP);
            assert_eq!((again.hashed, again.names), (0, run.names));
        }

        /// The game that was just started is named while it runs, alone (`App::settle_started_name`): the other games' lines of
        /// the cache stay (`prune: false`), and the name is on the card for the shelf's next read (`known`).
        #[test]
        fn one_game_is_named_alone_and_the_others_keep_their_cache_lines() {
            let d = dir("settle");
            let (other, started) = (d.join("roms/gba/other.gba"), d.join("roms/gba/0902 - MM&B (U)(Venom).gba"));
            write(&other, b"abc");
            write(&started, b"mmbs");
            let games = vec![("gba".to_string(), other.clone()), ("gba".to_string(), started.clone())];
            assert!(run_until(&d, &games[..1], &|_| Some(GBA_DAT.into()), true, NEVER_STOP).names.contains_key(&other));
            let one = vec![games[1].clone()];
            assert!(known(&d, &one).is_empty(), "not named yet: the shelf shows the file's name");
            let run = run_until(&d, &one, &|_| Some(GBA_DAT.into()), false, NEVER_STOP);
            assert_eq!(run.names.get(&started).map(String::as_str), Some("Mega Man & Bass (USA)"));
            assert_eq!(known(&d, &one).get(&started).map(String::as_str), Some("Mega Man & Bass (USA)"));
            assert_eq!(known(&d, &games).len(), 2, "the first game's line is still in the cache");
        }

        #[test]
        fn a_changed_file_is_read_again_and_an_unchanged_one_is_not() {
            let d = dir("cache");
            let rom = d.join("roms/gba/game.gba");
            write(&rom, b"abc");
            let games = vec![("gba".to_string(), rom.clone())];
            let fetch = |_: &str| Some(GBA_DAT.to_string());
            assert_eq!(run_until(&d, &games, &fetch, true, NEVER_STOP).names[&rom], "Advance Wars (USA)");
            assert_eq!(run_until(&d, &games, &fetch, true, NEVER_STOP).hashed, 0, "same size and time: cached");
            // Another game copied over it (another size): read again, named anew.
            std::thread::sleep(Duration::from_millis(20));
            write(&rom, b"mmbs");
            let run = run_until(&d, &games, &fetch, true, NEVER_STOP);
            assert_eq!((run.hashed, run.names[&rom].as_str()), (1, "Mega Man & Bass (USA)"));
            // A game that left the library leaves the cache too.
            run_until(&d, &[], &fetch, true, NEVER_STOP);
            assert!(Cache::load(&d).is_empty());
        }
    }
}
