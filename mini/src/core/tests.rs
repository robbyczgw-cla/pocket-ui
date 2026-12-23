//! The built-in player end to end on the host: a real libretro core (`testdata/mock_core.c`, built here with the
//! host's C compiler), real files on a card folder, and a framebuffer over a plain file, read back as the panel shows
//! it. The core keeps its state in globals, so the tests that load it take turns (`LOCK`).

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use super::host::{self, Refusal};
use super::menu::View;
use super::play::{self, Pad, PadOut, Player, Request, Resampler};
use super::saves;
use super::video::{self, Fit, PictureLook};
use crate::fb::Framebuffer;
use crate::input::{Event, Key};
use crate::savecare::{Battery, SavePrompt};

static LOCK: Mutex<()> = Mutex::new(());

/// The mock core, built once per test run.
fn mock() -> PathBuf {
    static SO: OnceLock<PathBuf> = OnceLock::new();
    SO.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("mini-core-mock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("mock_core.c");
        std::fs::write(&src, include_str!("testdata/mock_core.c")).unwrap();
        let so = dir.join("mock_libretro.so");
        let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
        let st = std::process::Command::new(cc).args(["-shared", "-fPIC", "-O1", "-o"]).arg(&so).arg(&src).status().expect("a C compiler (cc)");
        assert!(st.success(), "building the mock core");
        so
    })
    .clone()
}

/// A card: the game (`first` bytes) in Roms/TEST, the profile folder, our data folder.
struct Card {
    sd: PathBuf,
    data: PathBuf,
    rom: PathBuf,
}

impl Card {
    fn new(name: &str, game: &[u8]) -> Card {
        let sd = std::env::temp_dir().join(format!("mini-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&sd);
        std::fs::create_dir_all(sd.join("Roms/TEST")).unwrap();
        std::fs::create_dir_all(sd.join("Saves/CurrentProfile")).unwrap();
        let data = sd.join(".pocket-mini");
        std::fs::create_dir_all(&data).unwrap();
        let rom = sd.join("Roms/TEST/Game One.bin");
        std::fs::write(&rom, game).unwrap();
        Card { sd, data, rom }
    }

    fn req(&self) -> Request {
        Request { core: mock(), rom: self.rom.clone(), title: "Game One".into(), system: "test".into(), ..Default::default() }
    }

    fn player(&self, w: u32, h: u32) -> Player {
        let s = play::open(&self.req(), &self.sd, &self.data).unwrap_or_else(|e| panic!("{e}"));
        let fb = Framebuffer::file(&self.sd.join("fb"), if w == 750 { 752 } else { w }, h, 3, false).unwrap();
        Player::new(s, fb, w as usize, h as usize, Default::default(), "Game One", &self.data)
    }

    fn srm(&self) -> PathBuf {
        super::resolver::Resolver::new(&self.sd, &self.data).unwrap().resolve(&self.rom, "Mock Core").unwrap().srm()
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.sd);
    }
}

const A: u16 = 1 << host::pad::A;
const B: u16 = 1 << host::pad::B;

/// The mock core's colour of pixel (x, y) at `counter`, as it comes out of `format` (its bits widened again).
fn expected(x: usize, y: usize, counter: u32, format: char) -> u32 {
    let (r, g, b) = (((x as u32) * 8 + counter) & 0xff, ((y as u32) * 8) & 0xff, (((x ^ y) as u32) * 4) & 0xff);
    let widen = |v: u32, bits: u32| {
        let q = v >> (8 - bits);
        (q << (8 - bits)) | (q >> (2 * bits - 8))
    };
    match format {
        'X' => r << 16 | g << 8 | b,
        'R' => widen(r, 5) << 16 | widen(g, 6) << 8 | widen(b, 5),
        _ => widen(r, 5) << 16 | widen(g, 5) << 8 | widen(b, 5),
    }
}

fn counter(p: &mut Player) -> u32 {
    let st = p.s.core.serialize().unwrap();
    u32::from_le_bytes(st[..4].try_into().unwrap())
}

/// Every pixel the panel shows: inside the game's place the core's pixel nearest to it, outside black; and the place
/// itself in the game's shape for Aspect, whole multiples for Integer, everything for Full.
#[test]
fn the_picture_is_pixel_exact_in_aspect_integer_and_full_on_both_screens() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (format, sw, sh) in [('R', 160usize, 144usize), ('X', 320, 240), ('F', 256, 224)] {
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            let card = Card::new(&format!("scale-{format}-{w}"), &[format as u8, 3]);
            let mut p = card.player(w, h);
            for fit in Fit::ALL {
                p.prefs.fit = fit;
                p.frame(0);
                let c = counter(&mut p);
                let shown = p.fb.shown_picture();
                let sw_fb = p.fb.size().0 as usize;
                let (x0, y0, rw, rh) = video::place(fit, sw, sh, sw as f32 / sh as f32, false, w as usize, h as usize);
                match fit {
                    Fit::Full => assert_eq!((x0, y0, rw, rh), (0, 0, w as usize, h as usize)),
                    Fit::Integer => {
                        let n = rw / sw;
                        assert!(n >= 1 && rw == sw * n && rh == sh * n, "{format} {w}: {rw}x{rh}");
                        assert!((w as usize) < sw * (n + 1) || (h as usize) < sh * (n + 1), "the largest whole multiple");
                    }
                    Fit::Aspect => {
                        let want = sw as f64 / sh as f64;
                        assert!(((rw as f64 / rh as f64) - want).abs() < 0.01, "{format} {w}: {rw}x{rh}");
                        assert!(rw == w as usize || rh == h as usize, "as large as fits");
                    }
                }
                let mut bad = Vec::new();
                for y in 0..h as usize {
                    for x in 0..sw_fb {
                        let inside = x >= x0 && x < x0 + rw && y >= y0 && y < y0 + rh && x < w as usize;
                        let want = if inside { expected((x - x0) * sw / rw, (y - y0) * sh / rh, c, format) } else { 0 };
                        let got = shown[y * sw_fb + x];
                        if got != want && bad.len() < 5 {
                            bad.push(format!("({x},{y}) {got:06x} != {want:06x}"));
                        }
                    }
                }
                assert!(bad.is_empty(), "{format} {fit:?} {w}x{h}: {bad:?}");
                if fit == Fit::Integer {
                    // Whole multiples: every source pixel the same square of screen pixels.
                    let n = rw / sw;
                    for (sx, sy) in [(0, 0), (sw - 1, sh - 1), (sw / 2, sh / 3)] {
                        for (i, j) in [(0, 0), (n - 1, n - 1)] {
                            assert_eq!(shown[(y0 + sy * n + j) * sw_fb + x0 + sx * n + i], expected(sx, sy, c, format));
                        }
                    }
                }
            }
        }
    }
}

/// Pause, save into slot 1 (its picture on the card), play on, load slot 1: the core is exactly where it was.
#[test]
fn a_state_saved_in_slot_1_comes_back_exactly_after_the_game_moved_on() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("slots", b"R\x00");
    let mut p = card.player(750, 560);
    for _ in 0..5 {
        p.frame(A);
    }
    assert_eq!(counter(&mut p), 5);
    let before = p.s.core.serialize().unwrap();
    p.open_pause();
    assert!(p.pause.is_some());
    assert_eq!(p.pause_key(Key::Down), None);
    p.pause_key(Key::A);
    assert_eq!(p.pause.as_ref().unwrap().view, View::Slots { save: true, at: 0 });
    p.pause_key(Key::A);
    let slot = p.s.paths.slot(1);
    assert_eq!(std::fs::read(&slot).unwrap(), before);
    let thumb = saves::read_thumb(&p.s.paths.thumb(1)).expect("the slot's picture");
    assert_eq!((thumb.w, thumb.h), (160, 144));
    assert_eq!(thumb.px[10 * 160 + 20], expected(20, 10, 5, 'R'));
    assert!(p.pause.as_ref().unwrap().slots[0].when.is_some());
    // Back to the game, which moves on.
    p.pause_key(Key::B);
    p.pause_key(Key::B);
    assert!(p.pause.is_none());
    for _ in 0..3 {
        p.frame(B);
    }
    assert_eq!(counter(&mut p), 5 + 48);
    // Load slot 1: the newest, chosen at once.
    p.open_pause();
    p.pause_key(Key::Down);
    p.pause_key(Key::Down);
    p.pause_key(Key::A);
    assert_eq!(p.pause.as_ref().unwrap().view, View::Slots { save: false, at: 0 });
    p.pause_key(Key::A);
    assert!(p.pause.is_none(), "a loaded state goes straight back to the game");
    assert_eq!(p.s.core.serialize().unwrap(), before);
    // And the picture follows the loaded state.
    p.frame(0);
    let shown = p.fb.shown_picture();
    let (x0, y0, rw, rh) = video::place(p.prefs.fit, 160, 144, 160.0 / 144.0, false, 750, 560);
    let (x, y) = (x0 + rw / 2, y0 + rh / 2);
    assert_eq!(shown[y * 752 + x], expected((x - x0) * 160 / rw, (y - y0) * 144 / rh, 5, 'R'));
}

/// The battery save goes to RetroArch's place when the game ends (whole, no temporary file left) and comes back
/// into the core at the next start, with the resume point.
#[test]
fn the_battery_save_is_written_whole_at_the_end_and_read_back_at_the_next_start() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("srm", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..7 {
        p.frame(A);
    }
    p.finish();
    let srm = std::fs::read(card.srm()).expect("the battery save");
    assert_eq!(&srm[..4], &7u32.to_le_bytes());
    assert_eq!(srm.len(), 64);
    assert!(card.srm().with_extension("rtc").is_file());
    let left: Vec<String> = std::fs::read_dir(card.srm().parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| !n.contains(".tmp")), "no temporary file left: {left:?}");
    assert!(!card.sd.join("Saves/CurrentProfile/states/Mock Core/Game One.state.auto").exists(), "RetroArch's resume point is never written");
    // The next start: the save in the core's memory, and the game where it was left.
    let mut p = card.player(640, 480);
    assert!(p.s.resumed);
    assert_eq!(&p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[..4], &7u32.to_le_bytes());
    assert_eq!(counter(&mut p), 7);
    p.frame(A);
    p.finish();
    assert_eq!(&std::fs::read(card.srm()).unwrap()[..4], &8u32.to_le_bytes());
    // The save that was replaced is kept once beside it.
    assert_eq!(&std::fs::read(saves::with_suffix(&card.srm(), ".bak")).unwrap()[..4], &7u32.to_le_bytes());
}

/// A start from the resume point that never came back (the core fell over on it): the next start leaves it alone
/// and the game starts from its battery save; a start that came back says so in its mark.
#[test]
fn a_resume_point_the_core_fell_over_on_is_not_loaded_again() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("resume-crash", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..6 {
        p.frame(A);
    }
    p.finish();
    let mark = play::running_mark(&card.data);
    assert!(!mark.exists(), "a game that ended cleared its mark");
    // A start from it that never came back leaves the mark behind, in its resume phase.
    let p = card.player(640, 480);
    assert!(p.s.resumed);
    assert!(std::fs::read_to_string(&mark).unwrap().starts_with("resume\n"));
    drop(p);
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed, "fell over last time: not again");
    assert_eq!(counter(&mut p), 0);
    assert!(std::fs::read_to_string(&mark).unwrap().starts_with("play\n"));
    // The same failed generation stays blocked even after another launch.
    drop(p);
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed, "the failed generation is never retried");
    p.settled();
    assert!(std::fs::read_to_string(&mark).unwrap().starts_with("play\n"));
    p.finish();
    assert!(!mark.exists());
}

/// Settings > Games > Built-in player: on for a new install, off for a settings file from before it, kept as chosen.
#[test]
fn the_built_in_player_is_on_for_a_new_install_under_games_and_kept_as_chosen() {
    use crate::settings::{rows, Has, Row, Section, Settings};
    let d = std::env::temp_dir().join(format!("mini-core-setting-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // A settings file from before the player: off.
    std::fs::write(d.join("settings.json"), r#"{"sounds":false,"colours":"Olive"}"#).unwrap();
    let mut s = Settings::load(&d);
    assert!(!s.builtin_player && Settings::default().builtin_player);
    for has in [Has::default(), Has { onion: true, wifi: true, ..Has::default() }] {
        assert!(rows(has).contains(&Row::BuiltinPlayer));
    }
    assert_eq!(Row::BuiltinPlayer.section(), Section::Games);
    s.builtin_player = true;
    s.save();
    assert!(Settings::load(&d).builtin_player);
    std::fs::remove_dir_all(&d).unwrap();
}

/// Player defaults in `player.json` (`fit`, `look`, `rewind`, `auto_resume`) are respected directly by `core::play`:
/// - `fit` and `look` apply immediately on game start (with `LcdGba` mapped cleanly for GBA vs non-GBA);
/// - `rewind = false` allocates 0 rewind RAM, captures 0 snapshots and disables `rewind_step`;
/// - `auto_resume = false` skips loading existing resume points and does not write new ones on `finish`.
#[test]
fn player_defaults_apply_fit_look_micro_rewind_and_auto_resume_in_core_play() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("player-defaults", b"F\x00");

    // 1. First session with defaults enabled: run frames so rewind captures and finish saves auto-resume.
    {
        let mut p = card.player(640, 480);
        assert!(p.prefs.rewind && p.prefs.auto_resume);
        assert!(p.rewind.enabled() && p.rewind_ram_bytes() > 0);
        for _ in 0..15 {
            p.frame(A);
        }
        assert!(p.rewind.depth() > 0, "rewind captures snapshots when enabled");
        p.finish();
        assert!(play::auto_resume_store(&card.data).peek_meta().is_some(), "auto-resume saved when enabled");
    }

    // 2. Change player defaults in player.json: Integer + Scanlines, Micro-Rewind Off, Auto-resume Off.
    let mut prefs = super::Prefs::load(&card.data);
    prefs.fit = Fit::Integer;
    prefs.look = PictureLook::Scanlines;
    prefs.rewind = false;
    prefs.auto_resume = false;
    prefs.save(&card.data);

    // Clear auto-resume after checking that opening with auto_resume=false ignores the existing resume point.
    {
        let mut p = card.player(640, 480);
        assert_eq!(p.prefs.fit, Fit::Integer);
        assert_eq!(p.prefs.look, PictureLook::Scanlines);
        assert!(!p.s.resumed, "auto_resume=false must skip loading existing resume point");
        assert!(!p.rewind.enabled(), "rewind=false must keep rewind disabled");
        assert_eq!(p.rewind_ram_bytes(), 0, "rewind=false must allocate 0 rewind bytes");
        for _ in 0..20 {
            p.frame(A);
        }
        assert_eq!(p.rewind.depth(), 0, "rewind=false must capture 0 snapshots");
        assert!(!p.rewind_step(), "rewind=false must refuse rewind_step");
        let mut pad = Pad::default();
        pad.feed(Event { key: Key::Menu, value: 1 });
        assert_eq!(pad.feed(Event { key: Key::L2, value: 1 }), PadOut::Rewind);
        assert!(!p.begin_rewind(&mut pad));
        assert!(!pad.rewinding());
        let before = counter(&mut p);
        p.frame(A);
        assert_eq!(counter(&mut p), before + 1);
        // Clear previous resume point, then verify finish() with auto_resume=false does not create a new one.
        let _ = play::auto_resume_store(&card.data).clear();
        p.finish();
        assert!(
            play::auto_resume_store(&card.data).peek_meta().is_none(),
            "auto_resume=false must not write a resume point on finish"
        );
    }
}

/// A resume point older than the battery save (a save made since, elsewhere) is not loaded: the game starts from
/// its save, never behind it.
#[test]
fn a_resume_point_older_than_the_battery_save_is_left_alone() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("stale-auto", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..4 {
        p.frame(A);
    }
    p.finish();
    // A newer battery save (RetroArch, RomM): its time after the resume point's.
    let mut s = std::fs::read(card.srm()).unwrap();
    s[..4].copy_from_slice(&40u32.to_le_bytes());
    std::fs::write(card.srm(), &s).unwrap();
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(card.srm()).unwrap().set_modified(later).unwrap();
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed);
    assert_eq!(&p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[..4], &40u32.to_le_bytes());
    assert_eq!(counter(&mut p), 0);
}

/// What the player cannot play goes to the system's launcher, before anything is shown.
#[test]
fn a_missing_core_or_one_that_needs_opengl_goes_to_the_system_s_launcher() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("refuse", b"R");
    let missing = Request { core: card.sd.join("RetroArch/.retroarch/cores/none_libretro.so"), ..card.req() };
    assert!(matches!(play::open(&missing, &card.sd, &card.data), Err(Refusal::Missing(_))));
    std::fs::write(&card.rom, b"H").unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::HwRender)));
    // Even a core that would play on after the refusal: OpenGL asked is the system's.
    std::fs::write(&card.rom, b"h").unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::HwRender)));
    // Not a library at all.
    let junk = card.sd.join("junk_libretro.so");
    std::fs::write(&junk, b"not an ELF").unwrap();
    assert!(matches!(play::open(&Request { core: junk, ..card.req() }, &card.sd, &card.data), Err(Refusal::NotLoadable(_))));
    // Nothing was written for the refused games.
    assert!(!card.srm().exists());
}

/// The system's launcher as the shelf would start the game with the player off: Allium's RetroArch start, or
/// OnionOS's launch line.
#[test]
fn the_fallback_is_the_system_s_own_start() {
    let _l = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("plan-allium", b"R");
    std::fs::create_dir_all(card.sd.join(".allium/config")).unwrap();
    std::fs::write(card.sd.join(".allium/config/consoles.toml"), "[[consoles]]\nname = \"Test\"\ncores = [\"mock\"]\npatterns = [\"TEST\"]\n").unwrap();
    std::fs::write(card.sd.join(".allium/config/cores.toml"), "[cores.mock]\nretroarch = \"mock\"\n").unwrap();
    std::env::set_var("ALLIUM_DATABASE", card.sd.join("none.db"));
    let plan = play::plan(&card.req(), &card.sd, crate::os::Os::Allium, crate::config::Handover::Auto);
    std::env::remove_var("ALLIUM_DATABASE");
    match plan {
        play::Plan::Allium(info, _) => {
            assert!(info.command.ends_with(".allium/cores/retroarch/launch.sh"), "{}", info.command);
            assert_eq!(info.args, vec!["mock".to_string(), card.rom.display().to_string()]);
        }
        other => panic!("{other:?}"),
    }
    // The core the shelf looks for: Allium's RetroArch name, in RetroArch's cores folder.
    let cores = card.sd.join("RetroArch/.retroarch/cores");
    std::fs::create_dir_all(&cores).unwrap();
    assert!(super::core_for(crate::os::Os::Allium, &card.sd, &card.rom, None).unwrap_err().contains("mock_libretro.so"));
    std::fs::copy(mock(), cores.join("mock_libretro.so")).unwrap();
    assert_eq!(super::core_for(crate::os::Os::Allium, &card.sd, &card.rom, None).unwrap(), cores.join("mock_libretro.so"));

    let card = Card::new("plan-onion", b"R");
    let emu = card.sd.join("Emu/TEST");
    std::fs::create_dir_all(&emu).unwrap();
    std::fs::write(emu.join("config.json"), "{\"launch\":\"launch.sh\",\"rompath\":\"../../Roms/TEST\",\"extlist\":\"bin\"}").unwrap();
    std::fs::write(emu.join("launch.sh"), "#!/bin/sh\ncd $RA_DIR\nHOME=$RA_DIR/ $RA_DIR/retroarch -v -L $RA_DIR/.retroarch/cores/mock_libretro.so \"$1\"\n").unwrap();
    match play::plan(&card.req(), &card.sd, crate::os::Os::Onion, crate::config::Handover::Auto) {
        play::Plan::Onion(line) => assert!(line.contains("/Emu/TEST/launch.sh") && line.contains("Game One.bin"), "{line}"),
        other => panic!("{other:?}"),
    }
    let cores = card.sd.join("RetroArch/.retroarch/cores");
    std::fs::create_dir_all(&cores).unwrap();
    std::fs::copy(mock(), cores.join("mock_libretro.so")).unwrap();
    assert_eq!(super::core_for(crate::os::Os::Onion, &card.sd, &card.rom, None).unwrap(), cores.join("mock_libretro.so"));
    // A standalone emulator's script: no RetroArch core, the system's start.
    std::fs::write(emu.join("launch.sh"), "#!/bin/sh\n./drastic \"$1\"\n").unwrap();
    assert!(super::core_for(crate::os::Os::Onion, &card.sd, &card.rom, None).unwrap_err().contains("no RetroArch core"));
}

fn crc32(b: &[u8]) -> u32 {
    let mut c = !0u32;
    for &x in b {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// A zip with one stored file.
fn zip_with(name: &str, data: &[u8]) -> Vec<u8> {
    let crc = crc32(data);
    let mut z = Vec::new();
    let le16 = |v: u16| v.to_le_bytes();
    let le32 = |v: u32| v.to_le_bytes();
    z.extend_from_slice(b"PK\x03\x04");
    z.extend_from_slice(&le16(20));
    z.extend_from_slice(&le16(0));
    z.extend_from_slice(&le16(0));
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&le32(crc));
    z.extend_from_slice(&le32(data.len() as u32));
    z.extend_from_slice(&le32(data.len() as u32));
    z.extend_from_slice(&le16(name.len() as u16));
    z.extend_from_slice(&le16(0));
    z.extend_from_slice(name.as_bytes());
    z.extend_from_slice(data);
    let cd = z.len();
    z.extend_from_slice(b"PK\x01\x02");
    z.extend_from_slice(&le16(20));
    z.extend_from_slice(&le16(20));
    z.extend_from_slice(&le16(0));
    z.extend_from_slice(&le16(0));
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&le32(crc));
    z.extend_from_slice(&le32(data.len() as u32));
    z.extend_from_slice(&le32(data.len() as u32));
    z.extend_from_slice(&le16(name.len() as u16));
    z.extend_from_slice(&[0; 8]);
    z.extend_from_slice(&le32(0));
    z.extend_from_slice(&le32(0));
    z.extend_from_slice(name.as_bytes());
    let cd_len = z.len() - cd;
    z.extend_from_slice(b"PK\x05\x06");
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&le16(1));
    z.extend_from_slice(&le16(1));
    z.extend_from_slice(&le32(cd_len as u32));
    z.extend_from_slice(&le32(cd as u32));
    z.extend_from_slice(&le16(0));
    z
}

/// A game in a zip: read from memory for a core that takes a buffer, unpacked onto the card (and removed after) for
/// one that reads files itself; its saves are named after the zip, as RetroArch names them.
#[test]
fn a_zipped_game_plays_from_memory_or_unpacked_and_saves_under_the_zip_s_name() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("zip", b"");
    let zip = card.sd.join("Roms/TEST/Zipped Game.zip");
    std::fs::write(&zip, zip_with("Zipped Game.bin", b"X\x09")).unwrap();
    let req = Request {
        rom: zip.clone(),
        ..card.req()
    };
    for fullpath in [false, true] {
        if fullpath {
            std::env::set_var("MOCK_FULLPATH", "1");
        }
        let s = play::open(&req, &card.sd, &card.data);
        std::env::remove_var("MOCK_FULLPATH");
        let mut s = s.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.av.geometry.base_width, 320, "the game inside was read (X: 320 wide)");
        let st = s.core.serialize().unwrap();
        assert_eq!(st[0], 9);
        assert!(s.paths.srm().starts_with(&card.data) && s.paths.srm().ends_with("Zipped Game.srm"));
        let unpacked = s.core.temp_rom.as_ref().map(|t| (t.dir.clone(), t.file.clone()));
        assert_eq!(unpacked.is_some(), fullpath);
        if let Some((dir, file)) = &unpacked {
            assert!(file.is_file() && file.file_name().unwrap() == "Zipped Game.bin");
            assert_eq!(dir.parent().unwrap(), card.data.join("play-tmp"), "a session folder of its own");
        }
        s.close();
        if let Some((dir, file)) = unpacked {
            assert!(!file.exists() && !dir.exists(), "the unpacked game and its folder are removed at the end");
        }
    }
}

/// The core options chosen in RetroArch on the card are the ones the core gets; else each option's first value.
#[test]
fn core_options_come_from_retroarch_s_opt_files() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("opts", b"R");
    let mut s = play::open(&card.req(), &card.sd, &card.data).unwrap();
    assert_eq!(s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[8], b's');
    s.close();
    let dir = card.sd.join("RetroArch/.retroarch/config/Mock Core");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Mock Core.opt"), "mock_speed = \"fast\"\nother = \"x\"\n").unwrap();
    let mut s = play::open(&card.req(), &card.sd, &card.data).unwrap();
    assert_eq!(s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[8], b'f');
    s.close();
    // A value the core does not offer is not passed on.
    std::fs::write(dir.join("Game One.opt"), "mock_speed = \"warp\"\n").unwrap();
    let mut s = play::open(&card.req(), &card.sd, &card.data).unwrap();
    assert_eq!(s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[8], b's');
    s.close();
}

