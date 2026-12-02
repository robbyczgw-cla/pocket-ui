//! Settings > System > Cartridge mode (off unless switched on): a games card in the second slot that holds exactly one
//! game is played like a cartridge. The Pocket starts that game at power on (from its moment when it has one, the normal
//! start's `frozen::at_launch`), and quitting it saves and powers the Pocket off. The idea came from a player on Reddit.
//!
//! Off by default: the second card is also where players try a first game (docs/user/copy-games.md: "copy your games
//! in"), and a Pocket that suddenly starts that game and switches off at Quit would surprise them.
//!
//! The ways out: a button held while pocket-ui starts (`button_held`) shows the shelf; HOME in the game has a
//! "Shelf" row that quits to the shelf and keeps the Pocket on (`app_cartridge`).
//!
//! Where it applies: the ROCKNIX handhelds with a second slot (`device::has_second_card_slot`: the H700 family, the R36S,
//! the RK3566 rows with TF2). Not on Android (one storage, no power off of ours), not in the dArkOS port (it sees only
//! the card it runs from, so there is no "other" card, and dArkOS owns the power off: `darkos::LEAVES_OUT`), not on the
//! Brick (one slot).
//!
//! The rules are `decide`, a plain function of what the start found, so each is a test.

use std::path::{Path, PathBuf};

use crate::library::System;

/// Where ROCKNIX binds the games card's `roms` (`games_card`); the library reads its games there.
pub const ROMS: &str = "/storage/roms";
/// The first card's own `roms` while a games card is bound over it (`library::other_folders`).
pub const FIRST_CARD: &str = "/storage/games-internal";

/// The folders whose games are on the games card, from the text of `/proc/mounts`: ROCKNIX's bound card (also seen at
/// its mount point) unless the "card" is the RG28XX's GAMES drive on the first card (`card_health::games_drive`), and a
/// card mounted as it is (ArkOS-style folders at its top, `library::games_card_root`).
pub fn card_roots(mounts: &str, exists: impl Fn(&Path) -> bool, games_drive: bool, card_root: Option<PathBuf>) -> Vec<PathBuf> {
    // A card mounted as it is: `games-card.sh` binds the first card's roms over /storage/roms then, so only its top counts.
    if let Some(top) = card_root {
        return vec![top];
    }
    if !games_drive && matches!(crate::games_card::card_of(mounts, exists), crate::games_card::Card::In(_)) {
        return vec![PathBuf::from(ROMS), PathBuf::from(crate::games_card::MOUNT)];
    }
    Vec::new()
}

/// The games card's roots on this Pocket now.
pub fn card_roots_now() -> Vec<PathBuf> {
    let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    card_roots(&mounts, |p| p.exists(), crate::card_health::games_drive(), crate::library::games_card_root())
}

/// The start reads the folders, not the cache of the last list (`library_cache::start_fresh`): cartridge mode is on and
/// a games card is in. A few hundred milliseconds more, for those players only.
pub fn fresh_list_at_start(data_dir: &Path) -> bool {
    crate::settings::cartridge(data_dir) && !card_roots_now().is_empty()
}

/// The one game on the games card: its system as it starts (`System::own_id`), its name and file. None when the card
/// holds no game or more than one (a game of several discs is one entry of the shelf, so one game).
pub fn lone_game(systems: &[System], roots: &[PathBuf]) -> Option<(String, String, PathBuf)> {
    lone_game_besides(systems, roots, &std::collections::HashSet::new())
}

/// [`lone_game`] with the games hidden from the shelf (`library_meta::hidden_paths`; the shelf's list leaves them out):
/// a card with a hidden game beside the one shown holds two games, no cartridge (Sol review 30.11.).
pub fn lone_game_besides(systems: &[System], roots: &[PathBuf], hidden: &std::collections::HashSet<PathBuf>) -> Option<(String, String, PathBuf)> {
    if roots.is_empty() {
        return None;
    }
    let on_card = |p: &Path| roots.iter().any(|r| p.starts_with(r)) && !p.starts_with(FIRST_CARD);
    if hidden.iter().any(|p| on_card(p)) {
        return None;
    }
    let mut found = systems.iter().flat_map(|s| s.games.iter().map(move |g| (s, g))).filter(|(_, g)| on_card(&g.path));
    let (s, g) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    Some((s.own_id(&g.path).to_string(), g.name.clone(), g.path.clone()))
}

/// What the start found.
pub struct Facts<'a> {
    /// Settings > System > Cartridge mode.
    pub setting: bool,
    /// The first-start setup is done (it runs instead).
    pub onboarded: bool,
    /// pocket-ui's first start in this boot (`on_start::first_start_this_boot`): a start after a crash or an update
    /// shows the shelf.
    pub first_start_this_boot: bool,
    /// A crash or unclean shutdown notice is waiting: a game that froze the Pocket isn't started straight into again.
    pub crash_notice: bool,
    /// A button is held while pocket-ui starts: the player asks for the shelf.
    pub held: bool,
    /// `lone_game`'s file.
    pub game: Option<&'a Path>,
    /// How the game started last ended (`on_start::last_game`).
    pub last_game: Option<&'a crate::on_start::LastGame>,
}