/// The core's stereo sound arrives left, right, left, right; resampled to the device's rate it keeps its levels and
/// comes to the right number of samples.
#[test]
fn the_sound_is_stereo_and_resampled_to_the_device_rate() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("sound", b"R");
    let mut p = card.player(640, 480);
    p.frame(0);
    let pcm = host::with(|s| s.audio.clone());
    assert_eq!(pcm.len(), 1600);
    assert!(pcm.chunks(2).all(|c| c == [1000, -1000]));
    let mut rs = Resampler::default();
    let mut total = 0;
    for _ in 0..60 {
        rs.run(&pcm, 48_000.0 / 44_100.0);
        total += rs.out.len() / 2;
        assert!(rs.out.chunks(2).skip(1).all(|c| c == [1000, -1000]));
    }
    // A second of 48 kHz in, 44.1 kHz out (give or take one frame).
    assert!((total as i64 - 44_100).abs() <= 1, "{total}");
}

#[test]
fn menu_alone_pauses_menu_with_r2_fast_forwards_and_menu_combos_reach_no_game() {
    let ev = |key, value| Event { key, value };
    let mut p = Pad::default();
    assert_eq!(p.feed(ev(Key::A, 1)), PadOut::None);
    assert_eq!(p.bits(), A);
    assert_eq!(p.feed(ev(Key::A, 0)), PadOut::None);
    assert_eq!(p.feed(ev(Key::Menu, 1)), PadOut::None);
    assert_eq!(p.feed(ev(Key::Menu, 0)), PadOut::Pause);
    // MENU + R2: fast forward, and no pause when MENU is let go.
    p.feed(ev(Key::Menu, 1));
    assert_eq!(p.feed(ev(Key::R2, 1)), PadOut::FastForward);
    assert_eq!(p.bits(), 0);
    p.feed(ev(Key::R2, 0));
    assert_eq!(p.feed(ev(Key::Menu, 0)), PadOut::None);
    // MENU + Up (the system's brightness): the game sees nothing, nothing opens.
    p.feed(ev(Key::Menu, 1));
    p.feed(ev(Key::Up, 1));
    assert_eq!(p.bits(), 0);
    p.feed(ev(Key::Up, 0));
    assert_eq!(p.feed(ev(Key::Menu, 0)), PadOut::None);
    assert_eq!(p.bits(), 0);
    // POWER is the system's.
    assert_eq!(p.feed(ev(Key::Power, 1)), PadOut::None);
    assert_eq!(p.bits(), 0);
    // A button already held when MENU goes down: let go for the game while MENU is held (MENU + Up is brightness,
    // the character must not walk on), back once MENU is up and it is still held.
    p.feed(ev(Key::Right, 1));
    assert_eq!(p.bits(), 1 << host::pad::RIGHT);
    p.feed(ev(Key::Menu, 1));
    assert_eq!(p.bits(), 0);
    p.feed(ev(Key::Up, 1));
    assert_eq!(p.bits(), 0);
    p.feed(ev(Key::Up, 0));
    p.feed(ev(Key::Menu, 0));
    assert_eq!(p.bits(), 1 << host::pad::RIGHT);
}

/// Fast forward runs two or three frames of the game per frame shown.
#[test]
fn fast_forward_runs_two_or_three_frames_per_picture() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("ff", b"R\x00");
    let mut p = card.player(640, 480);
    for speed in [1u8, 2, 3] {
        p.speed = speed;
        let c = counter(&mut p);
        p.frame(A);
        assert_eq!(counter(&mut p), c + speed as u32);
    }
}

#[test]
fn the_shelf_hands_the_player_its_game_whole() {
    let r = Request { core: "/c/gpsp_libretro.so".into(), rom: "/r/Golden Sun (USA, Europe).gba".into(), title: "Golden Sun".into(), system: "gba".into(), cover: Some("/i/gs.png".into()), sd: None };
    let mut args = vec!["pocket-mini".to_string()];
    args.extend(r.args());
    assert_eq!(args[1], super::PLAY_ARG);
    assert_eq!(Request::parse(&args), Some(r));
    assert_eq!(super::core_in_script("x -L $RA_DIR/.retroarch/cores/snes9x2005_plus_libretro.so \"$1\""), Some("snes9x2005_plus".into()));
    assert_eq!(super::core_in_script("./drastic \"$1\""), None);
    // No title: the file's name stands in.
    let bare = ["pocket-mini", "--play", "--core", "/c/x_libretro.so", "--rom", "/r/Some Game (USA).gb", "--title", ""].map(String::from);
    assert_eq!(Request::parse(&bare).unwrap().title, "Some Game (USA)");
}

/// Nothing to show is never a blank: an empty slot says Empty, a state without its picture says so, in every
/// colours choice (the words' ink is found inside each slot's box).
#[test]
fn empty_slots_and_a_state_without_a_picture_say_so() {
    use super::menu::{paint, Look, Pause};
    use super::saves::Slot;
    use crate::settings::{Colours, Settings};
    for colours in Colours::ALL {
        let mut set = Settings::default();
        set.colours = colours;
        let mut look = Look::new(750, 560, set);
        let p = colours.palette();
        let slots = vec![
            Slot {
                checksum: None,
                protected: false,
                n: 1,
                when: None,
                thumb: None,
            },
            Slot {
                checksum: None,
                protected: false,
                n: 2,
                when: Some(std::time::SystemTime::now()),
                thumb: None,
            },
            Slot {
                checksum: None,
                protected: false,
                n: 3,
                when: None,
                thumb: None,
            },
            Slot {
                checksum: None,
                protected: false,
                n: 4,
                when: None,
                thumb: None,
            },
        ];
        let mut pause = Pause::new(slots);
        pause.view = View::Slots { save: false, at: 3 };
        let mut px = vec![p.void; 750 * 560];
        let mut c = pocket_ui::gfx::Canvas::new(&mut px, 750, 560);
        paint(&mut look, &mut c, &pause, "Game", Fit::Aspect, PictureLook::Clean, crate::core_video::PtStrength::Authentic, video::LookScope::Standard, 1, 0, &super::menu::Status::default());
        // The four boxes: the left and right halves of the card, two rows; each holds letters in the quiet ink.
        for (i, (x0, x1, y0, y1)) in [(70, 360, 80, 200), (390, 680, 80, 200), (70, 360, 290, 400)].into_iter().enumerate() {
            let quiet = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| px[y * 750 + x] == p.quiet).count();
            assert!(quiet > 20, "{}: slot {} shows nothing ({quiet} pixels of its words)", colours.name(), i + 1);
        }
    }
}

/// Changing Look (Clean -> Sharp -> LCD -> Scanlines, and LCD + GBA on GBA) in the pause menu updates real
/// framebuffer pixels immediately and persists per system in `player.json`.
#[test]
fn changing_look_in_pause_menu_changes_real_framebuffer_pixels_and_persists() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("looks-e2e", b"R\x04");
    let mut p = card.player(750, 560);
    p.prefs.fit = Fit::Aspect;
    p.prefs.look = PictureLook::Clean;
    p.frame(A);
    let clean_fb = p.fb.shown_picture();

    let (x0, y0, rw, rh) = video::place(Fit::Aspect, 160, 144, 160.0 / 144.0, false, 750, 560);
    let sw_fb = p.fb.size().0 as usize;
    let game_pixels = |fb: &[u32]| -> Vec<u32> {
        let mut out = Vec::with_capacity(rw * rh);
        for y in y0..y0 + rh {
            out.extend_from_slice(&fb[y * sw_fb + x0..y * sw_fb + x0 + rw]);
        }
        out
    };
    let clean_game = game_pixels(&clean_fb);

    // Open pause menu and move to Look (row 4: Continue=0, Save=1, Load=2, Picture=3, Look=4).
    p.open_pause();
    for _ in 0..4 {
        p.pause_key(Key::Down);
    }
    // Clean -> Sharp -> LCD
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.look, PictureLook::Sharp);
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.look, PictureLook::Lcd);
    p.resume();
    let lcd_fb = p.fb.shown_picture();
    assert_eq!(lcd_fb[500 * sw_fb + 10], 0, "pillarbox border must stay pure black after Look change");
    let lcd_game = game_pixels(&lcd_fb);
    assert_ne!(lcd_game, clean_game, "LCD look must visibly modify game pixels inside the picture rect");

    // Re-open pause menu and switch LCD -> Scanlines.
    p.open_pause();
    for _ in 0..4 {
        p.pause_key(Key::Down);
    }
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.look, PictureLook::Scanlines);
    p.resume();
    let scan_fb = p.fb.shown_picture();
    assert_eq!(scan_fb[500 * sw_fb + 10], 0, "pillarbox border must stay pure black after Scanlines change");
    let scan_game = game_pixels(&scan_fb);
    assert_ne!(scan_game, clean_game, "Scanlines look must visibly modify game pixels inside the picture rect");
    assert_ne!(scan_game, lcd_game, "Scanlines and LCD looks must produce distinct game pixels");

    // Persistence: a fresh Player session for the same system loads Scanlines automatically.
    drop(p);
    let p2 = card.player(750, 560);
    assert_eq!(p2.prefs.look, PictureLook::Scanlines);
    drop(p2);

    // GBA offers LCD + GBA right after LCD, altering colours via the warm GBA LCD LUT.
    let gba_req = Request { system: "gba".into(), ..card.req() };
    let s = play::open(&gba_req, &card.sd, &card.data).unwrap();
    let fb = Framebuffer::file(&card.sd.join("fb-gba"), 752, 560, 3, false).unwrap();
    let mut pg = Player::new(s, fb, 750, 560, Default::default(), "Game One", &card.data);
    pg.frame(A);
    pg.open_pause();
    for _ in 0..4 {
        pg.pause_key(Key::Down);
    }
    assert_eq!(pg.prefs.look, PictureLook::Clean);
    for _ in 0..2 {
        pg.pause_key(Key::Right);
    }
    pg.resume();
    let gba_lcd_plain = pg.fb.shown_picture();
    pg.open_pause();
    for _ in 0..4 {
        pg.pause_key(Key::Down);
    }
    pg.pause_key(Key::Right);
    assert_eq!(pg.prefs.look, PictureLook::LcdGba);
    pg.resume();
    let gba_lcd_warm = pg.fb.shown_picture();
    assert_ne!(gba_lcd_warm, gba_lcd_plain, "LCD + GBA must apply the warm GBA colour LUT to output pixels");
}

/// core_registry resolves the Cortex-A7 core, delivers curated 60 FPS core options via GET_VARIABLE to the mock core,
/// honours RetroArch `.opt` overrides on top, and enforces mandatory BIOS checks (FDS, PCE-CD).
#[test]
fn core_registry_delivers_curated_options_and_enforces_mandatory_bios_e2e() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("reg-opts-e2e", b"R\x01");
    let cores = card.sd.join(".allium/cores");
    std::fs::create_dir_all(&cores).unwrap();
    let gpsp_so = cores.join("gpsp_libretro.so");
    std::fs::copy(mock(), &gpsp_so).unwrap();

    // 1. core_for_system uses core_registry to resolve gpsp_libretro.so for GBA.
    let found = super::core_for_system(crate::os::Os::Allium, &card.sd, "gba", &card.rom, None).unwrap();
    assert_eq!(found, gpsp_so);

    // 2. Curated Cortex-A7 option ("gpsp_drc" = "enabled") reaches the mock core via RETRO_ENVIRONMENT_GET_VARIABLE.
    let req = Request { core: found.clone(), system: "gba".into(), ..card.req() };
    let mut s = play::open(&req, &card.sd, &card.data).unwrap();
    assert_eq!(s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[9], b'e', "gpsp_drc=enabled must come from core_registry defaults");
    s.close();

    // 3. A RetroArch `.opt` override still takes precedence over curated defaults.
    let cfg_dir = card.sd.join("RetroArch/.retroarch/config/Mock Core");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::write(cfg_dir.join("Mock Core.opt"), "gpsp_drc = \"disabled\"\n").unwrap();
    let mut s = play::open(&req, &card.sd, &card.data).unwrap();
    assert_eq!(s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[9], b'd', ".opt override must beat curated default");
    s.close();

    // 4. Missing mandatory BIOS refuses cleanly so the player can fall back to the system launcher.
    let fds_req = Request { system: "fds".into(), ..card.req() };
    let err = play::open(&fds_req, &card.sd, &card.data).err().expect("FDS without disksys.rom must refuse");
    assert_eq!(err, Refusal::MissingBios(vec!["disksys.rom".into()]));

    let pcecd_req = Request { system: "pcecd".into(), ..card.req() };
    let err = play::open(&pcecd_req, &card.sd, &card.data).err().expect("PCE-CD without syscard3.pce must refuse");
    assert_eq!(err, Refusal::MissingBios(vec!["syscard3.pce".into()]));

    // Installing disksys.rom (case-insensitive on FAT32) allows FDS to load.
    std::fs::create_dir_all(card.sd.join("BIOS")).unwrap();
    std::fs::write(card.sd.join("BIOS/DISKSYS.ROM"), b"bios").unwrap();
    let s = play::open(&fds_req, &card.sd, &card.data).unwrap();
    s.close();
}

/// Micro-Rewind E2E: run the mock core 30 frames forward, verify RAM stays strictly <= 3 MiB, verify MENU + L2
/// shortcut without colliding with MENU + R2 or Pause, rewind back to exact earlier frame counters, and verify
/// AutoResumeStore + Restart semantics.
#[test]
fn micro_rewind_and_auto_resume_work_end_to_end_within_3_mib_ram() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Shortcut check: MENU + L2 triggers Rewind and sets rewinding() while keeping game pad quiet and not pausing.
    let ev = |key, value| Event { key, value };
    let mut pad = Pad::default();
    assert_eq!(pad.feed(ev(Key::Menu, 1)), PadOut::None);
    assert_eq!(pad.feed(ev(Key::L2, 1)), PadOut::Rewind);
    assert!(pad.rewinding());
    assert_eq!(pad.bits(), 0);
    assert_eq!(pad.feed(ev(Key::L2, 0)), PadOut::None);
    assert!(!pad.rewinding());
    assert_eq!(pad.feed(ev(Key::Menu, 0)), PadOut::None, "MENU + L2 must not open Pause on release");

    // E2E core run: 30 frames forward with A held (counter advances 1 -> 30).
    let card = Card::new("rewind-e2e", b"R\x00");
    let mut p = card.player(750, 560);
    assert!(p.rewind.enabled(), "small mock core state must enable MicroRewind");
    assert!(p.rewind_ram_bytes() <= crate::core_rewind::DEFAULT_MAX_BYTES, "rewind RAM must stay <= 3 MiB");
    for _ in 0..30 {
        p.frame(A);
    }
    assert_eq!(counter(&mut p), 30);
    assert!(p.rewind.depth() >= 2, "30 frames at 10-frame interval must hold at least 2 rewind deltas");
    assert!(p.rewind_ram_bytes() <= crate::core_rewind::DEFAULT_MAX_BYTES, "rewind RAM must stay <= 3 MiB after capture");

    // Rewind 2 steps back: snapshots captured at frame 1 (counter=1), 11 (counter=11), 21 (counter=21).
    assert!(p.rewind_step(), "first rewind step must succeed");
    assert_eq!(counter(&mut p), 11, "first rewind step must restore exact snapshot counter 11");
    assert!(p.rewind_step(), "second rewind step must succeed");
    assert_eq!(counter(&mut p), 1, "second rewind step must restore exact snapshot counter 1");
    assert!(!p.rewind_step(), "exhausted rewind ring must return false");

    // Finish writes atomic AutoResumeStore (auto.state + auto.png + auto.json with CRC32).
    for _ in 0..14 {
        p.frame(A);
    }
    assert_eq!(counter(&mut p), 15);
    let id = p.s.identity.clone();
    assert_eq!((id.core_library.as_str(), id.core_version.as_str(), id.state_size), ("Mock Core", "1.0", 8));
    p.finish();

    let store = play::auto_resume_store(&card.data);
    let loaded = store.load_matching(&id).expect("AutoResumeStore must save a CRC-verified state + auto.json");
    assert_eq!(loaded.meta.identity.rom_path, card.rom);
    let shot = store.screenshot_path(loaded.meta.generation, loaded.meta.writer);
    assert!(loaded.meta.has_screenshot && shot.is_file(), "the picture must be saved atomically");
    assert_eq!(store.preview(&loaded.meta).unwrap().len(), 128 * 96 * 2);

    // Reopen same game: seamlessly resumes at counter 15 via AutoResumeStore.
    let mut p2 = card.player(750, 560);
    assert!(p2.s.resumed);
    assert_eq!(counter(&mut p2), 15);

    // Pause -> Restart requires explicit confirmation: first A asks, B cancels safely, second A resets core + auto-resume.
    p2.open_pause();
    let restart_row = super::menu::ITEMS.iter().position(|&i| i == super::menu::Item::Restart).unwrap();
    for _ in 0..restart_row {
        p2.pause_key(Key::Down);
    }
    assert_eq!(p2.pause_key(Key::A), None);
    assert!(p2.pause.as_ref().is_some_and(|p| p.confirming_restart()), "first A arms Restart confirmation");
    assert_eq!(counter(&mut p2), 15, "first A must not reset the core");
    assert!(store.peek_meta().is_some(), "first A must not clear AutoResumeStore");
    assert_eq!(p2.pause_key(Key::B), None);
    assert!(p2.pause.as_ref().is_some_and(|p| !p.confirming_restart()), "B cancels Restart confirmation");
    assert_eq!(counter(&mut p2), 15, "B must leave core state untouched");
    assert!(store.peek_meta().is_some(), "B must leave AutoResumeStore untouched");
    // Now confirm with two A presses.
    assert_eq!(p2.pause_key(Key::A), None);
    assert!(p2.pause.as_ref().is_some_and(|p| p.confirming_restart()));
    assert_eq!(p2.pause_key(Key::A), None);
    assert!(p2.pause.is_none());
    assert_eq!(counter(&mut p2), 0, "confirmed Restart must reset the core to frame 0");
    assert!(store.peek_meta().is_none(), "confirmed Restart must clear stale AutoResumeStore snapshot");
    drop(p2);
    let mut p3 = card.player(750, 560);
    assert!(!p3.s.resumed, "fresh start after Restart must not reload pre-restart auto.state");
    assert_eq!(counter(&mut p3), 0);
}

/// The proof pictures of the pause menu (`POCKET_MINI_PROOF_DIR=… cargo test … pause_proofs -- --ignored`): the real
/// renderer over a real game frame, real slots with their pictures.
#[test]
#[ignore]
fn pause_proofs() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out = PathBuf::from(std::env::var("POCKET_MINI_PROOF_DIR").expect("POCKET_MINI_PROOF_DIR"));
    std::fs::create_dir_all(&out).unwrap();
    use crate::settings::{Colours, Settings, Style, TextSize};
    let shots: [(&str, u32, u32, Colours, Style, TextSize, PictureLook, bool, bool); 3] = [
        ("pause-080-750x560-retro.png", 750, 560, Colours::Cocoa, Style::Retro, TextSize::Normal, PictureLook::Scanlines, false, false),
        ("pause-080-640x480-large.png", 640, 480, Colours::Cocoa, Style::Retro, TextSize::Large, PictureLook::Lcd, false, false),
        ("pause-080-slots.png", 750, 560, Colours::Cocoa, Style::Retro, TextSize::Normal, PictureLook::Lcd, true, false),
    ];
    for (name, w, h, colours, style, size, pic_look, slots, is_gba) in shots {
        let card = Card::new("proof", b"R\x00");
        let req = if is_gba { Request { system: "gba".into(), ..card.req() } } else { card.req() };
        let s = play::open(&req, &card.sd, &card.data).unwrap();
        let fb = Framebuffer::file(&card.sd.join("fb"), if w == 750 { 752 } else { w }, h, 3, false).unwrap();
        let mut p = Player::new(s, fb, w as usize, h as usize, Default::default(), "Golden Sun", &card.data);
        let mut set = Settings::default();
        (set.colours, set.style, set.text_size) = (colours, style, size);
        p.settings = set;
        p.prefs.fit = Fit::Aspect;
        p.prefs.look = pic_look;
        // Two saved moments, plus enough frames for Rewind history to populate.
        for _ in 0..30 {
            p.frame(A);
        }
        p.save_state(1).unwrap();
        for _ in 0..12 {
            p.frame(B);
        }
        p.save_state(3).unwrap();
        p.frame(0);
        p.open_pause();
        if slots {
            p.pause_key(Key::Down);
            p.pause_key(Key::A);
        } else {
            // Highlight the new Look row (index 4).
            for _ in 0..4 {
                p.pause_key(Key::Down);
            }
        }
        crate::save_png(out.join(name).to_str().unwrap(), &p.picture, w, h).unwrap();
    }
}


// ---------------------------------------------------------------------------------------------------------------
// The guards of the player's saves, states, callbacks, unpacking and start (every one checked by what it leaves on
// the card or in the core, never by its source).
// ---------------------------------------------------------------------------------------------------------------

fn file_bytes_and_time(p: &std::path::Path) -> (Vec<u8>, std::time::SystemTime) {
    (std::fs::read(p).unwrap(), std::fs::metadata(p).unwrap().modified().unwrap())
}

/// A battery save of another size than the core's memory (bigger or smaller), and one that cannot be read, stay byte
/// for byte as they were through a whole session of play and its end; the pause menu says so at once. The same for
/// the clock.
#[test]
fn a_battery_save_of_another_size_or_unreadable_is_never_written_over() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("srm-guard", b"F\x00");
    let rtc = card.srm().with_extension("rtc");
    std::fs::create_dir_all(card.srm().parent().unwrap()).unwrap();
    for (srm_len, rtc_len) in [(100usize, 3usize), (16, 8), (64, 20)] {
        let srm_bytes: Vec<u8> = (0..srm_len).map(|i| (i * 7 + 3) as u8).collect();
        let rtc_bytes: Vec<u8> = (0..rtc_len).map(|i| (i * 5 + 1) as u8).collect();
        std::fs::write(card.srm(), &srm_bytes).unwrap();
        std::fs::write(&rtc, &rtc_bytes).unwrap();
        let mut p = card.player(640, 480);
        let mismatched = srm_len != 64 || rtc_len != 8;
        assert!(mismatched);
        assert!(p.s.save_warning.is_some(), "the pause menu says the save is kept");
        // The game got what could be read.
        let n = srm_len.min(64);
        assert_eq!(&p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[4..n], &srm_bytes[4..n]);
        for _ in 0..20 {
            p.frame(A);
        }
        p.flush();
        p.open_pause();
        p.pause_key(Key::B);
        p.finish();
        if srm_len != 64 {
            assert_eq!(std::fs::read(card.srm()).unwrap(), srm_bytes, "srm {srm_len}: byte for byte");
        }
        if rtc_len != 8 {
            assert_eq!(std::fs::read(&rtc).unwrap(), rtc_bytes, "rtc {rtc_len}: byte for byte");
        }
        let _ = std::fs::remove_dir_all(card.data.join("resume-v5"));
        for f in std::fs::read_dir(card.srm().parent().unwrap()).unwrap().flatten() {
            std::fs::remove_file(f.path()).unwrap();
        }
    }
    // Unreadable (no permission to read it): kept as well, untouched.
    let srm_bytes = vec![0x5au8; 64];
    std::fs::write(card.srm(), &srm_bytes).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(card.srm(), std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(card.srm()).is_err() {
        let mut p = card.player(640, 480);
        assert!(p.s.save_warning.is_some());
        for _ in 0..5 {
            p.frame(A);
        }
        p.finish();
        std::fs::set_permissions(card.srm(), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(std::fs::read(card.srm()).unwrap(), srm_bytes);
    }
    std::fs::set_permissions(card.srm(), std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// The first write over an existing battery save keeps the original once as `.bak`; a `.bak` already there is never
/// replaced; when no copy can be made, the save itself is not written either.
#[test]
fn the_original_battery_save_is_kept_once_and_a_failed_copy_stops_the_write() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("srm-bak", b"F\x00");
    let bak = saves::with_suffix(&card.srm(), ".bak");
    std::fs::create_dir_all(card.srm().parent().unwrap()).unwrap();
    let original = vec![0x11u8; 64];
    std::fs::write(card.srm(), &original).unwrap();
    let mut p = card.player(640, 480);
    for _ in 0..3 {
        p.frame(A);
    }
    p.finish();
    assert_eq!(std::fs::read(&bak).unwrap(), original, "the original kept once");
    assert_eq!(&std::fs::read(card.srm()).unwrap()[..4], &3u32.to_le_bytes());
    // Another session: the .bak stays the very first original.
    let _ = std::fs::remove_dir_all(card.data.join("resume-v5"));
    let mut p = card.player(640, 480);
    for _ in 0..2 {
        p.frame(A);
    }
    p.finish();
    assert_eq!(std::fs::read(&bak).unwrap(), original);
    assert_eq!(&std::fs::read(card.srm()).unwrap()[..4], &2u32.to_le_bytes());
    // The copy cannot be made (the card fails while writing it): the save is not written, all session long.
    std::fs::remove_file(&bak).unwrap();
    let before = std::fs::read(card.srm()).unwrap();
    let _ = std::fs::remove_dir_all(card.data.join("resume-v5"));
    let mut p = card.player(640, 480);
    for _ in 0..4 {
        p.frame(A);
    }
    saves::FAIL_STEP.with(|f| f.set(Some("write")));
    p.flush();
    assert!(!bak.exists());
    for _ in 0..4 {
        p.frame(A);
    }
    p.flush();
    p.finish();
    assert_eq!(std::fs::read(card.srm()).unwrap(), before, "no copy, no write");
}

/// A state the core refuses after it scribbled over its battery memory (a state of another build) leaves the game as
/// it was and the battery save whole: the slot load says no, the counter and the memory are the ones before, and the
/// save written at the end is the game's own. A core that refuses every state, even its own, starts again from its
/// battery save.
#[test]
fn a_state_the_core_refuses_never_corrupts_the_battery_save() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("state-guard", b"F\x00\x01");
    let mut p = card.player(640, 480);
    for _ in 0..9 {
        p.frame(A);
    }
    let sram_before = p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap().to_vec();
    let slot = p.s.paths.slot(1);
    std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
    let bad = [0xff, 0xff, 0xff, 0xff, 1, 2, 3, 4];
    std::fs::write(&slot, bad).unwrap();
    // A slot of ours (its .meta fits), so the core does see it and refuses it.
    play::write_slot_meta(&slot, &bad, &p.s.identity).unwrap();
    assert!(p.load_state(1).is_err());
    assert_eq!(counter(&mut p), 9, "the game goes on as it was");
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap(), &sram_before[..]);
    p.frame(A);
    p.finish();
    let srm = std::fs::read(card.srm()).unwrap();
    assert_eq!(&srm[..4], &10u32.to_le_bytes());
    assert!(srm[4..].iter().all(|b| *b != 0xee), "nothing the refused state scribbled reached the card");

    // A core that refuses every state: the resume point fails, the game starts from its battery save, never another.
    let _ = std::fs::remove_dir_all(card.data.join("resume-v5"));
    std::fs::write(&card.rom, b"F\x00\x40").unwrap();
    let mut p = card.player(640, 480);
    for _ in 0..3 {
        p.frame(A);
    }
    let id = p.s.identity.clone();
    p.finish();
    assert!(play::auto_resume_store(&card.data).load_matching(&id).is_ok());
    let saved = std::fs::read(card.srm()).unwrap();
    let p = card.player(640, 480);
    assert!(!p.s.resumed);
    let mut p = p;
    let mem = p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap().to_vec();
    assert_eq!(mem, saved, "the battery memory as the save has it, not the scribbles");
    assert!(p.s.save_warning.is_some(), "no way back to the core's state: the battery save is kept as it is");
    p.finish();
    assert_eq!(std::fs::read(card.srm()).unwrap(), saved);
}

/// RetroArch's own resume point (`.state.auto`) is RetroArch's: never loaded (not even after our own resume point was
/// refused), never written at the end, never removed by Restart.
#[test]
fn retroarch_s_state_auto_is_never_loaded_written_or_removed() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("ra-auto", b"F\x00\x01");
    let auto = card.sd.join("Saves/CurrentProfile/states/Mock Core/Game One.state.auto");
    std::fs::create_dir_all(auto.parent().unwrap()).unwrap();
    let mut ra = 99u32.to_le_bytes().to_vec();
    ra.extend_from_slice(&[0; 4]);
    std::fs::write(&auto, &ra).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    std::fs::File::options().write(true).open(&auto).unwrap().set_modified(old).unwrap();
    let before = file_bytes_and_time(&auto);
    let session = play::open_with_choice(&card.req(), &card.sd, &card.data, |prompt| {
        play::SaveChoice::press(Event { key: Key::Y, value: 1 }, prompt).unwrap()
    }).unwrap();
    let fb = Framebuffer::file(&card.sd.join("fb"), 640, 480, 3, false).unwrap();
    let mut p = Player::new(session, fb, 640, 480, Default::default(), "Game One", &card.data);
    assert!(!p.s.resumed);
    assert_eq!(counter(&mut p), 0, "RetroArch's state is not loaded");
    for _ in 0..4 {
        p.frame(A);
    }
    let id = p.s.identity.clone();
    p.finish();
    assert_eq!(file_bytes_and_time(&auto), before, "not written at the end");
    // Our own resume point refused by the core (a bad state under the right identity): RetroArch's is not tried.
    let store = play::auto_resume_store(&card.data);
    store.save(&id, "test", pocket_ui::play_time::now_secs() + 10, &[0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0], None).unwrap();
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed);
    assert_ne!(counter(&mut p), 99);
    // Restart from the pause menu leaves it too (confirmed with two A presses).
    p.open_pause();
    let restart_row = super::menu::ITEMS.iter().position(|&i| i == super::menu::Item::Restart).unwrap();
    for _ in 0..restart_row {
        p.pause_key(Key::Down);
    }
    p.pause_key(Key::A);
    p.pause_key(Key::A);
    assert!(p.pause.is_none());
    p.finish();
    assert_eq!(file_bytes_and_time(&auto), before, "never removed or replaced");
}

/// A state whose battery memory is older than the file (a slot saved earlier): the file as it was is kept as `.prev`
/// before the older memory is written.
#[test]
fn a_loaded_state_keeps_the_newer_battery_save_as_prev() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("state-prev", b"F\x00\x20");
    let mut p = card.player(640, 480);
    for _ in 0..5 {
        p.frame(A);
    }
    p.save_state(1).unwrap();
    for _ in 0..15 {
        p.frame(A);
    }
    p.flush();
    let newer = std::fs::read(card.srm()).unwrap();
    assert_eq!(&newer[..4], &20u32.to_le_bytes());
    p.load_state(1).unwrap();
    assert_eq!(&p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[..4], &5u32.to_le_bytes());
    p.flush();
    assert_eq!(&std::fs::read(card.srm()).unwrap()[..4], &5u32.to_le_bytes());
    assert_eq!(std::fs::read(saves::with_suffix(&card.srm(), ".prev")).unwrap(), newer);
    p.finish();
}

/// libretro's variadic logger is refused (no Rust function stands in for a C variadic one): the core sees false.
#[test]
fn the_log_interface_is_refused() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("log-if", b"F\x00\x02");
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[10], 0, "GET_LOG_INTERFACE answered false");
    p.finish();
}

/// What a frame's pointer and sizes may be before a slice is made of them: an OpenGL frame (`(void *)-1`), null, zero
/// or over-large sizes, a short pitch, and sums that would wrap a 32-bit handheld's `usize` are all refused, and the
/// callback itself leaves no frame behind for them.
#[test]
fn frames_with_invalid_pointers_or_sizes_are_refused_before_any_slice() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ok = 0x1000usize;
    assert_eq!(host::frame_span(ok, 160, 144, 320, 2), Some(320 * 143 + 320));
    assert_eq!(host::frame_span(host::HW_FRAME_BUFFER_VALID, 160, 144, 320, 2), None);
    assert_eq!(host::frame_span(0, 160, 144, 320, 2), None);
    assert_eq!(host::frame_span(ok, 0, 144, 320, 2), None);
    assert_eq!(host::frame_span(ok, 160, 0, 320, 2), None);
    assert_eq!(host::frame_span(ok, 4096, 144, 8192, 2), None, "wider than 2048");
    assert_eq!(host::frame_span(ok, u32::MAX, 144, usize::MAX, 4), None, "a 'negative' width");
    assert_eq!(host::frame_span(ok, 160, 144, 100, 2), None, "pitch shorter than a row");
    assert_eq!(host::frame_span(ok, 2048, 2048, usize::MAX / 1000, 4), None, "pitch x height wraps");
    assert_eq!(host::frame_span(ok, 2048, 2048, 2048 * 4 * 3, 4), None, "more than 16 MiB");
    assert_eq!(host::frame_span(usize::MAX - 100, 160, 144, 320, 2), None, "the end wraps the address space");
    // The callback with an OpenGL frame and with absurd sizes: no frame taken, nothing read.
    host::with(|s| {
        *s = host::Shared::default();
    });
    unsafe {
        host::cb_video(host::HW_FRAME_BUFFER_VALID as *const std::ffi::c_void, 160, 144, 320);
        host::cb_video(0x10 as *const std::ffi::c_void, u32::MAX, u32::MAX, usize::MAX);
    }
    assert!(!host::with(|s| s.fresh));
    // A real small frame is taken.
    let px = vec![0x55u8; 4 * 2 * 2];
    unsafe { host::cb_video(px.as_ptr().cast(), 2, 2, 4) };
    assert!(host::with(|s| s.fresh && s.raw.w == 2 && s.raw.h == 2));
}

/// Batch sound: null or no frames is 0 frames taken (never "all of them"), at most 65536 frames are read, and a buffer
/// that is not 2-byte aligned is read sample by sample, exactly.
#[test]
fn batch_sound_refuses_null_and_reads_unaligned_buffers_exactly() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    host::with(|s| *s = host::Shared::default());
    unsafe {
        assert_eq!(host::cb_batch(std::ptr::null(), 800), 0);
        assert_eq!(host::cb_batch(std::ptr::null(), 0), 0);
    }
    assert_eq!(host::batch_frames(0x1000, 10_000_000), host::MAX_BATCH_FRAMES);
    assert_eq!(host::batch_frames(usize::MAX - 8, 100), 0, "the end wraps the address space");
    let samples: [i16; 6] = [1000, -1000, 1234, -4321, 32767, -32768];
    let mut bytes = vec![0u8; 1 + 12];
    for (i, v) in samples.iter().enumerate() {
        bytes[1 + 2 * i..3 + 2 * i].copy_from_slice(&v.to_ne_bytes());
    }
    let unaligned = unsafe { bytes.as_ptr().add(1) } as *const i16;
    assert_eq!(unaligned as usize % 2, 1);
    assert_eq!(unsafe { host::cb_batch(unaligned, 3) }, 3);
    assert_eq!(host::with(|s| s.audio.clone()), samples.to_vec());
}

/// A core's timing that is NaN, infinite, zero or absurd is never taken: 60 frames and 44100 samples a second
/// instead, also when the core changes it while playing; a frame's length never panics.
#[test]
fn invalid_core_timing_falls_back_to_sane_values() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (fps, sr) in [(f64::NAN, f64::NAN), (0.0, 0.0), (f64::INFINITY, f64::NEG_INFINITY), (1e9, 1.0), (-60.0, -48000.0), (5.0, 7999.0)] {
        let t = host::sane_timing(host::Timing { fps, sample_rate: sr });
        assert_eq!((t.fps, t.sample_rate), (60.0, 44_100.0), "{fps} {sr}");
        assert_eq!(host::frame_period(fps), std::time::Duration::from_secs_f64(1.0 / 60.0));
    }
    let t = host::sane_timing(host::Timing { fps: 59.73, sample_rate: 32768.0 });
    assert_eq!((t.fps, t.sample_rate), (59.73, 32768.0));
    host::with(|s| *s = host::Shared::default());
    let mut av = host::AvInfo { geometry: host::Geometry { base_width: 240, base_height: 160, max_width: 240, max_height: 160, aspect_ratio: f32::NAN }, timing: host::Timing { fps: f64::NAN, sample_rate: 0.0 } };
    assert!(unsafe { host::cb_environment(host::env::SET_SYSTEM_AV_INFO, (&mut av as *mut host::AvInfo).cast()) });
    let got = host::with(|s| s.av);
    assert_eq!((got.timing.fps, got.timing.sample_rate, got.geometry.aspect_ratio), (60.0, 44_100.0, 0.0));
}

/// A zip entry with its own builder: `unix_mode` in the attributes, `declared` as the unpacked size, deflated or
/// stored.
fn zip_entry(name: &str, data: &[u8], declared: Option<u32>, unix_mode: u32, deflate: bool) -> Vec<u8> {
    let crc = crc32(data);
    let packed = if deflate { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
    let usize_ = declared.unwrap_or(data.len() as u32);
    let method: u16 = if deflate { 8 } else { 0 };
    let mut z = Vec::new();
    z.extend_from_slice(b"PK\x03\x04");
    z.extend_from_slice(&20u16.to_le_bytes());
    z.extend_from_slice(&0u16.to_le_bytes());
    z.extend_from_slice(&method.to_le_bytes());
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&crc.to_le_bytes());
    z.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    z.extend_from_slice(&usize_.to_le_bytes());
    z.extend_from_slice(&(name.len() as u16).to_le_bytes());
    z.extend_from_slice(&0u16.to_le_bytes());
    z.extend_from_slice(name.as_bytes());
    z.extend_from_slice(&packed);
    let cd = z.len();
    z.extend_from_slice(b"PK\x01\x02");
    z.extend_from_slice(&(0x0300u16 | 20).to_le_bytes());
    z.extend_from_slice(&20u16.to_le_bytes());
    z.extend_from_slice(&0u16.to_le_bytes());
    z.extend_from_slice(&method.to_le_bytes());
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&crc.to_le_bytes());
    z.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    z.extend_from_slice(&usize_.to_le_bytes());
    z.extend_from_slice(&(name.len() as u16).to_le_bytes());
    z.extend_from_slice(&[0; 8]);
    z.extend_from_slice(&(unix_mode << 16).to_le_bytes());
    z.extend_from_slice(&0u32.to_le_bytes());
    z.extend_from_slice(name.as_bytes());
    let cd_len = z.len() - cd;
    z.extend_from_slice(b"PK\x05\x06");
    z.extend_from_slice(&[0; 4]);
    z.extend_from_slice(&1u16.to_le_bytes());
    z.extend_from_slice(&1u16.to_le_bytes());
    z.extend_from_slice(&(cd_len as u32).to_le_bytes());
    z.extend_from_slice(&(cd as u32).to_le_bytes());
    z.extend_from_slice(&0u16.to_le_bytes());
    z
}

/// The zip's game as the player reads it: a link entry is refused, an entry that declares more than 32 MiB is refused
/// from the zip's list, and one that unpacks to more (or a stored one that holds more) than it declares is refused as
/// damaged, the unpacking stopped at what it declared.
#[test]
fn zip_links_and_oversized_entries_are_refused_and_unpacking_is_capped() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let d = std::env::temp_dir().join(format!("mini-zipcap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let exts = vec!["bin".to_string()];
    let ok = d.join("ok.zip");
    std::fs::write(&ok, zip_entry("game.bin", b"R\x01", None, 0o100644, true)).unwrap();
    assert_eq!(host::read_zip(&ok, &exts).unwrap(), ("game.bin".to_string(), b"R\x01".to_vec()));
    let link = d.join("link.zip");
    std::fs::write(&link, zip_entry("game.bin", b"/etc/passwd", None, 0o120777, false)).unwrap();
    assert!(host::read_zip(&link, &exts).unwrap_err().contains("link"));
    let big = d.join("big.zip");
    std::fs::write(&big, zip_entry("game.bin", b"R", Some(33 << 20), 0o100644, false)).unwrap();
    assert!(host::read_zip(&big, &exts).unwrap_err().contains("MiB"));
    // 4 MiB of zeros deflate to a few KiB; the entry claims 1 KiB: unpacking stops there, the zip is damaged.
    let bomb = d.join("bomb.zip");
    std::fs::write(&bomb, zip_entry("game.bin", &vec![0u8; 4 << 20], Some(1024), 0o100644, true)).unwrap();
    assert!(std::fs::metadata(&bomb).unwrap().len() < 1 << 20);
    // (The shared unpacking streams the entry and stops as soon as it gives more than it declared.)
    assert!(host::read_zip(&bomb, &exts).unwrap_err().contains("damaged"), "stopped at the declared size");
    // A stored entry longer than it declares: refused before its bytes are copied.
    let long = d.join("long.zip");
    let mut z = zip_entry("game.bin", b"R\x01\x02\x03", None, 0o100644, false);
    let at = z.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() + 24;
    z[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
    let lat = 22;
    z[lat..lat + 4].copy_from_slice(&2u32.to_le_bytes());
    std::fs::write(&long, z).unwrap();
    assert!(host::read_zip(&long, &exts).unwrap_err().contains("damaged"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// A game unpacked for a core that reads files goes into a fresh folder of its own: a link or a file already waiting
/// at the old fixed place (`play-tmp/<game>`) is never written through or removed, an unpack folder that is a link is
/// refused, and names like `..` never leave the folder.
#[test]
fn an_unpacked_game_never_writes_through_links_or_over_existing_files() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("unpack-guard", b"");
    let zip = card.sd.join("Roms/TEST/Zipped Game.zip");
    std::fs::write(&zip, zip_with("Zipped Game.bin", b"X\x09")).unwrap();
    let victim = card.sd.join("victim.txt");
    std::fs::write(&victim, b"precious").unwrap();
    let tmp = card.data.join("play-tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    std::os::unix::fs::symlink(&victim, tmp.join("inner.bin")).unwrap();
    let req = Request { rom: zip.clone(), ..card.req() };
    std::env::set_var("MOCK_FULLPATH", "1");
    let s = play::open(&req, &card.sd, &card.data);
    std::env::remove_var("MOCK_FULLPATH");
    let s = s.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(s.av.geometry.base_width, 320);
    s.close();
    assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    assert!(std::fs::symlink_metadata(tmp.join("inner.bin")).unwrap().file_type().is_symlink(), "left where it was");
    // The unpack folder itself a link: refused, nothing written where it points.
    std::fs::remove_dir_all(&tmp).unwrap();
    let elsewhere = card.sd.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &tmp).unwrap();
    std::env::set_var("MOCK_FULLPATH", "1");
    let r = play::open(&req, &card.sd, &card.data);
    std::env::remove_var("MOCK_FULLPATH");
    assert!(matches!(r, Err(Refusal::Game(_))));
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    // Names out of a zip as file names.
    assert_eq!(host::safe_basename("dir/sub/game.bin"), Some("game.bin"));
    assert_eq!(host::safe_basename("..\\..\\game.bin"), Some("game.bin"));
    for bad in ["..", ".", "", "a/..", "a/", "x\0y"] {
        assert_eq!(host::safe_basename(bad), None, "{bad:?}");
    }
}

/// OpenGL asked for after the game loaded (while the controller is plugged in): refused like an early ask, the core
/// closed; asked for while playing: seen at once by the loop (`hw_render_requested`), and ending the game without
/// writing leaves the battery save as it was.
#[test]
fn opengl_asked_for_late_falls_back_to_the_system_s_launcher() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("late-hw", b"R\x00\x04");
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::HwRender)));
    assert!(!play::running_mark(&card.data).exists(), "a refused start leaves no mark");
    std::fs::write(&card.rom, b"R\x00\x08").unwrap();
    std::fs::create_dir_all(card.srm().parent().unwrap()).unwrap();
    std::fs::write(card.srm(), [7u8; 64]).unwrap();
    let mut p = card.player(640, 480);
    assert!(!host::hw_render_requested());
    for _ in 0..3 {
        p.frame(A);
    }
    assert!(!host::hw_render_requested());
    p.frame(A);
    assert!(host::hw_render_requested(), "the fourth frame asked");
    p.abort();
    assert_eq!(std::fs::read(card.srm()).unwrap(), vec![7u8; 64]);
    assert!(!play::running_mark(&card.data).exists());
    // A core that never gives a picture is seen as such.
    std::fs::write(&card.rom, b"R\x00\x10").unwrap();
    let mut p = card.player(640, 480);
    for _ in 0..10 {
        p.frame(A);
    }
    assert!(!p.seen_picture);
    p.abort();
}

/// The start's mark: written before the core's own code runs (here a library whose constructor copies the mark), a
/// start that fell over while loading sends that game to the system's launcher once, and a mark of another game
/// changes nothing.
#[test]
fn a_core_that_fell_over_while_loading_goes_to_the_system_s_launcher_once() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _e = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("crash-mark", b"R\x00");
    // A library whose constructor (run inside dlopen) copies the mark as it is at that moment.
    let probe_c = card.sd.join("probe.c");
    std::fs::write(&probe_c, "#include <stdio.h>\n#include <stdlib.h>\n__attribute__((constructor)) static void probe(void) { const char *a = getenv(\"PROBE_FROM\"), *b = getenv(\"PROBE_TO\"); if (!a || !b) return; FILE *i = fopen(a, \"rb\"); FILE *o = fopen(b, \"wb\"); if (i && o) { int c; while ((c = fgetc(i)) != EOF) fputc(c, o); } if (i) fclose(i); if (o) fclose(o); }\n").unwrap();
    let probe = card.sd.join("probe_libretro.so");
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    assert!(std::process::Command::new(cc).args(["-shared", "-fPIC", "-o"]).arg(&probe).arg(&probe_c).status().unwrap().success());
    let seen = card.sd.join("seen-mark");
    std::env::set_var("PROBE_FROM", play::running_mark(&card.data));
    std::env::set_var("PROBE_TO", &seen);
    let r = play::open(&Request { core: probe.clone(), ..card.req() }, &card.sd, &card.data);
    std::env::remove_var("PROBE_FROM");
    std::env::remove_var("PROBE_TO");
    assert!(matches!(r, Err(Refusal::NotLoadable(_))));
    let text = std::fs::read_to_string(&seen).expect("the constructor saw the mark");
    assert_eq!(text, format!("load\n{}\n{}\n", probe.display(), card.rom.display()));
    assert!(!play::running_mark(&card.data).exists(), "a refusal clears the mark");
    // The core fell over loading this game: the next start goes to the system's launcher, once.
    std::fs::write(play::crashed_mark(&card.data), format!("load\n{}\n{}\n", mock().display(), card.rom.display())).unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::FellOver)));
    assert!(!play::crashed_mark(&card.data).exists());
    let p = card.player(640, 480);
    p.finish();
    // Another game's mark: nothing changes for this one.
    std::fs::write(play::crashed_mark(&card.data), format!("load\n{}\n/other/game.bin\n", mock().display())).unwrap();
    let p = card.player(640, 480);
    p.finish();
}