pub fn decide(f: &Facts) -> Result<(), &'static str> {
    if !f.setting {
        return Err("cartridge mode is off");
    }
    if !f.onboarded {
        return Err("the first-start setup runs");
    }
    if !f.first_start_this_boot {
        return Err("pocket-ui was started before in this boot");
    }
    if f.crash_notice {
        return Err("the last run ended in a crash or without a clean shutdown");
    }
    if f.held {
        return Err("a button was held at the start");
    }
    let Some(game) = f.game else { return Err("no games card with exactly one game") };
    match f.last_game {
        Some(l) if l.path == game && l.ended == crate::on_start::Ended::Failed => Err("the game ended with an error last time"),
        Some(l) if l.path == game && l.ended == crate::on_start::Ended::Playing => Err("the game was still running when pocket-ui ended"),
        _ => Ok(()),
    }
}

/// `POCKETUI_CARTRIDGE_HELD=1` stands in for a held button (journeys, the virtual device).
pub const HELD_ENV: &str = "POCKETUI_CARTRIDGE_HELD";

/// Whether a controller button is held down right now: any face, shoulder, SELECT, START or D-pad button of any
/// controller (the volume and power keys don't count). Asked once, at the start; it reads the keys' state from each
/// input device (`EVIOCGKEY`), so a button held since before pocket-ui opened the device counts too, where no event came.
pub fn button_held() -> bool {
    if let Ok(v) = std::env::var(HELD_ENV) {
        return v == "1";
    }
    #[cfg(target_os = "linux")]
    {
        // A D-pad that reports as a hat (8BitDo and other pads, `pad`): held off centre counts too (Sol review 30.11.).
        evdev::enumerate().any(|(_, d)| {
            d.get_key_state().is_ok_and(|keys| keys.iter().any(|k| is_button(k.code())))
                || d.get_abs_state().is_ok_and(|abs| HATS.iter().any(|&a| abs.get(usize::from(a)).is_some_and(|i| i.value != 0)))
        })
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// ABS_HAT0X..ABS_HAT3Y: D-pads that report as hats.
#[cfg(target_os = "linux")]
const HATS: [u16; 8] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17];

/// A gamepad button's code: BTN_SOUTH..BTN_THUMBR, the D-pad's BTN_DPAD_*, the extra BTN_TRIGGER_HAPPY* some
/// handhelds' pads use for their D-pad or HOME, and the keys `pad` reads as HOME or BACK: KEY_F1 (InputPlumber's
/// keyboard, the RK3566 F key), KEY_HOME and BTN_BACK.
pub fn is_button(code: u16) -> bool {
    matches!(code, 0x130..=0x13e | 0x220..=0x223 | 0x2c0..=0x2e7 | 59 | 102 | 0x116)
}

/// The cartridge game's start, for the log: which game, or why the shelf.
pub fn log_line(decision: Result<(), &str>, game: Option<&Path>) -> String {
    match (decision, game) {
        (Ok(()), Some(g)) => format!("cartridge mode: starting {}", g.display()),
        (Err(why), _) => format!("cartridge mode: the shelf, {why}"),
        (Ok(()), None) => "cartridge mode: the shelf, no game".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Game;
    use crate::on_start::{Ended, LastGame};

    fn system(name: &str, paths: &[&str]) -> System {
        System {
            name: name.into(),
            fullname: name.into(),
            emulator: None,
            core: None,
            emulators: vec![],
            games: paths.iter().map(|p| Game { name: Path::new(p).file_stem().unwrap().to_string_lossy().into(), path: PathBuf::from(p) }).collect(),
            parts: vec![],
        }
    }

    const CARD: &str = "/dev/mmcblk0p2 /storage ext4 rw 0 0\n/dev/mmcblk1p1 /storage/games-external exfat rw 0 0\n/dev/mmcblk1p1 /storage/roms exfat rw 0 0\n";

    fn roots() -> Vec<PathBuf> {
        card_roots(CARD, |_| true, false, None)
    }

    #[test]
    fn one_game_on_the_games_card_is_the_cartridge_whatever_the_first_card_holds() {
        let systems = [
            system("gba", &["/storage/roms/gba/Golden Sun.gba"]),
            system("snes", &["/storage/games-internal/roms/snes/Super Metroid.sfc", "/storage/games-internal/roms/snes/F-Zero.sfc"]),
        ];
        assert_eq!(lone_game(&systems, &roots()), Some(("gba".into(), "Golden Sun".into(), PathBuf::from("/storage/roms/gba/Golden Sun.gba"))));
    }

    #[test]
    fn two_games_or_none_on_the_card_is_no_cartridge() {
        let two = [system("gba", &["/storage/roms/gba/A.gba"]), system("gb", &["/storage/roms/gb/B.gb"])];
        assert_eq!(lone_game(&two, &roots()), None, "two systems, one game each");
        let none = [system("snes", &["/storage/games-internal/roms/snes/F-Zero.sfc"])];
        assert_eq!(lone_game(&none, &roots()), None, "only the first card's games");
        assert_eq!(lone_game(&[], &roots()), None);
    }

    /// Sol review 30.11.: the shelf's list leaves hidden games out, so a card with one shown and one hidden game looked
    /// like a cartridge, and its Quit powered off.
    #[test]
    fn a_game_hidden_from_the_shelf_still_counts_on_the_card() {
        let shown = [system("gba", &["/storage/roms/gba/Golden Sun.gba"])];
        let hidden: std::collections::HashSet<PathBuf> = [PathBuf::from("/storage/roms/gb/Tetris.gb")].into();
        assert_eq!(lone_game_besides(&shown, &roots(), &hidden), None, "two games on the card, one of them hidden");
        let elsewhere: std::collections::HashSet<PathBuf> = [PathBuf::from("/storage/games-internal/roms/gb/Tetris.gb")].into();
        assert_eq!(lone_game_besides(&shown, &roots(), &elsewhere).map(|g| g.1), Some("Golden Sun".into()), "a hidden game on the first card doesn't count");
    }

    #[test]
    fn no_card_no_cartridge_even_with_one_game_on_the_pocket() {
        // One game in /storage/roms of the first card: that is the Pocket's own card, not a cartridge.
        let one = [system("gba", &["/storage/roms/gba/Golden Sun.gba"])];
        let no_card = card_roots("/dev/mmcblk0p2 /storage ext4 rw 0 0\n", |_| true, false, None);
        assert!(no_card.is_empty());
        assert_eq!(lone_game(&one, &no_card), None);
        // Pulled out: the dead mount stays, its device is gone.
        assert!(card_roots(CARD, |_| false, false, None).is_empty());
        // The RG28XX's GAMES drive sits on the same mount point and is the first card's.
        assert!(card_roots(CARD, |_| true, true, None).is_empty());
    }

    #[test]
    fn a_card_mounted_as_it_is_counts_from_its_top() {
        let top = PathBuf::from("/storage/games-external");
        // Mounted on the same point as ROCKNIX's card, with the first card's roms bound over /storage/roms (Sol review P2):
        // only the card's top counts, never /storage/roms.
        let r = card_roots(CARD, |_| true, false, Some(top.clone()));
        assert_eq!(r, vec![top]);
        let systems = [system("gba", &["/storage/games-external/gba/Golden Sun.gba"]), system("snes", &["/storage/roms/snes/F-Zero.sfc"])];
        assert_eq!(lone_game(&systems, &r).map(|g| g.1), Some("Golden Sun".into()));
        // No game the library knows on that card, one on the first card: no cartridge.
        assert_eq!(lone_game(&[system("snes", &["/storage/roms/snes/F-Zero.sfc"])], &r), None);
    }

    fn facts<'a>(game: &'a Path, last: Option<&'a LastGame>) -> Facts<'a> {
        Facts { setting: true, onboarded: true, first_start_this_boot: true, crash_notice: false, held: false, game: Some(game), last_game: last }
    }

    #[test]
    fn the_lone_game_starts_and_each_reason_against_it_shows_the_shelf() {
        let g = Path::new("/storage/roms/gba/Golden Sun.gba");
        assert_eq!(decide(&facts(g, None)), Ok(()), "no record yet: a new cartridge");
        let other = LastGame { path: "/storage/roms/snes/F-Zero.sfc".into(), ended: Ended::Failed };
        assert_eq!(decide(&facts(g, Some(&other))), Ok(()), "another game's end doesn't count");
        let ok = LastGame { path: g.into(), ended: Ended::Ok };
        assert_eq!(decide(&facts(g, Some(&ok))), Ok(()));
        let (failed, running) = (LastGame { path: g.into(), ended: Ended::Failed }, LastGame { path: g.into(), ended: Ended::Playing });
        let against: [(Facts, &str); 8] = [
            (Facts { setting: false, ..facts(g, None) }, "off"),
            (Facts { onboarded: false, ..facts(g, None) }, "setup"),
            (Facts { first_start_this_boot: false, ..facts(g, None) }, "started before"),
            (Facts { crash_notice: true, ..facts(g, None) }, "crash"),
            (Facts { held: true, ..facts(g, None) }, "held"),
            (Facts { game: None, ..facts(g, None) }, "no game"),
            (facts(g, Some(&failed)), "failed"),
            (facts(g, Some(&running)), "still running"),
        ];
        for (f, why) in against {
            assert!(decide(&f).is_err(), "{why}: the shelf");
        }
    }

    #[test]
    fn buttons_count_and_volume_and_power_keys_do_not() {
        for b in [0x130u16, 0x131, 0x13a, 0x13b, 0x220, 0x223, 0x2c0, 59, 102, 0x116] {
            assert!(is_button(b), "{b:#x}");
        }
        // KEY_VOLUMEDOWN, KEY_VOLUMEUP, KEY_POWER: pressed to wake or turn on, never a wish for the shelf.
        for k in [114u16, 115, 116] {
            assert!(!is_button(k), "{k}");
        }
    }
}