/// The app's `launch.sh` brings the shelf back when the player is killed by a signal (a core falling over) with its
/// mark there, keeps the mark as `play-crashed`, gives up after three falls in a row, and ends when the shelf ends.
/// Run under every shell the handhelds may have.
#[test]
fn launch_sh_brings_the_shelf_back_after_a_core_falls_over() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("pak/app/launch.sh");
    for shell in ["/bin/sh", "/usr/bin/dash", "/usr/bin/busybox"] {
        if !std::path::Path::new(shell).exists() {
            continue;
        }
        let sd = std::env::temp_dir().join(format!("mini-launch-loop-{}-{}", std::process::id(), shell.replace('/', "_")));
        let _ = std::fs::remove_dir_all(&sd);
        let pak = sd.join("Apps/pocket-ui mini.pak");
        std::fs::create_dir_all(pak.join("bin")).unwrap();
        std::fs::copy(&src, pak.join("launch.sh")).unwrap();
        let data = sd.join(".pocket-mini");
        std::fs::create_dir_all(&data).unwrap();
        // The program: every run is counted; the first two runs are a player whose core falls over (SIGSEGV), the
        // third the shelf, which ends normally.
        let fake = format!(
            "#!/bin/sh\nD='{}'\nn=$(cat \"$D/runs\" 2>/dev/null || echo 0)\nn=$((n + 1))\necho $n >\"$D/runs\"\necho \"back=$POCKET_MINI_BACK_FROM_PLAYER\" >>\"$D/env\"\nif [ $n -le 2 ]; then echo $$ >\"$POCKET_MINI_SESSION\"; printf 'play\\nc\\nr\\n' >\"$D/play-running\"; kill -SEGV $$; fi\nexit 0\n",
            data.display()
        );
        std::fs::write(pak.join("bin/pocket-mini"), fake).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(pak.join("bin/pocket-mini"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = |sd: &std::path::Path| {
            let mut c = std::process::Command::new(shell);
            if shell.ends_with("busybox") {
                c.arg("sh");
            }
            c.arg(pak.join("launch.sh")).env("ALLIUM_SD_ROOT", sd).env("POCKET_MINI_TMP", sd).env_remove("POCKET_MINI_DATA").env_remove("POCKET_MINI_BACK_FROM_PLAYER").status().unwrap()
        };
        let st = run(&sd);
        assert_eq!(st.code(), Some(0), "{shell}: the shelf ended normally");
        assert_eq!(std::fs::read_to_string(data.join("runs")).unwrap().trim(), "3", "{shell}");
        assert_eq!(std::fs::read_to_string(data.join("env")).unwrap(), "back=\nback=1\nback=1\n", "{shell}");
        assert!(data.join("play-crashed").is_file() && !data.join("play-running").exists(), "{shell}");
        let log = std::fs::read_to_string(data.join("log/pocket-mini.log")).unwrap();
        assert!(log.contains("fell over (signal 11), crash 2"), "{shell}: {log}");
        // A core that falls over every time: three tries, then the system's menu.
        std::fs::write(data.join("runs"), "-100").unwrap();
        let st = run(&sd);
        assert!(st.code() != Some(0), "{shell}");
        assert_eq!(std::fs::read_to_string(data.join("runs")).unwrap().trim(), "-97", "{shell}: three runs");
        std::fs::remove_dir_all(&sd).unwrap();
    }
}


/// A battery memory the core reports only after the start (nothing was read from its file then), and one that
/// changes size after its file was read: the file is never written over.
#[test]
fn a_battery_memory_that_comes_late_or_changes_size_never_replaces_the_file() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (game, what) in [(&b"F\x00\x00\x01"[..], "comes late"), (&b"F\x00\x00\x02"[..], "changes size")] {
        let card = Card::new("late-mem", game);
        std::fs::create_dir_all(card.srm().parent().unwrap()).unwrap();
        let existing: Vec<u8> = (0..64u8).map(|i| i ^ 0x5a).collect();
        std::fs::write(card.srm(), &existing).unwrap();
        let mut p = card.player(640, 480);
        for _ in 0..8 {
            p.frame(A);
        }
        p.flush();
        p.finish();
        assert_eq!(std::fs::read(card.srm()).unwrap(), existing, "{what}: byte for byte");
    }
    // Late memory with no file on the card: a new save is written as usual.
    let card = Card::new("late-mem-new", b"F\x00\x00\x01");
    let mut p = card.player(640, 480);
    for _ in 0..8 {
        p.frame(A);
    }
    p.finish();
    assert_eq!(&std::fs::read(card.srm()).unwrap()[..4], &8u32.to_le_bytes());
}

/// Rewind puts its state back a second time after the frame it shows: when the core refuses that second time (after it
/// scribbled over its memory), the battery save is kept as it is and nothing it scribbled reaches the card.
#[test]
fn a_rewind_state_refused_the_second_time_never_reaches_the_card() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("rewind-twice", b"R\x00\x00\x04");
    let mut p = card.player(640, 480);
    for _ in 0..25 {
        p.frame(A);
    }
    p.flush();
    let on_card = std::fs::read(card.srm()).unwrap();
    assert!(!p.rewind_step(), "the second restore was refused");
    assert!(p.s.save_warning.is_some());
    assert!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap().iter().all(|b| *b != 0xee), "the scribbles were taken back");
    for _ in 0..5 {
        p.frame(A);
    }
    p.flush();
    p.finish();
    assert_eq!(std::fs::read(card.srm()).unwrap(), on_card, "kept as it was");
}

/// A battery memory too big to copy aside (3 MiB): a refused state then keeps the battery save as it is (nothing to
/// put back for sure), and nothing is written.
#[test]
fn a_battery_memory_too_big_to_copy_aside_keeps_the_save_when_a_state_is_refused() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("big-sram", b"F\x00\x01\x08");
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap().len(), 3 << 20);
    for _ in 0..3 {
        p.frame(A);
    }
    p.flush();
    let on_card = std::fs::read(card.srm()).unwrap();
    let slot = p.s.paths.slot(2);
    std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
    let bad = [0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0];
    std::fs::write(&slot, bad).unwrap();
    // A slot of ours (its .meta fits), so the core does see it and refuses it.
    play::write_slot_meta(&slot, &bad, &p.s.identity).unwrap();
    assert!(p.load_state(2).is_err());
    assert!(!p.s.sram.locked().is_empty());
    for _ in 0..3 {
        p.frame(A);
    }
    p.finish();
    assert_eq!(std::fs::read(card.srm()).unwrap(), on_card);
}

/// Our slots carry a `.meta` (game file and core build): one saved with another core build is refused without the
/// core ever seeing it, and so is a slot without one (RetroArch's) or one whose `.meta` no longer fits the file.
#[test]
fn a_slot_of_another_core_build_or_size_never_reaches_the_core() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("slot-meta", b"R\x00");
    let mut p = card.player(640, 480);
    for _ in 0..4 {
        p.frame(A);
    }
    p.save_state(1).unwrap();
    let slot = p.s.paths.slot(1);
    let meta_path = play::slot_meta_path(&slot);
    let meta: play::SlotMeta = serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    assert_eq!(meta.identity.core_version, "1.0");
    assert_eq!(meta.identity.rom_path, PathBuf::new());
    for _ in 0..3 {
        p.frame(A);
    }
    // Its own slot loads.
    p.load_state(1).unwrap();
    assert_eq!(counter(&mut p), 4);
    // The same slot marked as another core build: refused, the game goes on untouched.
    for _ in 0..2 {
        p.frame(A);
    }
    let mut other = meta.clone();
    other.identity.core_mtime_ns ^= 1;
    std::fs::write(&meta_path, serde_json::to_vec(&other).unwrap()).unwrap();
    assert!(p.load_state(1).unwrap_err().contains("another game file or core build"));
    assert_eq!(counter(&mut p), 6);
    // RetroArch's slot (no .meta): refused, whatever its size.
    std::fs::remove_file(&meta_path).unwrap();
    std::fs::write(&slot, [9u8; 12]).unwrap();
    assert!(p.load_state(1).unwrap_err().contains("this core's 8"));
    assert_eq!(counter(&mut p), 6);
    let mut ra = 40u32.to_le_bytes().to_vec();
    ra.extend_from_slice(&[0; 4]);
    std::fs::write(&slot, &ra).unwrap();
    assert!(p.load_state(1).unwrap_err().contains("no slot details"));
    assert_eq!(counter(&mut p), 6);
    // A .meta that no longer matches the file (RetroArch saved over our slot): refused too.
    std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
    assert!(p.load_state(1).unwrap_err().contains("changed since"));
    assert_eq!(counter(&mut p), 6);
    p.finish();
}

/// Fail closed: a manual slot reaches the core only with a readable schema 1 `.meta` naming this game file and core
/// build and matching the slot's exact size and CRC-32. A foreign slot of exactly this core's state size without a
/// `.meta`, an unreadable `.meta`, another schema, and a save cut off between the slot and its `.meta` (new slot, old
/// `.meta`) are all refused while the game goes on untouched.
#[test]
fn a_manual_slot_without_fitting_meta_never_reaches_the_core() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("slot-fail-closed", b"R\x00");
    let mut p = card.player(640, 480);
    for _ in 0..4 {
        p.frame(A);
    }
    p.save_state(3).unwrap();
    let slot = p.s.paths.slot(3);
    let meta_path = play::slot_meta_path(&slot);
    let good_meta = std::fs::read(&meta_path).unwrap();
    for _ in 0..2 {
        p.frame(A);
    }
    let mut foreign = 77u32.to_le_bytes().to_vec();
    foreign.extend_from_slice(&[0; 4]);
    // Same size as this core's state, no .meta.
    std::fs::write(&slot, &foreign).unwrap();
    std::fs::remove_file(&meta_path).unwrap();
    assert!(p.load_state(3).is_err());
    assert_eq!(counter(&mut p), 6, "the foreign state never went in");
    // A .meta that is not JSON.
    std::fs::write(&meta_path, b"not json").unwrap();
    assert!(p.load_state(3).unwrap_err().contains("unreadable"));
    assert_eq!(counter(&mut p), 6);
    // A .meta that fits the bytes and the identity in every way but the schema.
    play::write_slot_meta(&slot, &foreign, &p.s.identity).unwrap();
    let mut m: play::SlotMeta = serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    m.schema = 2;
    std::fs::write(&meta_path, serde_json::to_vec(&m).unwrap()).unwrap();
    assert!(p.load_state(3).unwrap_err().contains("schema 2"));
    assert_eq!(counter(&mut p), 6);
    // A save cut off after the slot: the new bytes beside the old slot's .meta.
    std::fs::write(&meta_path, &good_meta).unwrap();
    assert!(p.load_state(3).unwrap_err().contains("changed since"));
    assert_eq!(counter(&mut p), 6);
    // The same bytes with their own fitting .meta go in (the check above is the .meta, not the bytes).
    play::write_slot_meta(&slot, &foreign, &p.s.identity).unwrap();
    p.load_state(3).unwrap();
    assert_eq!(counter(&mut p), 77);
    p.finish();
}

/// One player at a time: while a session runs, a second one is refused at once and touches nothing (no mark, no
/// save); after it ends, the next one plays.
#[test]
fn a_second_player_is_refused_while_one_holds_the_saves() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("player-lock", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..3 {
        p.frame(A);
    }
    let mark = std::fs::read(play::running_mark(&card.data)).unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::Busy)));
    assert_eq!(std::fs::read(play::running_mark(&card.data)).unwrap(), mark, "the running session's mark untouched");
    p.finish();
    let p = card.player(640, 480);
    p.finish();
}

/// The resume point is older than a battery save or a clock written after it (to the nanosecond): the game starts from
/// its save.
#[test]
fn a_resume_point_older_than_the_clock_is_left_alone() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("stale-rtc", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..4 {
        p.frame(A);
    }
    p.finish();
    let rtc = card.srm().with_extension("rtc");
    let id_meta = play::auto_resume_store(&card.data).peek_meta().unwrap();
    let just_after = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(id_meta.saved_at_ns + 1_000);
    std::fs::File::options().write(true).open(&rtc).unwrap().set_modified(just_after).unwrap();
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed, "a clock written 1 µs after the resume point");
    assert_eq!(counter(&mut p), 0);
    p.finish();
}

/// A session folder of a player that is gone is cleared only when it is ours: named exactly `s-<pid>-<digits>`, a real
/// folder, with our mark inside. Anything else under `play-tmp` stays as it is.
#[test]
fn only_our_own_session_folders_of_gone_players_are_cleared() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("mini-sessions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let gone = (4_000_000u32..4_190_000).find(|p| !std::path::Path::new("/proc").join(p.to_string()).exists()).unwrap();
    let mk = |name: &str, marked: bool| {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("game.bin"), b"x").unwrap();
        if marked {
            std::fs::write(d.join(host::SESSION_MARK), b"").unwrap();
        }
        d
    };
    let ours = mk(&format!("s-{gone}-7"), true);
    let unmarked = mk(&format!("s-{gone}-8"), false);
    let odd_name = mk(&format!("s-{gone}-9x"), true);
    let elsewhere = std::env::temp_dir().join(format!("mini-sessions-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join(host::SESSION_MARK), b"").unwrap();
    std::fs::write(elsewhere.join("keep"), b"keep").unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(format!("s-{gone}-10"))).unwrap();
    let t = host::UnpackedRom::write(&root, "new.bin", b"data").unwrap();
    assert!(!ours.exists(), "our own folder of a gone player is cleared");
    assert!(unmarked.join("game.bin").exists() && odd_name.join("game.bin").exists());
    assert!(elsewhere.join("keep").exists() && root.join(format!("s-{gone}-10")).exists());
    assert!(t.dir.join(host::SESSION_MARK).is_file());
    let dir = t.dir.clone();
    t.remove();
    assert!(!dir.exists());
    assert_eq!(host::UnpackedRom::session_pid("s-12-3"), Some(12));
    for bad in ["s-12-", "s--3", "s-12-3x", "x-12-3", "s-1a-3"] {
        assert_eq!(host::UnpackedRom::session_pid(bad), None, "{bad}");
    }
    std::fs::remove_dir_all(&root).unwrap();
    std::fs::remove_dir_all(&elsewhere).unwrap();
}

/// The pause menu after a slot that did not load: "Not loaded" for a slot that failed on its own (even while the
/// battery save was already kept as it is from the start); the save note only when this very load made it so.
#[test]
fn the_slot_note_names_the_save_only_when_that_load_kept_it() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("slot-note", b"F\x00\x40");
    std::fs::create_dir_all(card.srm().parent().unwrap()).unwrap();
    std::fs::write(card.srm(), [1u8; 100]).unwrap();
    let mut p = card.player(640, 480);
    assert!(!p.s.sram.locked().is_empty(), "kept from the start (another size)");
    let slot = p.s.paths.slot(1);
    std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
    std::fs::write(&slot, [3u8; 12]).unwrap();
    let load_slot_1 = |p: &mut Player| {
        p.open_pause();
        p.pause_key(Key::Down);
        p.pause_key(Key::Down);
        p.pause_key(Key::A);
        p.pause_key(Key::A);
        p.pause.as_ref().unwrap().note.clone().unwrap()
    };
    assert_eq!(load_slot_1(&mut p), crate::words::t("Not loaded"), "a slot of the wrong size, the save already kept");
    p.finish();
    // A session whose save is writable: the core refuses the slot and cannot go back, so this load keeps the save.
    std::fs::remove_file(card.srm()).unwrap();
    let _ = std::fs::remove_dir_all(card.data.join("resume-v5"));
    let mut p = card.player(640, 480);
    assert!(p.s.sram.locked().is_empty());
    std::fs::write(&slot, [3u8; 8]).unwrap();
    // A slot of ours (its .meta fits), so it does reach the core.
    play::write_slot_meta(&slot, &[3u8; 8], &p.s.identity).unwrap();
    assert_eq!(load_slot_1(&mut p), play::save_kept_note());
    p.finish();
}

/// Pause menu shows live battery % + clock in the header beside "Paused", adjusts PWM brightness live via Left/Right,
/// stays strictly inside screen bounds with zero overflow on `640x480 Large` (Retro & Barlow, all 4 palettes), and
/// exports the 2 pause-menu visual proofs when `POCKET_MINI_POLISH_PROOFS` is set.
#[test]
fn pause_menu_shows_battery_clock_and_adjusts_brightness_live_with_zero_overflow() {
    use crate::battery::{Battery, Charge};
    use crate::settings::{Colours, Settings, Style, TextSize};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("POCKET_MINI_CLOCK", "14:55");
    let card = Card::new("pause-bright", b"R\x04");
    let pwm = card.sd.join("pwm_duty_cycle");
    std::fs::write(&pwm, "50").unwrap();
    std::env::set_var("POCKET_MINI_PWM", &pwm);

    let mut p = card.player(750, 560);
    p.battery = Battery::fixed(Some(Charge { percent: 73, charging: false }));
    p.frame(A);
    p.open_pause();
    assert_eq!(p.brightness, Some(5), "reads live PWM brightness on pause open");
    let pic_73 = p.picture.clone();

    // Changing battery level visibly changes header pixels (proves live battery % is drawn in header).
    p.battery = Battery::fixed(Some(Charge { percent: 98, charging: true }));
    p.paint_pause();
    let pic_98 = p.picture.clone();
    assert_ne!(pic_73, pic_98, "header must render live battery percentage");
    p.battery = Battery::fixed(Some(Charge { percent: 73, charging: false }));

    // Navigate to Brightness row and adjust live via Right/Left.
    let bright_row = super::menu::ITEMS.iter().position(|&i| i == super::menu::Item::Brightness).unwrap();
    for _ in 0..bright_row {
        p.pause_key(Key::Down);
    }
    p.pause_key(Key::Right);
    assert_eq!(p.brightness, Some(6));
    assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "60", "PWM file updated live on Right");
    p.pause_key(Key::Right);
    assert_eq!(p.brightness, Some(7));
    assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "70");
    p.pause_key(Key::Left);
    assert_eq!(p.brightness, Some(6));
    assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "60", "PWM file updated live on Left");

    // Verify 0 overflow on 750x560 & 640x480 across Normal & Large, Retro & Barlow, and all 4 palettes.
    let proof_dir = std::env::var_os("POCKET_MINI_POLISH_PROOFS").map(PathBuf::from);
    if let Some(dir) = &proof_dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    for (w, h) in [(750u32, 560u32), (640, 480)] {
        for style in [Style::Retro, Style::Barlow] {
            for size in [TextSize::Normal, TextSize::Large] {
                for colours in Colours::ALL {
                    let mut set = Settings::default();
                    (set.style, set.text_size, set.colours) = (style, size, colours);
                    let mut look = super::menu::Look::new(w, h, set);
                    let pal = colours.palette();
                    let mut buf = vec![pal.void; (w * h) as usize];
                    let mut pause = super::menu::Pause::new(vec![]);
                    pause.view = View::Main(bright_row);
                    let status = super::menu::Status {
                        battery: Some(Charge { percent: 73, charging: false }),
                        clock: "14:55".into(),
                        brightness: Some(7),
                    };
                    let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
                    super::menu::paint(&mut look, &mut c, &pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 12, &status);
                    // Outer 1 px guard border must remain untouched (`pal.void`): 0 overflow!
                    let (wi, hi) = (w as usize, h as usize);
                    for x in 0..wi {
                        assert_eq!(buf[x], pal.void, "{w}x{h} {style:?} {size:?} {colours:?}: top edge bleed at x={x}");
                        assert_eq!(buf[(hi - 1) * wi + x], pal.void, "{w}x{h} {style:?} {size:?} {colours:?}: bottom edge bleed at x={x}");
                    }
                    for y in 0..hi {
                        assert_eq!(buf[y * wi], pal.void, "{w}x{h} {style:?} {size:?} {colours:?}: left edge bleed at y={y}");
                        assert_eq!(buf[y * wi + wi - 1], pal.void, "{w}x{h} {style:?} {size:?} {colours:?}: right edge bleed at y={y}");
                    }
                }
            }
        }
    }

    p.finish();

    // Export real pause-menu proofs over a live core frame if requested.
    if let Some(dir) = &proof_dir {
        for (name, w, h, size) in [
            ("pause-brightness-battery-750x560.png", 750u32, 560u32, TextSize::Normal),
            ("pause-brightness-battery-640x480-large.png", 640u32, 480u32, TextSize::Large),
        ] {
            let s = play::open(&card.req(), &card.sd, &card.data).unwrap();
            let fb = Framebuffer::file(&card.sd.join(format!("fb-{w}")), if w == 750 { 752 } else { w }, h, 3, false).unwrap();
            let mut set = Settings::default();
            (set.colours, set.style, set.text_size) = (Colours::Cocoa, Style::Retro, size);
            let mut pp = Player::new(s, fb, w as usize, h as usize, set, "Golden Sun", &card.data);
            pp.battery = Battery::fixed(Some(Charge { percent: 73, charging: false }));
            pp.prefs.fit = Fit::Aspect;
            pp.prefs.look = PictureLook::Lcd;
            for _ in 0..16 {
                pp.frame(A);
            }
            pp.open_pause();
            for _ in 0..bright_row {
                pp.pause_key(Key::Down);
            }
            crate::save_png(dir.join(name).to_str().unwrap(), &pp.picture, w, h).unwrap();
            pp.finish();
        }
    }

    std::env::remove_var("POCKET_MINI_CLOCK");
    std::env::remove_var("POCKET_MINI_PWM");
}

#[test]
fn guarded_slots_and_wake_survive_errors() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("guards", b"R\0");
    std::fs::create_dir(play::running_mark(&card.data)).unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::UnsafeSave(_))));
    std::fs::remove_dir(play::running_mark(&card.data)).unwrap();
    let mut p = card.player(640, 480);
    p.frame(A);
    p.speed = 3;
    let mut pad = Pad::default();
    let press = Event { key: Key::A, value: 1 };
    pad.feed(press);
    pad.fresh(press);
    p.wake(&mut pad);
    assert_eq!((p.speed, pad.bits()), (1, 0));
    assert!(!pad.fresh(Event { value: 2, ..press }));
    assert!(pad.fresh(press));
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 1);
    assert!(p.pause.as_ref().unwrap().slots.is_empty());
    let slot = p.s.paths.slot(1);
    std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
    std::fs::write(&slot, b"foreign!").unwrap();
    std::fs::create_dir(p.s.paths.slot(2)).unwrap();
    std::fs::write(p.s.paths.thumb(3), b"orphan").unwrap();
    p.pause_key(Key::Down);
    p.pause_key(Key::A);
    let view = View::Slots { save: true, at: 3 };
    assert_eq!(p.pause.as_ref().unwrap().view, view);
    p.wake(&mut pad);
    assert_eq!(p.pause.as_ref().unwrap().view, view);
    p.pause_key(Key::A);
    let ours = p.s.paths.slot(4);
    let bytes = std::fs::read(&ours).unwrap();
    for k in [Key::Up, Key::Left, Key::A] {
        p.pause_key(k);
    }
    assert!(p.save_state(1).is_err());
    assert_eq!(std::fs::read(&slot).unwrap(), b"foreign!");
    p.resume();
    assert_eq!(p.picture.capacity(), 0);
    p.frame(A);
    p.open_pause();
    for k in [Key::Down, Key::A] {
        p.pause_key(k);
    }
    assert_eq!(p.pause.as_ref().unwrap().view, View::Slots { save: true, at: 4 });
    for k in [Key::Right, Key::Right, Key::Down, Key::A] {
        p.pause_key(k);
    }
    assert_eq!(std::fs::read(&ours).unwrap(), bytes);
    saves::FAIL_STEP.with(|s| s.set(Some("rename")));
    p.pause_key(Key::A);
    assert_eq!(std::fs::read(&ours).unwrap(), bytes);
    assert!(p.load_state(4).is_ok());
    p.resume();
    p.frame(B);
    p.open_pause();
    for k in [Key::Down, Key::A, Key::Right, Key::Right, Key::Down, Key::A, Key::A] {
        p.pause_key(k);
    }
    assert_ne!(std::fs::read(&ours).unwrap(), bytes);
    std::fs::write(p.s.paths.thumb(4), b"foreign").unwrap();
    assert!(saves::inspect(&p.s.paths, 4, &p.s.identity, false).protected);
    std::fs::remove_file(p.s.paths.thumb(4)).unwrap();
    assert!(p.load_state(4).is_ok());
    p.abort();
}

#[test]
fn exit_retries_resume_and_settings_wait_for_pause_exit() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("retry", b"R\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    p.open_pause();
    for k in [Key::Down, Key::Down, Key::Down, Key::Right, Key::Right] {
        p.pause_key(k);
    }
    assert!(!card.data.join("player.json").exists());
    p.resume();
    assert!(card.data.join("player.json").is_file());
    assert_eq!(super::Prefs::load_for(&card.data, "test").fit, Fit::Full);
    assert_eq!(super::Prefs::load(&card.data).fit, Fit::Aspect);
    p.open_pause();
    p.pause_key(Key::Up);
    saves::FAIL_STEP.with(|s| s.set(Some("rename")));
    assert_eq!(p.pause_key(Key::A), None);
    assert!(p.pause.as_ref().unwrap().note.as_ref().unwrap().contains("failed"));
    assert_eq!(p.pause_key(Key::A), Some(play::Exit::Shelf));
    p.abort();
    assert!(card.player(640, 480).s.resumed);
}

fn catalog(card: &Card) -> Vec<Request> {
    let core = card.sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
    std::fs::create_dir_all(core.parent().unwrap()).unwrap();
    std::fs::copy(mock(), &core).unwrap();
    std::fs::create_dir_all(card.sd.join("Roms/GBA")).unwrap();
    ["Amber Valley", "Blue Harbour", "Cloud Garden", "Dawn Trail"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let rom = card.sd.join(format!("Roms/GBA/{name}.gba"));
            std::fs::write(&rom, [b"RXFR"[i], (i * 42) as u8, 32, 16]).unwrap();
            Request {
                core: core.clone(),
                rom,
                title: name.into(),
                system: "gba".into(),
                ..Default::default()
            }
        })
        .collect()
}

fn run_game(card: &Card, req: &Request, w: u32, h: u32) -> Player {
    let s = play::open(req, &card.sd, &card.data).unwrap();
    let fb = Framebuffer::file(&card.sd.join("panel"), w, h, 3, false).unwrap();
    let mut p = Player::new(s, fb, w as usize, h as usize, Default::default(), &req.title, &card.data);
    p.sd = Some(card.sd.clone());
    p
}

#[test]
fn three_games_switch_and_protect_external_saves() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("cards", b"R\0");
    let games = catalog(&card);
    for req in &games[..2] {
        let mut p = run_game(&card, req, 640, 480);
        p.frame(A);
        p.finish();
    }
    let store = play::auto_resume_store(&card.data);
    let mut c = run_game(&card, &games[2], 640, 480);
    c.frame(A);
    c.open_pause();
    let before = std::fs::read(store.meta_path()).unwrap();
    c.pause_key(Key::Select);
    c.pause_key(Key::B);
    assert_eq!(std::fs::read(store.meta_path()).unwrap(), before);
    c.pause_key(Key::Select);
    c.pause_key(Key::Right);
    assert_eq!(c.pause_key(Key::A), Some(play::Exit::Shelf));
    assert_eq!(c.target.as_ref().unwrap().rom_path, games[0].rom);
    c.abort();
    let mut a = run_game(&card, &games[0], 640, 480);
    assert!(a.s.resumed);
    assert_eq!(counter(&mut a), 1);
    let paths = a.s.paths.clone();
    a.finish();
    let mut d = run_game(&card, &games[3], 640, 480);
    d.frame(A);
    d.open_pause();
    d.pause_key(Key::Select);
    d.pause_key(Key::Left);
    let protected = d.cards.as_ref().unwrap().selected().unwrap().id.clone();
    assert_eq!(d.pause_key(Key::A), Some(play::Exit::Shelf));
    d.abort();
    assert_eq!(store.entries().unwrap().len(), 3);
    assert!(store.load_matching(&protected).is_ok());
    for path in [paths.srm(), paths.rtc()] {
        let mut changed = std::fs::read(&path).unwrap();
        changed[0] ^= 93;
        let old = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, &changed).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let deck = crate::cards::Cards::read(&card.data, &card.sd, true, None);
        assert_eq!(deck.rows.iter().find(|r| r.id.rom_path == games[0].rom).unwrap().status, "Save file");
        let p = run_game(&card, &games[0], 640, 480);
        assert!(!p.s.resumed);
        p.finish();
        assert_eq!(std::fs::read(path).unwrap(), changed);
    }
    let mut p = run_game(&card, &games[0], 640, 480);
    p.frame(A);
    std::fs::write(paths.srm(), [77; 64]).unwrap();
    assert!(!p.flush());
    p.finish();
    assert_eq!(std::fs::read(paths.srm()).unwrap(), [77; 64]);
}

/// The cards read from sizes and times only (never a game file, a core or a state whole: the player checks those before
/// it loads) and hold the shown card's picture alone; a move lets it go before the next is read. Home's Continue reads
/// one game's scene picture alone. (Revert-proof: the full fingerprints in `cards::status` count whole reads; reading
/// every card's picture at once holds three.)
#[test]
fn cards_read_no_game_whole_and_hold_one_picture() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("one-picture", b"R\0");
    let games = catalog(&card);
    for game in &games[..3] {
        let mut p = run_game(&card, game, 640, 480);
        p.frame(A);
        p.finish();
    }
    crate::core_rewind::WHOLE_READS.with(|n| n.set(0));
    let mut deck = crate::cards::Cards::read(&card.data, &card.sd, true, None);
    assert_eq!(deck.rows.len(), 3);
    assert!(deck.rows.iter().all(|c| c.status == "Last scene"), "{:?}", deck.rows.iter().map(|c| c.status).collect::<Vec<_>>());
    assert_eq!(deck.pictures_held(), 1);
    assert_eq!(deck.picture(0).map(<[u8]>::len), Some(24576));
    for step in 1..=4 {
        deck.navigate(Key::Right);
        assert_eq!(deck.pictures_held(), 1, "step {step}: one picture held");
        assert!(deck.picture(deck.at).is_some(), "step {step}: the shown card's picture");
        assert!((0..3).filter(|i| *i != deck.at).all(|i| deck.picture(i).is_none()), "step {step}: no other card's");
    }
    let one = crate::cards::Cards::scene_picture(&card.data, &card.sd, &games[1].rom);
    assert_eq!(one.map(|p| p.len()), Some(24576), "Continue: this game's picture alone");
    assert!(crate::cards::Cards::scene_picture(&card.data, &card.sd, &games[3].rom).is_none(), "no scene: no picture");
    assert_eq!(crate::core_rewind::WHOLE_READS.with(|n| n.get()), 0, "no game, core or state read whole while browsing");
}

/// Home's Continue takes the game's newest scene that still fits and has a picture: a newer scene of the same game
/// for another core (or one that no longer fits) is passed over, not taken as "no picture". (Revert-proof: taking the
/// game's first scene alone gives no picture here.)
#[test]
fn continue_picture_passes_over_a_newer_scene_for_another_core() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("picture-other-core", b"R\0");
    let games = catalog(&card);
    for game in &games[..2] {
        let mut p = run_game(&card, game, 640, 480);
        p.frame(A);
        p.finish();
    }
    let store = play::auto_resume_store(&card.data);
    let fits = store.entries().unwrap().into_iter().find(|m| m.identity.rom_path == games[1].rom).unwrap();
    let wanted = store.preview(&fits).expect("the scene that fits has its picture");
    // A newer scene of the same game, saved by another core, with a picture of its own.
    let other = crate::core_rewind::AutoIdentity { core_name: "another_core".into(), ..fits.identity.clone() };
    let state = vec![7u8; other.state_size];
    store.save(&other, &fits.system_slug, fits.timestamp_secs + 1, &state, Some(&[0x55u8; crate::core_rewind::MAX_AUTO_SHOT_BYTES])).unwrap();
    let rows = store.entries().unwrap();
    assert_eq!(rows[0].identity.core_name, "another_core", "the other core's scene is the game's newest");
    let deck = crate::cards::Cards::read(&card.data, &card.sd, true, None);
    let statuses: Vec<_> = deck.rows.iter().filter(|c| c.id.rom_path == games[1].rom).map(|c| c.status).collect();
    assert_eq!(statuses.len(), 2);
    assert_ne!(statuses[0], "Last scene", "the other core's scene does not fit this card");
    assert_eq!(statuses[1], "Last scene");
    drop(deck);
    let got = crate::cards::Cards::scene_picture(&card.data, &card.sd, &games[1].rom);
    assert_eq!(got.as_deref(), Some(wanted.as_slice()), "the picture of the scene that fits, not none and not the other core's");
}

#[test]
fn three_cards_leaflet_and_protected_slot_on_both_panels() {
    use crate::settings::{Colours, Style, TextSize};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("proof", b"R\0");
    let games = catalog(&card);
    for game in &games[..3] {
        let mut p = run_game(&card, game, 640, 480);
        p.frame(A);
        p.finish();
    }
    let guide = card.sd.join("Trail.txt");
    let lines = vec![
        "The bell tower".into(),
        "".into(),
        "Ring the small bell twice, then the".into(),
        "large one. Wait for the blue light.".into(),
        "".into(),
        "Take the east stairs to the garden.".into(),
    ];
    crate::guides::pin(&card.data, &games[3].rom, &guide, (12, 2), &lines).unwrap();
    assert_eq!(crate::guides::pinned(&card.data, &games[3].rom).unwrap(), lines.join("\n"));
    assert!(!guide.exists());
    for (w, h) in [(640, 480), (750, 560)] {
        for style in [Style::Retro, Style::Barlow] {
            for size in [TextSize::Normal, TextSize::Large] {
                for colours in [Colours::Cocoa, Colours::Light] {
                    let mut p = run_game(&card, &games[3], w, h);
                    (p.settings.style, p.settings.text_size, p.settings.colours) = (style, size, colours);
                    p.frame(A);
                    let foreign = p.s.paths.slot(1);
                    std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
                    std::fs::write(&foreign, b"foreign!").unwrap();
                    if !p.s.paths.slot(2).exists() {
                        p.save_state(2).unwrap();
                    }
                    p.open_pause();
                    let show = |p: &Player, page: &str| {
                        assert!(p.fb.shown_picture().iter().zip(&p.picture).all(|(a, b)| *a == b & 0xffffff));
                        if let Some(dir) = std::env::var_os("MINI_CARDS_PROOFS") {
                            let file = PathBuf::from(dir).join(format!("{w}-{style:?}-{size:?}-{colours:?}-{page}.png"));
                            crate::save_png(file.to_str().unwrap(), &p.picture, w, h).unwrap();
                        }
                    };
                    p.pause_key(Key::Select);
                    let deck = p.cards.as_ref().unwrap();
                    assert_eq!(deck.rows.len(), 3);
                    assert!(deck.rows.iter().all(|c| c.status == "Last scene"));
                    assert_eq!(deck.picture(deck.at).map(<[u8]>::len), Some(24576), "the shown card's picture");
                    assert_eq!(deck.pictures_held(), 1, "only the shown card's picture is held");
                    show(&p, "cards");
                    let first = p.picture.clone();
                    p.pause_key(Key::Right);
                    assert!(first != p.picture);
                    p.pause_key(Key::B);
                    let menu = p.picture.clone();
                    p.pause_key(Key::Y);
                    assert!(p.picture != menu);
                    show(&p, "guide");
                    p.pause_key(Key::Y);
                    assert!(p.picture == menu);
                    p.pause_key(Key::Down);
                    p.pause_key(Key::A);
                    assert!(p.pause.as_ref().unwrap().slots[0].protected);
                    show(&p, "slots");
                    p.abort();
                }
            }
        }
    }
}

#[test]
fn save_targets_follow_profile_and_refuse_aliases() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("paths", b"X\0");
    let games = catalog(&card);
    let req = &games[0];
    let cfg = card.sd.join("RetroArch/.retroarch/retroarch.cfg");
    std::fs::write(
        &cfg,
        "savefile_directory = \"/mnt/SDCARD/Saves/Other/saves\"\nsavestate_directory = \"/mnt/SDCARD/Saves/Other/states\"",
    )
    .unwrap();
    let mut p = run_game(&card, req, 640, 480);
    assert!(p.s.paths.srm().starts_with(&card.data));
    assert!(p.s.paths.slot(1).starts_with(&card.data));
    let rtc = p.s.paths.rtc();
    p.frame(A);
    p.finish();
    let resolver = || super::resolver::Resolver::new(&card.sd, &card.data).unwrap();
    assert_eq!(
        resolver().selected("gba", &req.rom).unwrap().rtc(),
        rtc
    );
    let twin = card.sd.join("Roms/GBA/More/amber valley.gba");
    std::fs::create_dir_all(twin.parent().unwrap()).unwrap();
    std::fs::write(&twin, b"another").unwrap();
    assert!(matches!(play::open(req, &card.sd, &card.data), Err(Refusal::UnsafeSave(_))));
    std::fs::remove_file(twin).unwrap();
    let alias = card.sd.join("Roms/GBA/Outside.zip");
    std::fs::write(&alias, zip_with("Inside.gba", b"X\x09")).unwrap();
    assert!(resolver().selected("gba", &alias).is_err());
    std::fs::write(&cfg, "savefile_directory = \"unknown-relative-profile\"").unwrap();
    assert!(resolver().selected("gba", &req.rom).is_err());
    std::fs::remove_file(&cfg).unwrap();
    std::fs::create_dir(&cfg).unwrap();
    assert!(resolver().selected("gba", &req.rom).is_err());
}

#[test]
fn home_cards_cancel_and_recover_with_a_single_launch() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("home-cards", b"X\0");
    let games = catalog(&card);
    for game in &games[..3] {
        let mut p = run_game(&card, game, 640, 480);
        p.frame(A);
        p.finish();
    }
    let store = play::auto_resume_store(&card.data);
    let before = std::fs::read(store.meta_path()).unwrap();
    let mut app = crate::ui::App::on_card(crate::library::scan(&card.sd.join("Roms")), &card.data, Some(&card.sd));
    app.settings.builtin_player = true;
    app.recents.record("gba", "Cloud Garden", &games[2].rom, 10);
    assert!(app.key(Key::X));
    app.key(Key::Left);
    app.key(Key::B);
    assert_eq!(app.screen, crate::ui::Screen::Home);
    assert_eq!(std::fs::read(store.meta_path()).unwrap(), before);
    for k in [Key::X, Key::Right, Key::A] {
        assert!(app.key(k));
    }
    let crate::ui::Screen::Insert(s) = app.screen else {
        panic!("no game selected")
    };
    assert_eq!(app.selected(s).unwrap().path, games[1].rom);
    assert_eq!(app.transfer.as_deref(), Some("gpsp"));
    let it = app.selected(s).unwrap();
    app.recover("Core stopped".into(), Some(crate::ui::FailedGame::of(&it)));
    assert!(app.key(Key::A));
    assert!(app.system_once);
    // The game that failed starts the system's way, not Continue's first ("Cloud Garden").
    let crate::ui::Screen::Insert(again) = app.screen else {
        panic!("no game started")
    };
    assert_eq!(app.selected(again).unwrap().path, games[1].rom);
}

#[test]
fn wake_drops_held_directions_and_writes_sram_before_exit() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("wake-input", b"X\0");
    let mut p = card.player(640, 480);
    let mut pad = Pad::default();
    let press = Event { key: Key::Down, value: 1 };
    let repeat = Event { value: 2, ..press };
    pad.fresh(press);
    assert!(pad.fresh(repeat));
    p.frame(A);
    p.speed = 3;
    p.wake(&mut pad);
    assert_eq!(p.speed, 1);
    assert!(!pad.fresh(repeat));
    assert!(pad.fresh(press) && pad.fresh(repeat));
    assert_eq!(p.pause.as_ref().unwrap().view, View::Main(0));
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 1);
    p.pause_key(Key::Down);
    p.pause_key(Key::A);
    p.pause_key(Key::B);
    assert!(p.pause.as_ref().unwrap().slots.is_empty());
    p.abort();
}

#[test]
fn battery_replacement_after_pause_cannot_be_blessed_by_an_exit() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("exit-external", b"X\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    p.open_pause();
    let mut other = std::fs::read(card.srm()).unwrap();
    other[0] ^= 123;
    std::fs::write(card.srm(), &other).unwrap();
    p.pause_key(Key::Up);
    assert_eq!(p.pause_key(Key::A), None);
    assert_eq!(p.pause.as_ref().unwrap().note.as_deref(), Some("Save check failed"));
    p.finish();
    assert!(!play::auto_resume_store(&card.data).meta_path().exists());
    assert_eq!(std::fs::read(card.srm()).unwrap(), other);
}

#[test]
fn failed_marker_does_not_run_the_core_even_for_a_broken_library() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("failed-marker", b"X\0");
    let mut req = card.req();
    req.core = card.sd.join("absent.so");
    std::fs::create_dir(play::running_mark(&card.data)).unwrap();
    assert!(matches!(play::open(&req, &card.sd, &card.data), Err(Refusal::UnsafeSave(_))));
}

#[test]
fn a_new_battery_save_failure_can_be_retried() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("battery-retry", b"X\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    saves::FAIL_STEP.with(|s| s.set(Some("rename")));
    p.open_pause();
    assert!(p.pause.as_ref().unwrap().note.is_some());
    p.pause_key(Key::Up);
    saves::FAIL_STEP.with(|s| s.set(Some("rename")));
    assert_eq!(p.pause_key(Key::A), None);
    assert_eq!(p.pause.as_ref().unwrap().note.as_deref(), Some("Battery save failed"));
    assert_eq!(p.pause_key(Key::A), Some(play::Exit::Shelf));
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 1);
    p.abort();
}

#[test]
fn the_actual_rom_folder_selects_the_core_for_a_shared_system() {
    let card = Card::new("core-folders", b"X\0");
    let cores = card.sd.join("RetroArch/.retroarch/cores");
    std::fs::create_dir_all(&cores).unwrap();
    let mut roms = Vec::new();
    for (folder, name) in [("FC", "fceumm"), ("NES", "nestopia")] {
        std::fs::write(cores.join(format!("{name}_libretro.so")), b"core").unwrap();
        let dir = card.sd.join("Roms").join(folder);
        let rom = dir.join("More/Same.nes");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"game").unwrap();
        std::fs::write(dir.join("config.json"), serde_json::json!({"core": name}).to_string()).unwrap();
        roms.push(rom);
    }
    let resolver = super::resolver::Resolver::new(&card.sd, &card.data).unwrap();
    for (rom, library) in roms.iter().zip(["FCEUmm", "Nestopia"]) {
        let paths = resolver.selected("nes", rom).unwrap();
        assert_eq!(paths.srm(), resolver.resolve(rom, library).unwrap().srm());
        assert!(resolver.selected("gba", rom).is_err());
    }
    // Disabling per-core sorting now aliases the same two games.
    std::fs::write(cores.parent().unwrap().join("retroarch.cfg"), "sort_savefiles_enable = false").unwrap();
    for rom in &roms { assert!(resolver.selected("nes", rom).is_err()); }
}

#[test]
fn retry_after_a_battery_rename_syncs_the_directory_and_keeps_the_save_writable() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("sync-retry", b"X\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    crate::savecare::STOP.with(|s| s.set(Some("target-sync")));
    assert!(!p.flush());
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 1);
    assert!(p.flush());
    p.frame(A);
    assert!(p.flush());
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 2);
    p.abort();
}

#[test]
fn a_pinned_passage_is_bounded_even_when_a_character_crosses_the_limit() {
    let card = Card::new("guide-limit", b"X\0");
    let text = format!("{}✨{}", "a".repeat(511), "b".repeat(1000));
    crate::guides::pin(&card.data, &card.rom, &card.sd.join("Guide.txt"), (12, 4), &[text]).unwrap();
    let leaf = crate::guides::pinned(&card.data, &card.rom).unwrap();
    assert_eq!(leaf, "a".repeat(511));
    assert!(leaf.capacity() < 2048);
    let path = crate::guides::pin_path(&card.data, &card.rom);
    let mut bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[36..44], &[12, 0, 0, 0, 4, 0, 0, 0]);
    bytes.extend_from_slice(b"xx");
    std::fs::write(&path, bytes).unwrap();
    assert!(crate::guides::pinned(&card.data, &card.rom).is_none());
}

#[test]
fn rc3_interrupted_slot_keeps_the_previous_generation_playable() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("slot-generation", b"F\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    p.save_state(1).unwrap();
    let paths = p.s.paths.clone();
    let old = [paths.slot(1), paths.thumb(1)].map(|file| std::fs::read(file).unwrap());
    p.frame(B);
    p.open_pause();
    p.pause_key(Key::Down);
    p.pause_key(Key::A);
    p.save_state(1).unwrap();
    assert_ne!(old[1], std::fs::read(paths.thumb(1)).unwrap());
    for (path, bytes) in [paths.slot(1), paths.thumb(1)].into_iter().zip(&old) {
        std::fs::write(path, bytes).unwrap();
    }
    p.resume();
    p.open_pause();
    p.pause_key(Key::Down);
    p.pause_key(Key::A);
    assert!(!p.pause.as_ref().unwrap().slots[0].protected);
    p.load_state(1).unwrap();
    p.save_state(1).unwrap();
    p.abort();
}

#[test]
fn rc3_nested_data_supports_player_replay_and_refuses_links() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut card = Card::new("nested-data", b"F\0");
    card.data = card.sd.join("Tools/mini/data");
    let mut p = card.player(640, 480);
    p.frame(A);
    crate::savecare::STOP.with(|s| s.set(Some("rename-rtc")));
    assert!(!p.flush());
    p.abort();
    crate::savecare::recover(&card.sd, &card.data).unwrap();
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1);
    p.abort();
    std::os::unix::fs::symlink(card.sd.join("Tools"), card.sd.join("alias")).unwrap();
    assert!(crate::savecare::ready(&card.sd, &card.sd.join("alias/mini/data")).is_err());
    assert!(crate::savecare::ready(&card.sd, &card.sd).is_err());
}

#[test]
fn rc2_foreign_battery_and_slots_remain_private_to_the_launcher() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("other-root", b"F\0");
    let other = card.sd.join("Other/GBA/Nested/More/game one.gba");
    let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Mock Core", &card.rom);
    let files = [other, shared.srm(), shared.rtc(), shared.slot(1), shared.thumb(1), play::slot_meta_path(&shared.slot(1)), shared.auto()];
    for (f, n) in files.iter().zip([11, 64, 8, 8, 12, 32, 7]) {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, vec![49; n]).unwrap();
    }
    let before = files.each_ref().map(|f| std::fs::read(f).unwrap());
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::Cancelled)));
    assert!(!card.srm().exists());
    std::fs::write(card.srm(), [0; 64]).unwrap();
    let mut p = card.player(640, 480);
    assert_ne!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[4], 49);
    p.frame(A);
    p.save_state(1).unwrap();
    p.finish();
    assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), before);
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1);
    p.load_state(1).unwrap();
    p.abort();
}

#[test]
fn rc2_player_blocks_both_files_and_replays_before_direct_play() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("pair-block", b"F\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    let paths = p.s.paths.clone();
    std::fs::write(paths.rtc(), [8; 8]).unwrap();
    assert!(!p.flush());
    assert!(!paths.srm().exists());
    p.abort();
    std::fs::remove_file(paths.rtc()).unwrap();
    let mut p = card.player(640, 480);
    p.frame(A);
    crate::savecare::STOP.with(|s| s.set(Some("rename-rtc")));
    assert!(!p.flush());
    p.abort();
    assert!(crate::savecare::pending(&card.data));
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_RTC).unwrap()[0], 1);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1);
    p.abort();
    std::fs::write(card.data.join("restore-journal.json"), b"broken").unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::UnsafeSave(_))));
}

#[test]
fn rc2_scene_falls_back_to_battery_for_unsampled_rom_core_and_disc_lists() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["rom", "core", "cue", "m3u"] {
        let card = Card::new(kind, &vec![0; 1 << 20]);
        let mut req = card.req();
        req.core = card.sd.join("mock_libretro.so");
        std::fs::copy(mock(), &req.core).unwrap();
        if matches!(kind, "cue" | "m3u") {
            req.rom = card.rom.with_extension(kind);
            std::fs::write(&req.rom, b"F\0\0\0Game One.bin").unwrap();
            std::fs::remove_file(&card.rom).unwrap();
        }
        let mut p = run_game(&card, &req, 640, 480);
        p.frame(A);
        p.finish();
        if kind == "rom" || kind == "core" {
            let path = if kind == "rom" { &req.rom } else { &req.core };
            let old = path.metadata().unwrap().modified().unwrap();
            let mut bytes = std::fs::read(path).unwrap();
            let offset = if kind == "rom" { 100_000 } else { bytes.len() - 1 };
            bytes[offset] ^= 1;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, bytes).unwrap();
            std::fs::File::options().write(true).open(&tmp).unwrap().set_modified(old).unwrap();
            std::fs::rename(tmp, path).unwrap();
        }
        let mut p = run_game(&card, &req, 640, 480);
        assert!(!p.s.resumed, "{kind}");
        assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1);
        p.abort();
    }
}

#[test]
fn rc2_memory_pressure_refuses_combined_peaks_without_losing_progress() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("memory-pressure", b"F\0");
    let mut p = card.player(640, 480);
    p.frame(A);
    p.save_state(1).unwrap();
    p.frame(A);
    crate::memory::SAMPLE.with(|s| s.set(Some((128 << 20, 32 << 20, 76 << 20))));
    let refused = p.load_state(1).is_err();
    let network = crate::memory::network();
    let flushed = p.flush();
    crate::memory::SAMPLE.with(|s| s.set(None));
    assert!(refused && !network && flushed);
    assert_eq!(std::fs::read(card.srm()).unwrap()[0], 2);
    p.load_state(1).unwrap();
    assert_eq!(counter(&mut p), 1);
    p.abort();
}

#[test]
fn rc3_existing_shared_save_never_starts_without_an_answer() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("prompt-required", b"F\0");
    let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Mock Core", &card.rom);
    std::fs::create_dir_all(&shared.saves).unwrap();
    std::fs::write(shared.srm(), [7; 64]).unwrap();
    assert!(play::open(&card.req(), &card.sd, &card.data).is_err());
    assert!(!card.srm().exists());
}

#[test]
fn rc3_shared_choices_copy_only_the_verified_pair_once() {
    use play::SaveChoice;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (name, marker) in [("allium", ".allium"), ("onion", ".tmp_update/onionVersion")] {
        let card = Card::new(name, b"F\0");
        std::fs::create_dir_all(card.sd.join(marker)).unwrap();
        if let Some(old) = std::env::var_os("POCKET_MINI_LEGACY_CARD") {
            assert!(std::process::Command::new("cp").arg("-a").arg(PathBuf::from(old).join(".")).arg(&card.sd).status().unwrap().success());
        } else {
            let mut settings = crate::settings::Settings::load(&card.data);
            settings.builtin_player = true;
            settings.save();
            let paths = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Mock Core", &card.rom);
            std::fs::create_dir_all(&paths.saves).unwrap();
            std::fs::create_dir_all(&paths.states).unwrap();
            std::fs::write(paths.srm(), [7; 64]).unwrap();
            std::fs::write(paths.rtc(), [1; 8]).unwrap();
            std::fs::write(paths.slot(1), b"STATE").unwrap();
        }
        assert!(crate::settings::Settings::load(&card.data).builtin_player);
        let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Mock Core", &card.rom);
        let read = || [shared.srm(), shared.rtc(), shared.slot(1)].map(|file| std::fs::read(file).unwrap());
        let original = read();
        let launch = |key| play::open_with_choice(&card.req(), &card.sd, &card.data, |ok| {
            assert_eq!(ok.battery, Battery::Copy);
            assert_eq!(SaveChoice::press(Event { key, value: 2 }, ok), None);
            SaveChoice::press(Event { key, value: 1 }, ok).unwrap()
        });
        assert!(matches!(launch(Key::B), Err(Refusal::Cancelled)));
        assert!(matches!(launch(Key::X), Err(Refusal::SystemLauncher)));
        assert!(!card.srm().exists());
        assert_eq!(read(), original);
        let mut p = if name == "onion" {
            let session = launch(Key::A).unwrap();
            let fb = Framebuffer::file(&card.sd.join("fb"), 640, 480, 3, false).unwrap();
            Player::new(session, fb, 640, 480, Default::default(), "Game One", &card.data)
        } else {
            crate::savecare::STOP.with(|s| s.set(Some("rename-rtc")));
            assert!(matches!(launch(Key::A), Err(Refusal::UnsafeSave(_))));
            assert!(crate::savecare::pending(&card.data));
            card.player(640, 480)
        };
        assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap(), original[0]);
        assert_eq!(p.s.core.memory(host::MEMORY_RTC).unwrap(), original[1]);
        assert!(!p.s.paths.slot(1).exists());
        assert!(!p.s.resumed);
        p.frame(A);
        p.finish();
        let mut p = card.player(640, 480);
        assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1);
        p.abort();
        assert_eq!(read(), original);
    }
}

#[test]
fn rc3_profile_import_checks_sizes_and_revalidates_both_sources() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("profile-import", b"F\0");
    let ra = card.sd.join("RetroArch/.retroarch");
    std::fs::create_dir_all(&ra).unwrap();
    std::fs::write(ra.join("retroarch.cfg"), "savefile_directory = \"default\"\n").unwrap();
    let srm = card.rom.with_extension("srm");
    let rtc = card.rom.with_extension("rtc");
    std::fs::write(&srm, [6; 63]).unwrap();
    let mut req = card.req();
    req.core = launcher_core(&card, "mock");
    let open = |f| play::open_with_choice(&req, &card.sd, &card.data, f);
    let incompatible: fn(SavePrompt) -> play::SaveChoice = |ok| {
        assert_eq!(ok.battery, Battery::Incompatible);
        assert_eq!(play::SaveChoice::press(Event { key: Key::A, value: 1 }, ok), None);
        play::SaveChoice::Copy
    };
    assert!(matches!(open(incompatible), Err(Refusal::UnsafeSave(_))));
    std::fs::write(&srm, [6; 64]).unwrap();
    let changed = play::open_with_choice(&req, &card.sd, &card.data, |ok| {
        assert_eq!(ok.battery, Battery::Copy);
        std::fs::write(&rtc, [2; 8]).unwrap();
        play::SaveChoice::Copy
    });
    assert!(matches!(changed, Err(Refusal::UnsafeSave(_))));
    assert!(!card.srm().exists());
    let mut session = open(|ok| { assert_eq!(ok.battery, Battery::Copy); play::SaveChoice::Copy }).unwrap();
    assert_eq!(session.core.memory(host::MEMORY_SAVE_RAM).unwrap(), [6; 64]);
    assert_eq!(session.core.memory(host::MEMORY_RTC).unwrap(), [2; 8]);
    assert_eq!(std::fs::read(session.paths.srm()).unwrap(), [6; 64]);
    assert_eq!(std::fs::read(session.paths.rtc()).unwrap(), [2; 8]);
    session.close();
}

#[test]
fn rc3_prompt_pixels() {
    let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
    use crate::settings::{Colours, Settings, Style, TextSize};
    use pocket_ui::gfx::Canvas;
    for (w, h) in [(640, 480), (750, 560)] {
        for style in [Style::Retro, Style::Barlow] {
            for colours in [Colours::Cocoa, Colours::Light] {
                let mut ink = Vec::new();
                for text_size in [TextSize::Normal, TextSize::Large] {
                    let mut settings = Settings::default();
                    (settings.style, settings.text_size, settings.colours) = (style, text_size, colours);
                    let mut look = super::menu::Look::new(w, h, settings);
                    let mut pixels = vec![0; (w * h) as usize];
                    look.save_choices(&mut Canvas::new(&mut pixels, w, h), "Golden Sun", SavePrompt { battery: Battery::Copy, slots: false, scene: false });
                    let p = look.pal();
                    for row in pixels.chunks_exact(w as usize) {
                        assert!(row[..8].iter().chain(&row[row.len()-8..]).all(|&x| x == p.void));
                    }
                    let mut count = 0;
                    for (start, end) in [(20, 85), (190, 246), (340, 396)] {
                        let range = |y: u32| ((y * h / 560) * w) as usize;
                        let n = pixels[range(start)..range(end)].iter().filter(|&&c| c == p.amber).count();
                        assert!(n > 40, "{style:?} {text_size:?} {w} {start}");
                        count += n;
                    }
                    ink.push(count);
                    // Another core's save with an old scene and slots: both boxes carry a button, nothing touches the edges.
                    let mut other = vec![0; (w * h) as usize];
                    look.save_choices(&mut Canvas::new(&mut other, w, h), "Chrono Trigger (USA)", SavePrompt { battery: Battery::Incompatible, slots: true, scene: true });
                    for row in other.chunks_exact(w as usize) {
                        assert!(row[..8].iter().chain(&row[row.len()-8..]).all(|&x| x == p.void));
                    }
                    if let Ok(dir) = std::env::var("POCKET_MINI_PROOF_DIR") {
                        let name = format!("{w}x{h}-{style:?}-{text_size:?}-{colours:?}");
                        crate::save_png(&format!("{dir}/upgrade-{name}.png"), &pixels, w, h).unwrap();
                        look.save_choices(&mut Canvas::new(&mut pixels, w, h), "Golden Sun", SavePrompt { battery: Battery::Absent, slots: true, scene: true });
                        crate::save_png(&format!("{dir}/states-{name}.png"), &pixels, w, h).unwrap();
                        look.save_choices(&mut Canvas::new(&mut pixels, w, h), "Chrono Trigger (USA)", SavePrompt { battery: Battery::Incompatible, slots: true, scene: true });
                        crate::save_png(&format!("{dir}/other-core-{name}.png"), &pixels, w, h).unwrap();
                        look.move_data(&mut Canvas::new(&mut pixels, w, h));
                        crate::save_png(&format!("{dir}/data-{name}.png"), &pixels, w, h).unwrap();
                    }
                }
                assert!(ink[1] > ink[0], "{style:?} {w} {ink:?}");
            }
        }
    }
}

#[test]
fn rc3_launcher_using_another_core_offers_shared_progress_without_cross_import() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("other-core", b"F\0");
    launcher_core(&card, "gpsp");
    let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "gpSP", &card.rom);
    std::fs::create_dir_all(&shared.saves).unwrap();
    std::fs::write(shared.srm(), [3; 64]).unwrap();
    let result = play::open_with_choice(&card.req(), &card.sd, &card.data, |ok| {
        assert_eq!(ok.battery, Battery::Incompatible);
        play::SaveChoice::press(Event { key: Key::X, value: 1 }, ok).unwrap()
    });
    assert!(matches!(result, Err(Refusal::SystemLauncher)));
    assert!(!card.srm().exists());
    assert_eq!(std::fs::read(shared.srm()).unwrap(), [3; 64]);
}

/// A game the launcher's Supafaust saved (battery save, its auto state) and an old mini scene.
/// The question always has a way to play here: Y starts fresh in mini, the card's files stay byte for byte, and the
/// next start goes straight in, before and after the game saved.
#[test]
fn another_core_s_save_with_a_scene_and_slots_starts_fresh_once_and_never_asks_again() {
    use play::SaveChoice;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for prompt in [
        SavePrompt { battery: Battery::Incompatible, slots: false, scene: false },
        SavePrompt { battery: Battery::Incompatible, slots: true, scene: true },
        SavePrompt { battery: Battery::Absent, slots: true, scene: false },
    ] {
        assert_eq!(SaveChoice::press(Event { key: Key::Y, value: 1 }, prompt), Some(SaveChoice::Start), "{prompt:?}");
        assert_eq!(SaveChoice::press(Event { key: Key::A, value: 1 }, prompt), None, "{prompt:?}");
    }
    let card = Card::new("supafaust", b"F\0");
    launcher_core(&card, "supafaust");
    let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Supafaust", &card.rom);
    std::fs::create_dir_all(&shared.saves).unwrap();
    std::fs::create_dir_all(&shared.states).unwrap();
    std::fs::write(shared.srm(), [9; 64]).unwrap();
    std::fs::write(shared.saves.join("Game One.state.auto"), b"supafaust auto").unwrap();
    std::fs::write(shared.auto(), b"supafaust auto").unwrap();
    let scene = card.data.join("resume");
    std::fs::create_dir_all(&scene).unwrap();
    let meta = serde_json::json!({
        "schema": 3, "generation": 2, "writer": 17,
        "identity": { "rom_path": card.rom, "core_library": "Mock Core" }
    });
    std::fs::write(scene.join("auto.json"), meta.to_string()).unwrap();
    std::fs::write(scene.join("auto-2-17.state"), b"old scene").unwrap();
    let files = [shared.srm(), shared.saves.join("Game One.state.auto"), shared.auto(), scene.join("auto.json"), scene.join("auto-2-17.state")];
    let read = || files.clone().map(|f| std::fs::read(f).unwrap());
    let original = read();
    let launch = |key| play::open_with_choice(&card.req(), &card.sd, &card.data, |ok| {
        assert_eq!(ok, SavePrompt { battery: Battery::Incompatible, slots: true, scene: true });
        SaveChoice::press(Event { key, value: 1 }, ok).unwrap()
    });
    assert!(matches!(launch(Key::B), Err(Refusal::Cancelled)));
    assert!(matches!(launch(Key::X), Err(Refusal::SystemLauncher)));
    assert_eq!(read(), original);
    // Y: mini's own empty save, nothing from the card.
    let first = launch(Key::Y).unwrap();
    assert!(!first.resumed);
    first.close();
    assert_eq!(read(), original, "the card's save, state and old scene untouched");
    // Straight in the next time, even though the game never saved (`play::open` cancels any question).
    let mut p = card.player(640, 480);
    assert!(!p.s.resumed);
    assert_ne!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap(), &[9; 64][..], "never the other core's bytes");
    p.frame(A);
    p.finish();
    let mut p = card.player(640, 480);
    assert_eq!(p.s.core.memory(host::MEMORY_SAVE_RAM).unwrap()[0], 1, "mini's own save came back");
    p.abort();
    assert_eq!(read(), original, "the card's save, state and old scene untouched");
}

fn old_progress_only(kind: &str) {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new(kind, b"F\0");
    let file = if kind == "scene" {
        let dir = card.data.join("resume");
        std::fs::create_dir_all(&dir).unwrap();
        let meta = serde_json::json!({
            "schema": 3, "generation": 2, "writer": 17,
            "identity": { "rom_path": card.rom, "core_library": "Mock Core" }
        });
        std::fs::write(dir.join("auto.json"), meta.to_string()).unwrap();
        dir.join("auto-2-17.state")
    } else {
        let ra = card.sd.join("RetroArch/.retroarch");
        std::fs::create_dir_all(&ra).unwrap();
        std::fs::write(ra.join("retroarch.cfg"), "savestate_directory = \"/mnt/SDCARD/My States\"").unwrap();
        let (shared, _) = saves::Paths::for_game(&card.sd, "Mock Core", &card.rom);
        std::fs::create_dir_all(&shared.states).unwrap();
        if kind == "slot" { shared.slot(4) } else { shared.auto() }
    };
    std::fs::write(&file, b"old state").unwrap();
    let launch = |key| play::open_with_choice(&card.req(), &card.sd, &card.data, |ok| {
        assert_eq!(ok, SavePrompt { battery: Battery::Absent, slots: kind != "scene", scene: kind == "scene" });
        assert_eq!(play::SaveChoice::press(Event { key: Key::A, value: 1 }, ok), None);
        play::SaveChoice::press(Event { key, value: 1 }, ok).unwrap()
    });
    assert!(matches!(launch(Key::B), Err(Refusal::Cancelled)));
    assert!(matches!(launch(Key::X), Err(Refusal::SystemLauncher)));
    assert!(!card.srm().exists());
    let first = launch(Key::Y).unwrap();
    assert!(!first.resumed && !first.paths.slot(4).exists());
    first.close();
    play::open(&card.req(), &card.sd, &card.data).unwrap().close();
    assert_eq!(std::fs::read(&file).unwrap(), b"old state");
    let mut other = card.req();
    other.rom = card.rom.with_file_name("Another.bin");
    std::fs::write(&other.rom, b"F\0").unwrap();
    play::open(&other, &card.sd, &card.data).unwrap().close();
}

#[test]
fn rc4_slot_without_battery() { old_progress_only("slot"); }

#[test]
fn rc4_scene_without_battery() { old_progress_only("scene"); }

#[test]
fn rc4_automatic_state_without_battery() { old_progress_only("auto"); }

fn launcher_core(card: &Card, name: &str) -> PathBuf {
    let config = card.sd.join(".allium/config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("consoles.toml"), format!("[[consoles]]\nname = \"Test\"\ncores = [\"{name}\"]\npatterns = [\"TEST\"]\n")).unwrap();
    std::fs::write(config.join("cores.toml"), format!("[cores.{name}]\nretroarch = \"{name}\"\n")).unwrap();
    let cores = card.sd.join("RetroArch/.retroarch/cores");
    std::fs::create_dir_all(&cores).unwrap();
    let file = cores.join(format!("{name}_libretro.so"));
    if !file.exists() { std::fs::copy(mock(), &file).unwrap(); }
    file
}

fn ambiguous_save(known: bool) {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("ambiguous", b"F\0");
    if known { launcher_core(&card, "gpsp"); }
    let ra = card.sd.join("RetroArch/.retroarch");
    std::fs::create_dir_all(&ra).unwrap();
    std::fs::write(ra.join("retroarch.cfg"), "sort_savefiles_enable = false").unwrap();
    let (shared, _) = saves::Paths::for_game(&card.sd, "Mock Core", &card.rom);
    std::fs::create_dir_all(&shared.saves).unwrap();
    std::fs::write(shared.srm(), [3; 64]).unwrap();
    let result = play::open_with_choice(&card.req(), &card.sd, &card.data, |ok| {
        assert_eq!(ok.battery, Battery::Incompatible, "matching size alone must not enable import");
        play::SaveChoice::Copy
    });
    assert!(matches!(result, Err(Refusal::UnsafeSave(_))));
    assert!(!card.srm().exists());
    assert_eq!(std::fs::read(shared.srm()).unwrap(), [3; 64]);
}

#[test]
fn rc4_unsorted_different_core() { ambiguous_save(true); }

#[test]
fn rc4_unsorted_unknown_core() { ambiguous_save(false); }

#[test]
fn rc4_unsorted_rechecks_the_launcher_before_installing() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("core-recheck", b"F\0");
    let mut req = card.req();
    req.core = launcher_core(&card, "mock");
    let ra = card.sd.join("RetroArch/.retroarch");
    std::fs::write(ra.join("retroarch.cfg"), "sort_savefiles_enable = false").unwrap();
    let (shared, _) = saves::Paths::for_game(&card.sd, "Mock Core", &card.rom);
    std::fs::create_dir_all(&shared.saves).unwrap();
    std::fs::write(shared.srm(), [3; 64]).unwrap();
    let changed = play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
        assert_eq!(prompt.battery, Battery::Copy);
        launcher_core(&card, "gpsp");
        play::SaveChoice::Copy
    });
    assert!(matches!(changed, Err(Refusal::UnsafeSave(_))));
    assert!(!card.srm().exists() && !crate::savecare::pending(&card.data));
    launcher_core(&card, "mock");
    let mut session = play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
        play::SaveChoice::press(Event { key: Key::A, value: 1 }, prompt).unwrap()
    }).unwrap();
    assert_eq!(session.core.memory(host::MEMORY_SAVE_RAM).unwrap(), [3; 64]);
    assert_eq!(std::fs::read(shared.srm()).unwrap(), [3; 64]);
    session.close();
}

#[test]
fn rc4_onion_ambiguous_launcher_cannot_import_a_save_beside_the_rom() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("onion-ambiguous", b"F\0");
    let mut req = card.req();
    let ra = card.sd.join("RetroArch/.retroarch");
    let launch = onion_launcher(&card, "");
    std::fs::create_dir_all(ra.join("cores")).unwrap();
    req.core = ra.join("cores/mock_libretro.so");
    std::fs::copy(mock(), &req.core).unwrap();
    std::fs::write(ra.join("retroarch.cfg"), "savefiles_in_content_dir = true").unwrap();
    std::fs::write(card.rom.with_extension("srm"), [7; 64]).unwrap();
    for script in ["# mock_libretro.so\nrun -L gpsp_libretro.so", "run -L mock_libretro.so || run -L gpsp_libretro.so", "run -L mock_libretro.so"] {
        std::fs::write(&launch, script).unwrap();
        if script == "run -L mock_libretro.so" {
            let config = card.sd.join("Roms/TEST/.game_config");
            std::fs::create_dir_all(&config).unwrap();
            std::fs::write(config.join("Game One.cfg"), "core = \"gpsp\"").unwrap();
        }
        let result = play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
            assert_eq!(prompt.battery, Battery::Incompatible);
            assert_eq!(play::SaveChoice::press(Event { key: Key::A, value: 1 }, prompt), None);
            play::SaveChoice::System
        });
        assert!(matches!(result, Err(Refusal::SystemLauncher)));
        assert!(!card.srm().exists());
    }
}

fn onion_launcher(card: &Card, script: &str) -> PathBuf {
    let emu = card.sd.join("Emu/TEST");
    std::fs::create_dir_all(card.sd.join(".tmp_update/onionVersion")).unwrap();
    std::fs::create_dir_all(&emu).unwrap();
    std::fs::write(emu.join("config.json"), r#"{"launch":"launch.sh","rompath":"../../Roms/TEST","extlist":"bin"}"#).unwrap();
    let launch = emu.join("launch.sh");
    std::fs::write(&launch, script).unwrap();
    launch
}

#[test]
fn rc5_onion_upgrade_finds_slots_under_each_possible_launcher_core() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("onion-slots", b"F\0");
    let ra = card.sd.join("RetroArch/.retroarch");
    std::fs::create_dir_all(ra.join("cores")).unwrap();
    for name in ["mgba", "gpsp"] {
        std::fs::write(ra.join(format!("cores/{name}_libretro.so")), b"launcher core").unwrap();
    }
    onion_launcher(&card, "run -L mgba_libretro.so || run -L gpsp_libretro.so");
    let cfg = ra.join("config/gpSP/Game One.cfg");
    std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    std::fs::write(cfg, "savestate_directory = \"/mnt/SDCARD/Old States\"").unwrap();
    for (library, auto) in [("gpSP", false), ("mGBA", true)] {
        let (shared, _) = saves::Paths::for_game(&card.sd, library, &card.rom);
        std::fs::create_dir_all(&shared.states).unwrap();
        let slot = if auto { shared.auto() } else { shared.slot(2) };
        std::fs::write(&slot, b"old slot").unwrap();
        let result = play::open_with_choice(&card.req(), &card.sd, &card.data, |prompt| {
            assert_eq!(prompt, SavePrompt { battery: Battery::Absent, slots: true, scene: false });
            play::SaveChoice::press(Event { key: Key::X, value: 1 }, prompt).unwrap()
        });
        assert!(matches!(result, Err(Refusal::SystemLauncher)), "missed {library} slot");
        assert!(!card.srm().exists());
        assert_eq!(std::fs::read(&slot).unwrap(), b"old slot");
        std::fs::remove_file(slot).unwrap();
    }
    play::open(&card.req(), &card.sd, &card.data).unwrap().close();
}

#[test]
fn rc5_onion_upgrade_refuses_to_guess_an_unknown_state_folder() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("onion-unknown", b"F\0");
    onion_launcher(&card, "run -L gpsp_libretro.so || run -L custom_libretro.so");
    let shared = saves::Paths::new(&card.sd.join("Saves/CurrentProfile"), "Custom Library", &card.rom);
    std::fs::create_dir_all(&shared.states).unwrap();
    std::fs::write(shared.slot(1), b"old slot").unwrap();
    assert!(matches!(play::open(&card.req(), &card.sd, &card.data), Err(Refusal::UnsafeSave(_))));
    assert!(!card.srm().exists());
    assert_eq!(std::fs::read(shared.slot(1)).unwrap(), b"old slot");
}

#[test]
fn rc5_private_core_search_cannot_identify_the_shared_writer() {
    // Isolate the search path from concurrent tests of core discovery.
    if std::env::var_os("MINI_TEST_PRIVATE_CORE").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env("MINI_TEST_PRIVATE_CORE", "1")
            .env("POCKET_MINI_CORES_DIR", mock().parent().unwrap())
            .status().unwrap();
        assert!(status.success());
        return;
    }
    for onion in [true, false] {
        let card = Card::new("private-core", b"F\0");
        let system = if onion {
            onion_launcher(&card, "run -L /mnt/SDCARD/RetroArch/.retroarch/cores/mock_libretro.so");
            let path = card.sd.join("RetroArch/.retroarch/cores/mock_libretro.so");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            path
        } else {
            launcher_core(&card, "mock")
        };
        std::fs::write(&system, b"different build").unwrap();
        super::resolver::remember(&card.data, &system, "Mock Core").unwrap();
        let core = super::find_core(&card.sd, "mock").unwrap();
        assert_ne!(core, system);
        let req = Request { core, ..card.req() };
        std::fs::write(card.sd.join("RetroArch/.retroarch/retroarch.cfg"), "sort_savefiles_enable = false").unwrap();
        let (shared, _) = saves::Paths::for_game(&card.sd, "Mock Core", &card.rom);
        std::fs::create_dir_all(&shared.saves).unwrap();
        std::fs::write(shared.srm(), [3; 64]).unwrap();
        let try_copy = || play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
            assert_eq!(prompt.battery, Battery::Incompatible);
            assert_eq!(play::SaveChoice::press(Event { key: Key::A, value: 1 }, prompt), None);
            play::SaveChoice::Copy
        });
        assert!(matches!(try_copy(), Err(Refusal::UnsafeSave(_))));
        std::fs::remove_file(system).unwrap();
        assert!(matches!(try_copy(), Err(Refusal::UnsafeSave(_))));
        assert!(!card.srm().exists());
        assert_eq!(std::fs::read(shared.srm()).unwrap(), [3; 64]);
    }
}

#[test]
fn rc5_onion_rechecks_the_exact_path_when_the_core_name_stays_the_same() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("onion-path", b"F\0");
    let ra = card.sd.join("RetroArch/.retroarch");
    std::fs::create_dir_all(ra.join("cores")).unwrap();
    let req = Request { core: ra.join("cores/mock_libretro.so"), ..card.req() };
    std::fs::copy(mock(), &req.core).unwrap();
    std::fs::write(card.sd.join("mock_libretro.so"), b"different build").unwrap();
    std::fs::write(ra.join("retroarch.cfg"), "savefiles_in_content_dir = true").unwrap();
    let shared = card.rom.with_extension("srm");
    std::fs::write(&shared, [7; 64]).unwrap();
    let exact = "run -L /mnt/SDCARD/RetroArch/.retroarch/cores/mock_libretro.so";
    let script = onion_launcher(&card, exact);
    let result = play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
        assert_eq!(prompt.battery, Battery::Copy);
        std::fs::write(&script, "run -L /mnt/SDCARD/mock_libretro.so").unwrap();
        play::SaveChoice::Copy
    });
    assert!(matches!(result, Err(Refusal::UnsafeSave(_))));
    assert!(!card.srm().exists() && !crate::savecare::pending(&card.data));
    std::fs::write(&script, exact).unwrap();
    let mut session = play::open_with_choice(&req, &card.sd, &card.data, |prompt| {
        play::SaveChoice::press(Event { key: Key::A, value: 1 }, prompt).unwrap()
    }).unwrap();
    assert_eq!(session.core.memory(host::MEMORY_SAVE_RAM).unwrap(), [7; 64]);
    session.close();
}

#[test]
fn rc4_direct_play_of_another_game_recovers_an_interrupted_restore() {
    use crate::savecare::{export, pending, restore, Busy, STOP};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("other-direct", b"F\0");
    let games = catalog(&card);
    let req = &games[0];
    let mut p = run_game(&card, req, 640, 480);
    let paths = p.s.paths.clone();
    p.frame(A);
    p.finish();
    let resolver = super::resolver::Resolver::new(&card.sd, &card.data).unwrap();
    let g = export(&card.sd, &resolver, "gba", &req.rom, "export").unwrap();
    std::fs::write(paths.srm(), [7; 64]).unwrap();
    std::fs::write(paths.rtc(), [8; 8]).unwrap();
    STOP.with(|s| s.set(Some("rename-rtc")));
    assert!(restore(&card.sd, &card.data, &resolver, "gba", &req.rom, &g.dir, Busy { romm: false }).is_err());
    assert!(pending(&card.data));
    std::fs::write(&req.rom, b"changed").unwrap();
    let mut other = run_game(&card, &games[1], 640, 480);
    let before = counter(&mut other);
    other.frame(A);
    assert_eq!(counter(&mut other), before + 1);
    other.abort();
    assert!(!pending(&card.data));
    assert_eq!(std::fs::read(paths.srm()).unwrap(), [7; 64]);
    assert_eq!(std::fs::read(paths.rtc()).unwrap(), [8; 8]);
}

/// Pause > Restart requires a second confirmed A press: the first A arms confirmation, B (or moving away) cancels
/// leaving the running game, rewind history and auto-resume file 100% untouched, and only the second A restarts.
#[test]
fn pause_restart_requires_confirmation_and_cancel_preserves_game_rewind_and_autoresume() {
    use crate::settings::{Colours, Settings, Style, TextSize};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
    crate::words::set(pocket_ui::i18n::Lang::En);

    let card = Card::new("restart-confirm", b"F\x00");
    let mut p = card.player(640, 480);
    for _ in 0..35 {
        p.frame(A);
    }
    let counter_before = counter(&mut p);
    assert_eq!(counter_before, 35);
    let rewind_before = p.rewind.depth();
    assert!(rewind_before >= 3, "rewind history must be populated (got {rewind_before})");

    // Persist an auto-resume snapshot so we can verify cancel leaves it byte-identical.
    let id = p.s.identity.clone();
    let store = play::auto_resume_store(&card.data);
    let state_bytes = p.s.core.serialize().unwrap();
    store.save(&id, "test", pocket_ui::play_time::now_secs(), &state_bytes, None).unwrap();
    let auto_before = store.load_matching(&id).expect("auto-resume snapshot exists");

    p.open_pause();
    let restart_row = super::menu::ITEMS.iter().position(|&i| i == super::menu::Item::Restart).unwrap();
    for _ in 0..restart_row {
        p.pause_key(Key::Down);
    }
    assert!(!p.pause.as_ref().unwrap().confirming_restart());

    // First A arms confirmation without resetting core, rewind history, or auto-resume.
    assert_eq!(p.pause_key(Key::A), None);
    let pause = p.pause.as_ref().expect("pause menu stays open on first A");
    assert!(pause.confirming_restart());
    assert_eq!(pause.note.as_deref(), Some("Restart? Press A"));
    assert_eq!(super::menu::main_hints(true), vec![("A", "Restart".into()), ("B", "Cancel".into())]);
    assert_eq!(counter(&mut p), counter_before);
    assert_eq!(p.rewind.depth(), rewind_before);
    assert_eq!(store.load_matching(&id).unwrap().state, auto_before.state);

    // Pressing B cancels confirmation cleanly and preserves everything.
    assert_eq!(p.pause_key(Key::B), None);
    let pause = p.pause.as_ref().expect("B cancels confirmation and stays in pause");
    assert!(!pause.confirming_restart());
    assert!(pause.note.is_none());
    assert_eq!(counter(&mut p), counter_before);
    assert_eq!(p.rewind.depth(), rewind_before);
    assert_eq!(store.load_matching(&id).unwrap().state, auto_before.state);

    // Moving away after arming also cancels confirmation cleanly.
    assert_eq!(p.pause_key(Key::A), None);
    assert!(p.pause.as_ref().unwrap().confirming_restart());
    assert_eq!(p.pause_key(Key::Up), None);
    assert!(!p.pause.as_ref().unwrap().confirming_restart());
    assert_eq!(p.pause_key(Key::Down), None);

    // Render confirmation state across 640x480 & 750x560, Normal & Large, Retro & Barlow, EN & DE with 0 edge bleed.
    let ux_proofs = std::env::var_os("POCKET_MINI_UX_PROOFS").map(PathBuf::from);
    assert_eq!(p.pause_key(Key::A), None);
    let confirming_pause = p.pause.as_ref().unwrap();
    assert!(confirming_pause.confirming_restart());
    let status = super::menu::Status { battery: Some(crate::battery::Charge { percent: 77, charging: false }), clock: "14:55".into(), brightness: Some(6) };
    for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
        let _ll = pocket_ui::i18n::for_this_thread(lang);
        crate::words::set(lang);
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    let mut set = Settings::default();
                    (set.style, set.text_size, set.colours) = (style, size, Colours::Cocoa);
                    let mut look = super::menu::Look::new(w, h, set);
                    let pal = Colours::Cocoa.palette();
                    let mut buf = vec![pal.void; (w * h) as usize];
                    let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
                    super::menu::paint(&mut look, &mut c, confirming_pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, rewind_before, &status);
                    let (wi, hi) = (w as usize, h as usize);
                    for x in 0..wi {
                        assert_eq!(buf[x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: top bleed");
                        assert_eq!(buf[(hi - 1) * wi + x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: bottom bleed");
                    }
                    for y in 0..hi {
                        assert_eq!(buf[y * wi], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: left bleed");
                        assert_eq!(buf[y * wi + wi - 1], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: right bleed");
                    }
                    if let Some(dir) = &ux_proofs {
                        if lang == pocket_ui::i18n::Lang::En && style == Style::Retro && matches!((w, size), (750, TextSize::Normal) | (640, TextSize::Large)) {
                            std::fs::create_dir_all(dir).unwrap();
                            crate::save_png(dir.join(format!("proof-pause-restart-confirm-{w}x{h}-{size:?}.png")).to_str().unwrap(), &buf, w, h).unwrap();
                        }
                    }
                }
            }
        }
    }
    crate::words::set(pocket_ui::i18n::Lang::En);

    // Second confirmed A executes Restart: resets core, clears rewind history, removes auto-resume snapshot.
    assert_eq!(p.pause_key(Key::A), None);
    assert!(p.pause.is_none(), "confirmed Restart resumes the freshly reset game");
    assert_eq!(counter(&mut p), 0, "core must reset to frame 0");
    assert_eq!(p.rewind.depth(), 0, "rewind history must reset on confirmed Restart");
    assert!(store.peek_meta().is_none(), "auto-resume snapshot must be cleared on confirmed Restart");
    p.abort();
}

/// Pause menu labels Rewind and Fast-forward explicitly as In-game chords (never inside the pause action bar),
/// omits Rewind when the buffer is empty, and keeps Guide / Games / Continue visible across sizes and languages.
#[test]
fn pause_in_game_shortcut_strip_labels_rewind_and_fast_forward_clearly() {
    use crate::settings::{Colours, Settings, Style, TextSize};
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let status = super::menu::Status { battery: Some(crate::battery::Charge { percent: 81, charging: false }), clock: "14:55".into(), brightness: Some(7) };

    for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
        let _ll = pocket_ui::i18n::for_this_thread(lang);
        crate::words::set(lang);

        let with_rewind = super::menu::in_game_shortcut_line(12);
        let without_rewind = super::menu::in_game_shortcut_line(0);
        assert!(with_rewind.contains(&crate::words::t("In game:")), "{lang:?}: {with_rewind}");
        assert!(with_rewind.contains("MENU+L2") && with_rewind.contains(&crate::words::t("Rewind")), "{lang:?}: {with_rewind}");
        assert!(with_rewind.contains("MENU+R2") && with_rewind.contains(&crate::words::t("Fast-forward")), "{lang:?}: {with_rewind}");
        assert!(without_rewind.contains(&crate::words::t("In game:")) && without_rewind.contains("MENU+R2"), "{lang:?}: {without_rewind}");
        assert!(!without_rewind.contains("L2"), "{lang:?}: must not advertise Rewind when buffer is empty: {without_rewind}");

        let hints = super::menu::main_hints(false);
        assert!(hints.iter().all(|(k, _)| !k.contains("L2") && !k.contains("R2")), "pause bar must not imply MENU chords work while paused: {hints:?}");

        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    let mut set = Settings::default();
                    (set.style, set.text_size, set.colours) = (style, size, Colours::Cocoa);
                    let mut look = super::menu::Look::new(w, h, set);
                    let (fitted, _, _, _) = look.fit_hints(&hints);
                    let tag = format!("{lang:?} {w}x{h} {style:?} {size:?}");
                    assert!(fitted.iter().any(|(k, v)| k == "Y" && v == &crate::words::t("Guide")), "{tag}: {fitted:?}");
                    assert!(fitted.iter().any(|(k, v)| k == "SELECT" && v == &crate::words::t("Games")), "{tag}: {fitted:?}");
                    assert!(fitted.iter().any(|(k, v)| k == "B" && v == &crate::words::t("Continue")), "{tag}: {fitted:?}");

                    let pal = Colours::Cocoa.palette();
                    // Verify the full in-game shortcut strip fits without ellipsis inside the pause card width.
                    let max_inner = w as i32 - 2 * ((24.0 * (w as f32 / 750.0).min(h as f32 / 560.0)).round() as i32)
                        - 2 * ((18.0 * (w as f32 / 750.0).min(h as f32 / 560.0)).round() as i32)
                        - ((12.0 * (w as f32 / 750.0).min(h as f32 / 560.0)).round() as i32);
                    let status_px = ((19.0 * (w as f32 / 750.0).min(h as f32 / 560.0)).round() as u32).max(8);
                    let fit_px = if style == Style::Retro && look.text.width(pocket_ui::text::Face::Body, status_px, &with_rewind) > max_inner { 14 } else { status_px };
                    assert_eq!(look.text.fit(pocket_ui::text::Face::Body, fit_px, &with_rewind, max_inner), with_rewind, "{tag}: in-game shortcut strip must not truncate");
                    let pause = super::menu::Pause::new(vec![]);
                    let mut buf_with = vec![pal.void; (w * h) as usize];
                    let mut buf_without = vec![pal.void; (w * h) as usize];
                    super::menu::paint(&mut look, &mut pocket_ui::gfx::Canvas::new(&mut buf_with, w, h), &pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 12, &status);
                    super::menu::paint(&mut look, &mut pocket_ui::gfx::Canvas::new(&mut buf_without, w, h), &pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 0, &status);
                    assert_ne!(buf_with, buf_without, "{tag}: in-game Rewind strip must visibly render when rewind_depth > 0");
                    if let Some(dir) = std::env::var_os("POCKET_MINI_UX_PROOFS").map(PathBuf::from) {
                        if lang == pocket_ui::i18n::Lang::En && style == Style::Retro && matches!((w, size), (750, TextSize::Normal) | (640, TextSize::Large)) {
                            std::fs::create_dir_all(&dir).unwrap();
                            crate::save_png(dir.join(format!("proof-pause-ingame-{w}x{h}-{size:?}.png")).to_str().unwrap(), &buf_with, w, h).unwrap();
                        }
                    }
                }
            }
        }
    }
    crate::words::set(pocket_ui::i18n::Lang::En);
}

/// Where was I in the pause menu: the game's line is read when the menu opens and shown under the rows; X opens the
/// keyboard with it typed in; while it is open every button stays on it (the game runs no frame and gets no button);
/// START keeps the line whole and goes back to the menu; MENU leaves the keyboard, not the menu; B then goes back to
/// the game as always.
#[test]
fn where_was_i_is_shown_and_typed_in_the_pause_menu_and_no_button_reaches_the_game() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("where", b"F\x00");
    crate::whereami::write(&card.data, &card.rom, "Water Temple").unwrap();
    let mut p = card.player(640, 480);
    for _ in 0..5 {
        p.frame(A);
    }
    let before = counter(&mut p);
    p.open_pause();
    assert_eq!(p.pause.as_ref().unwrap().where_line.as_deref(), Some("Water Temple"));
    assert_eq!(p.pause_key(Key::X), None);
    assert_eq!(p.note_kb.as_ref().map(|k| k.text.as_str()), Some("Water Temple"));
    for _ in 0.."Water Temple".len() {
        assert_eq!(p.pause_key(Key::B), None);
    }
    for k in [Key::L, Key::R, Key::Select, Key::L2, Key::R2] {
        assert_eq!(p.pause_key(k), None);
    }
    assert_eq!(p.pause_key(Key::A), None, "types the key under the cursor (q)");
    assert_eq!(p.pause_key(Key::Start), None);
    assert!(p.note_kb.is_none(), "START keeps it and closes the keyboard");
    assert!(p.pause.is_some(), "back on the menu, not in the game");
    assert_eq!(p.pause.as_ref().unwrap().where_line.as_deref(), Some("q"));
    assert_eq!(crate::whereami::read(&card.data, &card.rom).as_deref(), Some("q"));
    assert_eq!(p.pause_key(Key::X), None);
    assert_eq!(p.pause_key(Key::A), None);
    assert_eq!(p.pause_key(Key::Menu), None);
    assert!(p.note_kb.is_none() && p.pause.is_some(), "MENU leaves the keyboard only");
    assert_eq!(crate::whereami::read(&card.data, &card.rom).as_deref(), Some("q"), "a line left with MENU is not kept");
    assert_eq!(counter(&mut p), before, "the game ran no frame while the line was typed");
    assert_eq!(p.pause_key(Key::B), None);
    assert!(p.pause.is_none(), "B goes back to the game");
}

/// The menu with the longest line, and the keyboard with it, fit both screens in both letters, both sizes, every
/// colour set and all nine languages: nothing over the screen's edge, the line seen under the rows, the hints in
/// the bar.
#[test]
fn where_was_i_fits_the_pause_menu_and_its_keyboard_everywhere() {
    use crate::settings::{Colours, Settings, Style, TextSize};
    use pocket_ui::i18n::Lang;
    let line = "Water Temple: the small key behind the waterfall, then the boss door on the left side of the lower floor, then up".to_string() + " the stairs";
    let line = crate::whereami::clean(&line);
    assert_eq!(line.chars().count(), crate::whereami::MAX_CHARS, "the longest line kept");
    let status = super::menu::Status { battery: Some(crate::battery::Charge { percent: 73, charging: false }), clock: "14:55".into(), brightness: Some(7) };
    for lang in [Lang::En, Lang::De, Lang::Es, Lang::Fr, Lang::It, Lang::Pt, Lang::Ja, Lang::Ko, Lang::Vi, Lang::Zh] {
        let _ll = pocket_ui::i18n::for_this_thread(lang);
        crate::words::set(lang);
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    for colours in [Colours::Cocoa, Colours::Firefly] {
                        let tag = format!("{lang:?} {w}x{h} {style:?} {size:?} {colours:?}");
                        let mut set = Settings::default();
                        (set.style, set.text_size, set.colours) = (style, size, colours);
                        let mut look = super::menu::Look::new(w, h, set);
                        let pal = colours.palette();
                        let edge = |buf: &[u32]| {
                            let (wi, hi) = (w as usize, h as usize);
                            (0..wi).all(|x| buf[x] == pal.void && buf[(hi - 1) * wi + x] == pal.void) && (0..hi).all(|y| buf[y * wi] == pal.void && buf[y * wi + wi - 1] == pal.void)
                        };
                        let mut pause = super::menu::Pause::new(vec![]);
                        let mut without = vec![pal.void; (w * h) as usize];
                        super::menu::paint(&mut look, &mut pocket_ui::gfx::Canvas::new(&mut without, w, h), &pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 12, &status);
                        pause.where_line = Some(line.clone());
                        let mut with = vec![pal.void; (w * h) as usize];
                        super::menu::paint(&mut look, &mut pocket_ui::gfx::Canvas::new(&mut with, w, h), &pause, "Golden Sun", Fit::Aspect, PictureLook::Lcd, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 12, &status);
                        assert!(edge(&with), "{tag}: the menu with the line runs over the screen's edge");
                        let amber = with.iter().zip(&without).filter(|(a, b)| a != b && **a == pal.amber).count();
                        assert!(amber > 40, "{tag}: the line is not seen ({amber} amber pixels)");
                        let mut kb = crate::whereami::keyboard(Some(&line));
                        kb.shift = true;
                        let mut buf = vec![pal.void; (w * h) as usize];
                        look.note_keyboard(&mut pocket_ui::gfx::Canvas::new(&mut buf, w, h), "The Legend of Zelda: Ocarina of Time", &kb);
                        assert!(edge(&buf), "{tag}: the keyboard runs over the screen's edge");
                        let empty = crate::whereami::keyboard(None);
                        let mut blank = vec![pal.void; (w * h) as usize];
                        look.note_keyboard(&mut pocket_ui::gfx::Canvas::new(&mut blank, w, h), "Golden Sun", &empty);
                        assert!(edge(&blank), "{tag}");
                        for empty in [true, false] {
                            let (kept, _, _, _) = look.fit_hints(&super::menu::note_keyboard_hints(empty));
                            assert!(kept.iter().any(|(k, _)| *k == "START") && kept.iter().any(|(k, _)| *k == "A"), "{tag}: the keyboard's bar keeps START: {kept:?}");
                        }
                        let (fitted, _, _, _) = look.fit_hints(&super::menu::main_hints(false));
                        assert!(fitted.iter().any(|(k, _)| k == "B") && fitted.iter().any(|(k, _)| k == "Y"), "{tag}: {fitted:?}");
                    }
                }
            }
        }
    }
    crate::words::set(Lang::En);
}

#[test]
fn save_for_keeps_pause_look_local_and_respects_explicit_defaults() {
    use super::Prefs;
    use PictureLook::{Clean, PixelTransparency, Sharp};
    let card = Card::new("local-look", b"R");
    let data = &card.data;
    let mut gb = Prefs::load_for(data, "GB");
    gb.look = PixelTransparency;
    gb.save_for(data, " GB ");
    assert_eq!(Prefs::load_for(data, "gb").look, PixelTransparency);
    assert_eq!(Prefs::load(data).look, Clean);
    for sys in ["gbc", "snes"] {
        assert_eq!(Prefs::load_for(data, sys).look, Clean, "{sys}");
    }

    let mut defaults = Prefs::load(data);
    defaults.look = Sharp;
    defaults.fit = Fit::Full;
    defaults.save(data);
    let gb = Prefs::load_for(data, "gb");
    assert_eq!((gb.look, gb.fit), (PixelTransparency, Fit::Full));
    assert_eq!(Prefs::load_for(data, "gbc").look, Sharp);
}

#[test]
fn save_for_keeps_pause_fit_local_even_with_a_scoped_look_fallback() {
    use super::Prefs;
    use PictureLook::{Clean, Lcd, PixelTransparency};
    let card = Card::new("local-fit", b"R");
    let data = &card.data;
    let mut gb = Prefs::load_for(data, "gb");
    gb.fit = Fit::Integer;
    gb.save_for(data, "gb");
    assert_eq!(Prefs::load_for(data, "gb").fit, Fit::Integer);
    assert_eq!(Prefs::load(data).fit, Fit::Aspect);
    for sys in ["gbc", "snes"] {
        assert_eq!(Prefs::load_for(data, sys).fit, Fit::Aspect, "{sys}");
    }

    let mut defaults = Prefs::load(data);
    defaults.look = PixelTransparency;
    defaults.fit = Fit::Full;
    defaults.save(data);
    for (sys, look, fit) in [("gb", PixelTransparency, Fit::Integer), ("gbc", PixelTransparency, Fit::Full), ("snes", Lcd, Fit::Full)] {
        let p = Prefs::load_for(data, sys);
        assert_eq!((p.look, p.fit), (look, fit), "{sys}");
    }
    let mut snes = Prefs::load_for(data, "snes");
    snes.fit = Fit::Integer;
    snes.speed = 3;
    snes.save_for(data, "snes");
    let mut saved = Prefs::load(data);
    assert_eq!((saved.look, saved.fit, saved.speed), (PixelTransparency, Fit::Full, 3));
    saved.look = Clean;
    saved.save(data);
    assert_eq!(Prefs::load_for(data, "snes").look, Clean);
    for sys in ["gb", "snes"] {
        assert_eq!(Prefs::load_for(data, sys).fit, Fit::Integer, "{sys}");
    }
}

#[test]
fn pixel_transparency_is_handheld_only_persists_per_system_and_fits_pause_menu() {
    use crate::settings::{Colours, Settings, Style, TextSize};
    use pocket_ui::i18n::Lang;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("pt-e2e", b"R\x04");

    // 1. TV consoles (SNES, NES, test) never offer Pixel Transparency and map global PixelTransparency to Lcd.
    assert!(!PictureLook::choices_for(video::LookScope::of("snes")).contains(&PictureLook::PixelTransparency));
    assert!(!PictureLook::choices_for(video::LookScope::of("nes")).contains(&PictureLook::PixelTransparency));
    assert_eq!(PictureLook::PixelTransparency.for_system_id("snes"), PictureLook::Lcd);
    assert_eq!(PictureLook::PixelTransparency.for_system_id("gb"), PictureLook::PixelTransparency);
    assert_eq!(PictureLook::PixelTransparency.for_system_id("gbc"), PictureLook::PixelTransparency);
    assert_eq!(PictureLook::PixelTransparency.for_system_id("gba"), PictureLook::PixelTransparency);

    // 2. End-to-end on GB, GBC and GBA: selecting Pixel Transparency in the pause menu updates real framebuffer pixels
    //    with distinct per-system reflective backing profiles and persists per system.
    let mut shots = Vec::new();
    for (sys, expected_steps_from_clean) in [("gb", 3usize), ("gbc", 3usize), ("gba", 4usize)] {
        let req = Request { system: sys.into(), ..card.req() };
        let s = play::open(&req, &card.sd, &card.data).unwrap();
        let fb = Framebuffer::file(&card.sd.join(format!("fb-{sys}")), 752, 560, 3, false).unwrap();
        let mut p = Player::new(s, fb, 750, 560, Default::default(), "Handheld", &card.data);
        assert_eq!((p.prefs.fit, p.prefs.look), (Fit::Aspect, PictureLook::Clean), "{sys}");
        p.frame(A);
        let clean_fb = p.fb.shown_picture();
        p.open_pause();
        for _ in 0..4 {
            p.pause_key(Key::Down);
        }
        for _ in 0..expected_steps_from_clean {
            p.pause_key(Key::Right);
        }
        assert_eq!(p.prefs.look, PictureLook::PixelTransparency, "{sys}: expected Pixel Transparency after {expected_steps_from_clean} steps");
        p.resume();
        let pt_fb = p.fb.shown_picture();
        assert_ne!(pt_fb, clean_fb, "{sys}: Pixel Transparency must visibly transform framebuffer pixels");
        shots.push(pt_fb);
        drop(p);
        let loaded = super::Prefs::load_for(&card.data, sys);
        assert_eq!(loaded.look, PictureLook::PixelTransparency, "{sys}: Pixel Transparency must persist");
    }
    assert_ne!(shots[0], shots[1], "GB and GBC must use distinct reflective backing profiles");
    assert_ne!(shots[1], shots[2], "GBC and GBA must produce distinct output (backing + GBA LCD colours)");

    // The full Look row in every language and type size on both panels.
    let status = super::menu::Status {
        battery: Some(crate::battery::Charge { percent: 76, charging: false }),
        clock: "14:55".into(),
        brightness: Some(6),
    };
    for lang in crate::words::CHOICES.into_iter().flatten() {
        let _ll = pocket_ui::i18n::for_this_thread(lang);
        let name = PictureLook::PixelTransparency.name();
        assert_eq!(crate::words::t(name) == name, lang == Lang::En, "{lang:?}");
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    let mut set = Settings::default();
                    (set.style, set.text_size, set.colours) = (style, size, Colours::Cocoa);
                    let mut look = super::menu::Look::new(w, h, set);
                    let pal = Colours::Cocoa.palette();
                    let mut pause = super::menu::Pause::new(vec![]);
                    pause.view = View::Main(4); // Look row highlighted
                    let mut buf = vec![pal.void; (w * h) as usize];
                    let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
                    super::menu::paint(&mut look, &mut c, &pause, "Pokemon Emerald", Fit::Aspect, PictureLook::PixelTransparency, crate::core_video::PtStrength::Authentic, video::LookScope::Gba, 1, 12, &status);
                    let (wi, hi) = (w as usize, h as usize);
                    for x in 0..wi {
                        assert_eq!(buf[x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: top bleed");
                        assert_eq!(buf[(hi - 1) * wi + x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: bottom bleed");
                    }
                    for y in 0..hi {
                        assert_eq!(buf[y * wi], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: left bleed");
                        assert_eq!(buf[y * wi + wi - 1], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: right bleed");
                    }
                    if let Some(dir) = std::env::var_os("POCKET_MINI_PT_SHOTS").map(PathBuf::from) {
                        if lang == Lang::En {
                            std::fs::create_dir_all(&dir).unwrap();
                            crate::save_png(dir.join(format!("pause-pt-{w}x{h}-{style:?}-{size:?}.png")).to_str().unwrap(), &buf, w, h).unwrap();
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn render_host_pt_comparison_sheets_when_requested() {
    let Some(dir) = std::env::var_os("POCKET_MINI_PT_SHOTS").map(PathBuf::from) else { return };
    use crate::core_video::{BlitPlan, CoreLook, PixelFormat, PtProfile, ScaleMode};
    std::fs::create_dir_all(&dir).unwrap();

    let pack565 = |r: u8, g: u8, b: u8| -> [u8; 2] {
        let p = (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3);
        p.to_le_bytes()
    };

    // Build realistic synthetic scenes for GB (4-shade DMG/Pocket), GBC (vivid RPG), and GBA (bright outdoor RPG + HUD).
    let make_scene = |kind: &str, sw: usize, sh: usize| -> Vec<u8> {
        let mut bytes = Vec::with_capacity(sw * sh * 2);
        for y in 0..sh {
            for x in 0..sw {
                let (r, g, b) = match kind {
                    "gb" => {
                        // Classic bright LCD screen with crisp dark UI dialogue box at bottom, pixel-art hero & trees.
                        let in_box = y >= 102 && y < 140 && x >= 6 && x < 154;
                        let box_border = in_box && (y <= 104 || y >= 137 || x <= 8 || x >= 151);
                        let box_inner = in_box && !box_border;
                        // Simple crisp 5x7-style blocky "TEXT" bars inside the white dialogue box.
                        let text_ink = box_inner && (y >= 112 && y < 118 || y >= 124 && y < 130) && x >= 18 && x < 138 && ((x - 18) % 8 < 5) && !((x - 18) % 24 == 18);
                        // Pixel-art character silhouette (dark outline + mid-grey body) on bright ground.
                        let dx = x as i32 - 78;
                        let dy = y as i32 - 58;
                        let in_hero_outline = dx.abs() <= 9 && dy.abs() <= 11 && (dx.abs() >= 7 || dy.abs() >= 9 || (dy == -3 && dx.abs() == 3));
                        let in_hero_fill = dx.abs() < 7 && dy.abs() < 9;
                        // Dark pixel trees / dungeon pillars on left and right.
                        let tree = ((x >= 16 && x < 36 && y >= 22 && y < 50) || (x >= 120 && x < 142 && y >= 26 && y < 56))
                            && (((x / 2 + y / 2) % 3 != 0) || x == 16 || x == 35 || x == 120 || x == 141);
                        if box_border || text_ink || in_hero_outline {
                            (12, 18, 12)
                        } else if box_inner {
                            (252, 255, 248)
                        } else if in_hero_fill {
                            (110, 118, 104)
                        } else if tree {
                            (44, 52, 42)
                        } else if y < 18 {
                            // Top HUD strip with dark hearts/score dots on bright sky.
                            if y >= 5 && y < 13 && (x % 14 >= 3 && x % 14 < 10) && x < 84 { (16, 20, 16) } else { (248, 252, 244) }
                        } else if (x / 16 + y / 16) % 2 == 0 {
                            (236, 242, 232)
                        } else {
                            (218, 226, 212)
                        }
                    }
                    "gbc" => {
                        // Bright GBC overworld: sunny white clouds, vivid blue sky, lush grass, red roof house, white text box.
                        let in_box = y >= 104 && y < 140 && x >= 6 && x < 154;
                        let box_border = in_box && (y <= 106 || y >= 137 || x <= 8 || x >= 151);
                        let box_inner = in_box && !box_border;
                        let text_ink = box_inner && (y >= 114 && y < 120 || y >= 125 && y < 131) && x >= 18 && x < 134 && ((x - 18) % 7 < 4);
                        let roof = y >= 32 && y < 54 && x >= 24 && x < 72 && (y - 32) as i32 + (x as i32 - 48).abs() < 34;
                        let wall = y >= 54 && y < 86 && x >= 28 && x < 68;
                        let door = y >= 66 && y < 86 && x >= 42 && x < 54;
                        let cloud = (y >= 10 && y < 22 && x >= 92 && x < 138) && ((x - 92) > 4 || y > 14);
                        let sprite_blk = (x >= 102 && x < 118 && y >= 58 && y < 78) && (x == 102 || x == 117 || y == 58 || y == 77 || (y == 65 && (x == 107 || x == 112)));
                        let sprite_body = x > 102 && x < 117 && y > 58 && y < 77;
                        if box_border || text_ink || sprite_blk {
                            (16, 16, 24)
                        } else if box_inner {
                            (255, 255, 255)
                        } else if roof {
                            (232, 48, 48)
                        } else if door {
                            (72, 44, 24)
                        } else if wall {
                            (248, 244, 224)
                        } else if sprite_body {
                            (252, 212, 48)
                        } else if y < 44 {
                            if cloud { (255, 255, 255) } else { (96, 184, 255) }
                        } else if (x / 8 + y / 8) % 2 == 0 {
                            (72, 208, 72)
                        } else {
                            (56, 184, 56)
                        }
                    }
                    _ => {
                        // GBA 240x160 bright RPG scene with classic oversaturated GBA neon grass/sky + crisp dark text & UI.
                        let in_box = y >= 114 && y < 154 && x >= 10 && x < 230;
                        let box_border = in_box && (y <= 116 || y >= 151 || x <= 12 || x >= 227);
                        let box_inner = in_box && !box_border;
                        let text_ink = box_inner && (y >= 124 && y < 131 || y >= 137 && y < 144) && x >= 24 && x < 208 && ((x - 24) % 8 < 5);
                        let castle = x >= 28 && x < 92 && y >= 36 && y < 96;
                        let window = castle && (y >= 52 && y < 68) && ((x >= 40 && x < 50) || (x >= 70 && x < 80));
                        let hero_edge = (x >= 146 && x < 166 && y >= 60 && y < 86) && (x <= 147 || x >= 164 || y <= 61 || y >= 84 || (y == 69 && (x == 152 || x == 160)));
                        let hero_body = x > 147 && x < 164 && y > 61 && y < 84;
                        let cloud = y >= 12 && y < 28 && x >= 124 && x < 204;
                        if box_border || text_ink || hero_edge || window {
                            (16, 16, 24)
                        } else if box_inner {
                            (255, 255, 255)
                        } else if hero_body {
                            if y < 74 { (255, 224, 176) } else { (32, 96, 248) }
                        } else if castle {
                            if y < 44 && (x / 8) % 2 == 0 { (248, 248, 248) } else { (216, 212, 200) }
                        } else if y < 56 {
                            if cloud { (255, 255, 255) } else { (64, 176, 255) }
                        } else if (x / 12 + y / 12) % 2 == 0 {
                            (0, 248, 48) // classic oversaturated GBA neon green -> softened by GBA LCD colour profile!
                        } else {
                            (32, 224, 64)
                        }
                    }
                };
                bytes.extend_from_slice(&pack565(r, g, b));
            }
        }
        bytes
    };

    for (sys, sw, sh, aspect, profile, gba_lcd) in [
        ("gb", 160u32, 144u32, 10.0 / 9.0, PtProfile::Gb, false),
        ("gbc", 160, 144, 10.0 / 9.0, PtProfile::Gbc, false),
        ("gba", 240, 160, 1.5, PtProfile::Gba, true),
    ] {
        let src = make_scene(sys, sw as usize, sh as usize);
        for (pw, ph, panel) in [(750u32, 560u32, "750x560"), (640, 480, "640x480")] {
            let p_clean = BlitPlan::prepare(sw, sh, aspect, pw, ph, ScaleMode::Aspect, CoreLook::Clean, false);
            let p_pt = BlitPlan::prepare(sw, sh, aspect, pw, ph, ScaleMode::Aspect, CoreLook::PixelTransparency(profile, crate::core_video::PtStrength::Authentic), gba_lcd);
            let mut clean = vec![crate::core_video::BLACK; (pw * ph) as usize];
            let mut pt = vec![crate::core_video::BLACK; (pw * ph) as usize];
            p_clean.blit_to_xrgb8888(&src, sw as usize * 2, PixelFormat::Rgb565, &mut clean, pw as usize);
            p_pt.blit_to_xrgb8888(&src, sw as usize * 2, PixelFormat::Rgb565, &mut pt, pw as usize);
            crate::save_png(dir.join(format!("{sys}-{panel}-clean.png")).to_str().unwrap(), &clean, pw, ph).unwrap();
            crate::save_png(dir.join(format!("{sys}-{panel}-pt.png")).to_str().unwrap(), &pt, pw, ph).unwrap();
            // Side-by-side comparison sheet (Clean left | Pixel Transparency right).
            let mut sbs = vec![crate::core_video::BLACK; (pw * 2 * ph) as usize];
            for y in 0..ph as usize {
                sbs[y * (pw as usize * 2)..y * (pw as usize * 2) + pw as usize].copy_from_slice(&clean[y * pw as usize..(y + 1) * pw as usize]);
                sbs[y * (pw as usize * 2) + pw as usize..(y + 1) * (pw as usize * 2)].copy_from_slice(&pt[y * pw as usize..(y + 1) * pw as usize]);
            }
            crate::save_png(dir.join(format!("{sys}-{panel}-compare.png")).to_str().unwrap(), &sbs, pw * 2, ph).unwrap();
            // 2x nearest zoom crop of the sprite + dialogue box region on 750x560 so drop shadows, grain & grid are crystal clear.
            if pw == 750 {
                let (cx, cy, cw, ch) = (200usize, 180usize, 320usize, 340usize);
                let mut zoom = vec![crate::core_video::BLACK; (cw * 2 * 2) * (ch * 2)];
                let zw = cw * 4;
                for y in 0..ch * 2 {
                    for x in 0..cw * 2 {
                        let px_c = clean[(cy + y / 2) * pw as usize + (cx + x / 2)];
                        let px_p = pt[(cy + y / 2) * pw as usize + (cx + x / 2)];
                        zoom[y * zw + x] = px_c;
                        zoom[y * zw + cw * 2 + x] = px_p;
                    }
                }
                crate::save_png(dir.join(format!("{sys}-{panel}-zoom2x.png")).to_str().unwrap(), &zoom, zw as u32, (ch * 2) as u32).unwrap();
            }
        }
    }
}

#[test]
fn gba_clock_follows_gameplay_through_pause_resume_and_exit() {
    use std::fs;
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("gba-clock", b"R\x04");
    let policy = card.sd.join("cpufreq");
    fs::create_dir(&policy).unwrap();
    let min = policy.join("scaling_min_freq");
    let max = policy.join("scaling_max_freq");
    let gov = policy.join("scaling_governor");
    fs::write(&min, "400000\n").unwrap();
    fs::write(&max, "1200000\n").unwrap();
    fs::write(&gov, "ondemand\n").unwrap();
    let floor = || fs::read_to_string(&min).unwrap();
    let governor = || fs::read_to_string(&gov).unwrap();
    let start = |system: &str| {
        let req = Request { system: system.into(), ..card.req() };
        let s = play::open(&req, &card.sd, &card.data).unwrap();
        let fb = Framebuffer::file(&card.sd.join("fb"), 640, 480, 3, false).unwrap();
        Player::with_clock(s, fb, 640, 480, Default::default(), "Game", &card.data, super::clock::GameClock::at(&policy))
    };
    super::Prefs { look: PictureLook::PixelTransparency, ..Default::default() }.save(&card.data);
    for sys in ["gb", "gbc", "snes"] {
        let mut player = start(sys);
        player.frame(A);
        assert_eq!(floor(), "400000\n", "{sys}");
        assert_eq!(governor(), "ondemand\n");
    }
    let mut p = start("gba");
    p.frame(A);
    assert_eq!(floor(), "1200000\n", "GBA gameplay must hold the policy ceiling");
    assert_eq!(governor(), "ondemand\n");
    p.open_pause();
    assert_eq!(floor(), "400000\n", "opening the menu must release the clock");
    for _ in 0..4 {
        p.pause_key(Key::Down);
    }
    p.pause_key(Key::Left);
    assert_eq!(p.prefs.look, PictureLook::LcdGba);
    p.pause_key(Key::B);
    assert!(p.pause.is_none());
    assert_eq!(floor(), "400000\n");
    p.open_pause();
    for _ in 0..4 {
        p.pause_key(Key::Down);
    }
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.look, PictureLook::PixelTransparency);
    assert_eq!(floor(), "400000\n", "a menu preview is still paused");
    fs::write(&min, "600000\n").unwrap();
    p.pause_key(Key::B);
    assert_eq!(floor(), "1200000\n");
    p.finish();
    assert_eq!(floor(), "600000\n", "restore the value from the latest resume");
    for abort in [false, true] {
        let p = start("gba");
        assert_eq!(floor(), "1200000\n");
        if abort { p.abort(); } else { drop(p); }
        assert_eq!(floor(), "600000\n");
    }
    assert_eq!(fs::read_to_string(&max).unwrap(), "1200000\n");

    fs::remove_file(&min).unwrap();
    let mut p = start("gba");
    assert_eq!(governor(), "performance\n");
    p.open_pause();
    assert_eq!(governor(), "ondemand\n");
    p.resume();
    assert_eq!(governor(), "performance\n");
    drop(p);
    assert_eq!(governor(), "ondemand\n");
    assert!(!min.exists());
    // A readable but write-protected policy must fail softly.
    fs::write(&min, "400000\n").unwrap();
    for file in [&min, &gov] {
        let mut permissions = fs::metadata(file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(file, permissions).unwrap();
    }
    let mut p = start("gba");
    p.frame(A);
    assert!(p.seen_picture, "no writable policy must still allow play");
}

#[test]
fn pt_strength_pause_menu_live_preview_per_system_persistence_and_legacy_prefs() {
    use crate::core_video::PtStrength;
    use crate::settings::{Colours, Settings, Style, TextSize};
    use pocket_ui::i18n::Lang;
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let card = Card::new("pt-strength-e2e", b"R\x04");
    let data = &card.data;

    // 1. Legacy 0.12.1 player.json without any `pt_strength` fields must load cleanly as Authentic.
    let legacy_json = r#"{"fit":"Aspect","look":"PixelTransparency","speed":2,"rewind":true,"auto_resume":true,"systems":{"gba":{"look":"PixelTransparency"},"gb":{"fit":"Integer"}}}"#;
    std::fs::write(data.join("player.json"), legacy_json).unwrap();
    assert_eq!(super::Prefs::load(data).pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load_for(data, "gba").pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load_for(data, "gb").pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load_for(data, "gb").fit, Fit::Integer);

    // 2. Pause menu hides Strength when Pixel Transparency is inactive (or on TV consoles) and shows it right under Look when active.
    assert_eq!(super::menu::items_for(PictureLook::Clean, video::LookScope::Gba).len(), 9);
    assert_eq!(super::menu::items_for(PictureLook::PixelTransparency, video::LookScope::Standard).len(), 9);
    let pt_items = super::menu::items_for(PictureLook::PixelTransparency, video::LookScope::Gba);
    assert_eq!(pt_items.len(), 10);
    assert_eq!(pt_items[4], super::menu::Item::Look);
    assert_eq!(pt_items[5], super::menu::Item::PtStrength);

    // 3. End-to-end live preview in pause menu and per-system persistence on GBA.
    let req = Request { system: "gba".into(), ..card.req() };
    let s = play::open(&req, &card.sd, data).unwrap();
    let fb = Framebuffer::file(&card.sd.join("fb-gba-strength"), 752, 560, 3, false).unwrap();
    let mut p = Player::new(s, fb, 750, 560, Default::default(), "Advance Wars", data);
    assert_eq!(p.prefs.look, PictureLook::PixelTransparency);
    assert_eq!(p.prefs.pt_strength, PtStrength::Authentic);
    p.frame(A);
    let auth_play_fb = p.fb.shown_picture();

    p.open_pause();
    for _ in 0..5 {
        p.pause_key(Key::Down);
    }
    let pause_auth_fb = p.fb.shown_picture();
    p.pause_key(Key::Left);
    assert_eq!(p.prefs.pt_strength, PtStrength::Subtle);
    let pause_subtle_fb = p.fb.shown_picture();
    assert_ne!(pause_subtle_fb, pause_auth_fb, "changing Strength to Subtle must live-update pause preview");
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.pt_strength, PtStrength::Authentic);
    p.pause_key(Key::Right);
    assert_eq!(p.prefs.pt_strength, PtStrength::Strong);
    let pause_strong_fb = p.fb.shown_picture();
    assert_ne!(pause_strong_fb, pause_auth_fb, "changing Strength to Strong must live-update pause preview");
    assert_ne!(pause_strong_fb, pause_subtle_fb, "Strong and Subtle pause previews must differ");

    // Pick Subtle for GBA and resume: gameplay pixels change and persist per system.
    p.pause_key(Key::Left);
    p.pause_key(Key::Left);
    assert_eq!(p.prefs.pt_strength, PtStrength::Subtle);
    p.resume();
    let subtle_play_fb = p.fb.shown_picture();
    assert_ne!(subtle_play_fb, auth_play_fb, "Subtle gameplay pixels must differ from Authentic");
    drop(p);

    // Per-system isolation: GBA is Subtle while GB, GBC and global default stay Authentic.
    assert_eq!(super::Prefs::load_for(data, "gba").pt_strength, PtStrength::Subtle);
    assert_eq!(super::Prefs::load_for(data, "gb").pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load_for(data, "gbc").pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load(data).pt_strength, PtStrength::Authentic);

    // Saving Strong for GB leaves GBA at Subtle and GBC at Authentic.
    let mut gb = super::Prefs::load_for(data, "gb");
    gb.pt_strength = PtStrength::Strong;
    gb.save_for(data, "gb");
    assert_eq!(super::Prefs::load_for(data, "gb").pt_strength, PtStrength::Strong);
    assert_eq!(super::Prefs::load_for(data, "gba").pt_strength, PtStrength::Subtle);
    assert_eq!(super::Prefs::load_for(data, "gbc").pt_strength, PtStrength::Authentic);
    assert_eq!(super::Prefs::load(data).pt_strength, PtStrength::Authentic);

    // 4. All 6 languages x both panels x Retro/Barlow x Normal/Large with Strength row and where_line: zero bleed.
    let status = super::menu::Status {
        battery: Some(crate::battery::Charge { percent: 81, charging: false }),
        clock: "14:55".into(),
        brightness: Some(6),
    };
    for lang in crate::words::CHOICES.into_iter().flatten() {
        let _ll = pocket_ui::i18n::for_this_thread(lang);
        for key in ["Strength", "Subtle", "Authentic", "Strong"] {
            assert_eq!(crate::words::t(key) == key, lang == Lang::En, "{lang:?}: {key}");
        }
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    let mut set = Settings::default();
                    (set.style, set.text_size, set.colours) = (style, size, Colours::Cocoa);
                    let mut look = super::menu::Look::new(w, h, set);
                    let pal = Colours::Cocoa.palette();
                    let mut pause = super::menu::Pause::new(vec![]);
                    pause.view = View::Main(5); // Strength row highlighted
                    pause.where_line = Some("Mission 7: Blue Moon Bay".into());
                    let mut buf = vec![pal.void; (w * h) as usize];
                    let mut c = pocket_ui::gfx::Canvas::new(&mut buf, w, h);
                    super::menu::paint(
                        &mut look,
                        &mut c,
                        &pause,
                        "Advance Wars",
                        Fit::Aspect,
                        PictureLook::PixelTransparency,
                        PtStrength::Subtle,
                        video::LookScope::Gba,
                        1,
                        12,
                        &status,
                    );
                    let (wi, hi) = (w as usize, h as usize);
                    for x in 0..wi {
                        assert_eq!(buf[x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: top bleed");
                        assert_eq!(buf[(hi - 1) * wi + x], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: bottom bleed");
                    }
                    for y in 0..hi {
                        assert_eq!(buf[y * wi], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: left bleed");
                        assert_eq!(buf[y * wi + wi - 1], pal.void, "{lang:?} {w}x{h} {style:?} {size:?}: right bleed");
                    }
                    if let Some(dir) = std::env::var_os("POCKET_MINI_PT_SHOTS").map(PathBuf::from) {
                        if lang == Lang::En || (lang == Lang::De && w == 640 && style == Style::Retro && size == TextSize::Large) {
                            std::fs::create_dir_all(&dir).unwrap();
                            let code = if lang == Lang::De { "de" } else { "en" };
                            crate::save_png(
                                dir.join(format!("pause-pt-strength-{code}-{w}x{h}-{style:?}-{size:?}.png")).to_str().unwrap(),
                                &buf,
                                w,
                                h,
                            )
                            .unwrap();
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn render_host_pt_strength_comparison_sheets_when_requested() {
    let Some(dir) = std::env::var_os("POCKET_MINI_PT_SHOTS").map(PathBuf::from) else { return };
    use crate::core_video::{BlitPlan, CoreLook, PixelFormat, PtProfile, PtStrength, ScaleMode};
    std::fs::create_dir_all(&dir).unwrap();

    let pack565 = |r: u8, g: u8, b: u8| -> [u8; 2] {
        let p = (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3);
        p.to_le_bytes()
    };

    // Advance Wars style vivid tactical map + unit sprite + bright white HUD box (240x160 GBA).
    let (sw, sh) = (240usize, 160usize);
    let mut gba_src = Vec::with_capacity(sw * sh * 2);
    for y in 0..sh {
        for x in 0..sw {
            let hud_border = (y == 116 || y == 151) && (12..228).contains(&x) || (x == 12 || x == 227) && (116..152).contains(&y);
            let hud_inner = (13..227).contains(&x) && (117..151).contains(&y);
            let hud_text = hud_inner && (y == 128 || y == 138) && x > 22 && x < 210 && ((x - 20) % 7 < 4);
            let tank_edge = ((x == 72 || x == 104) && (56..88).contains(&y)) || ((y == 56 || y == 87) && (72..105).contains(&x));
            let tank_body = (73..104).contains(&x) && (57..87).contains(&y);
            let blue_unit = (144..172).contains(&x) && (58..84).contains(&y);
            let road = (y >= 92 && y < 108) || (x >= 116 && x < 132 && y < 112);
            let (r, g, b) = if hud_border || hud_text || tank_edge {
                (16, 16, 24)
            } else if hud_inner {
                (255, 255, 255)
            } else if tank_body {
                if y < 68 { (248, 56, 40) } else { (224, 32, 24) }
            } else if blue_unit {
                (40, 112, 248)
            } else if road {
                (232, 224, 196)
            } else if y < 38 {
                (64, 176, 255)
            } else if ((x / 16) + (y / 16)) % 2 == 0 {
                (16, 236, 48)
            } else {
                (48, 208, 64)
            };
            gba_src.extend_from_slice(&pack565(r, g, b));
        }
    }

    let (pw, ph) = (750u32, 560u32);
    let mut rendered = Vec::new();
    for strength in PtStrength::ALL {
        let plan = BlitPlan::prepare(sw as u32, sh as u32, 1.5, pw, ph, ScaleMode::Aspect, CoreLook::PixelTransparency(PtProfile::Gba, strength), true);
        let mut buf = vec![crate::core_video::BLACK; (pw * ph) as usize];
        plan.blit_to_xrgb8888(&gba_src, sw * 2, PixelFormat::Rgb565, &mut buf, pw as usize);
        crate::save_png(
            dir.join(format!("gba-750x560-pt-{}.png", strength.name().to_ascii_lowercase())).to_str().unwrap(),
            &buf,
            pw,
            ph,
        )
        .unwrap();
        rendered.push(buf);
    }

    // 3-panel triptych: Subtle | Authentic | Strong
    let mut triptych = vec![crate::core_video::BLACK; (pw * 3 * ph) as usize];
    for y in 0..ph as usize {
        for (idx, buf) in rendered.iter().enumerate() {
            let dst_off = y * (pw as usize * 3) + idx * pw as usize;
            let src_off = y * pw as usize;
            triptych[dst_off..dst_off + pw as usize].copy_from_slice(&buf[src_off..src_off + pw as usize]);
        }
    }
    crate::save_png(dir.join("gba-750x560-pt-strength-triptych.png").to_str().unwrap(), &triptych, pw * 3, ph).unwrap();
}
