//! Part of the pocket-ui binary: which emulator plays a game (`pocket_ui::emu_choice`) and the "Runs on" page
//! (`pocket_ui::emu_choice_page`).
//!
//! * `resolve_runner` is the launch path's choice (`App::route`, main.rs): pocket-core's core for the system, whether
//!   it takes the file, `fallback.json`, then system.cfg's choices from the cache `emu_choice::preload` filled at start.
//!   A map lookup and a few string compares: nothing is read from the card when a game starts.
//! * The page opens with START on a game's card or a console page, and from the pause menu (Options). Opening it reads
//!   system.cfg and ROCKNIX's shipped copy (two small files) and checks which emulators are installed (a stat each);
//!   saving writes on a thread (`emu_choice::write_in_background`) and updates the cache at once.

use std::path::{Path, PathBuf};
use std::time::Instant;

use pocket_ui::emu_choice::{self, Cfg, Resolved, Runner};
use pocket_ui::emu_choice_page::{Action, EmuChoicePage, Mode, OtherStart, Row, Subject};
use pocket_ui::gfx::Canvas;
use pocket_ui::hostsys;
use pocket_ui::library::System;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, MainItem, Page, CANCEL, CONFIRM, host_bin, HOST_CORES, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// Where the page was opened from, so B goes back there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opener {
    /// A game's card or a console page: they stay open under the page.
    Shelf,
    /// The pause menu: back to Options (pocket-core) or its main page.
    Menu,
    /// Settings › Games › Emulators (`app_emulators`): the list stays open under the page.
    Settings,
}

#[derive(Default)]
pub(crate) struct EmuChoiceUi {
    pub(crate) page: Option<(EmuChoicePage, Opener)>,
    /// Counts the pages opened: a Brick write's answer comes back with the number of the page that saved
    /// (`emu_choice_written`), so a late "Not saved." lands on that page only.
    pub(crate) opened: u64,
    /// The core Android's download fetches (`phone_download`): its news goes to a page about that core only.
    pub(crate) download: Option<String>,
}

impl EmuChoiceUi {
    /// A Brick write failed for the page numbered `serial`: that page, if it is still the open one, says "Not saved.". Another
    /// page opened since (another console, the same one again from the card) is not marked. True when marked.
    #[cfg_attr(not(feature = "brick"), allow(dead_code))]
    /// That page also stands on what the file says again (`file`, read only then), so Save changes writes the choice
    /// again instead of finding it already saved.
    pub(crate) fn mark_not_saved(&mut self, serial: u64, file: impl FnOnce() -> Cfg) -> bool {
        if self.opened != serial {
            return false;
        }
        let Some((page, _)) = self.page.as_mut() else { return false };
        page.restore(file());
        page.note = Some("Not saved.".to_string());
        true
    }

    /// News of the download of `self.download`: to the open page only where its own player's core is that core, so a page
    /// opened for another console meanwhile is never marked installed or failed. A download that ended is
    /// forgotten. True when a page took it.
    #[cfg_attr(not(all(target_os = "android", feature = "handheld")), allow(dead_code))]
    pub(crate) fn download_news(&mut self, state: pocket_ui::emu_choice_page::Download, installed: Option<bool>) -> bool {
        let ended = installed.is_some() || matches!(state, pocket_ui::emu_choice_page::Download::Failed(_));
        let core = if ended { self.download.take() } else { self.download.clone() };
        let Some(core) = core else { return false };
        let Some((page, _)) = self.page.as_mut() else { return false };
        if page.subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_none_or(|o| o.core != core) {
            return false;
        }
        page.download_state(state, installed);
        true
    }
}

/// What `resolve_runner` and the page need besides system.cfg.
pub(crate) struct Inputs<'a> {
    pub(crate) pocket_core: Option<&'a str>,
    pub(crate) pocket_cores: &'static [&'static str],
    pub(crate) file_ok: bool,
    pub(crate) fell_back: bool,
    pub(crate) default_override: Option<(&'static str, &'static str)>,
    /// `emu_choice::Ctx::rocknix_first` (`hostsys::rocknix_first`: PSP on the R36S); off inside Kids Mode (`App::runner_inputs`).
    pub(crate) rocknix_first: bool,
}

/// What `resolve_runner` needs besides system.cfg, without the app: also on a thread (`App::core_prewarm_start`).
/// `inputs` for a game inside Kids Mode (`kids`): no `rocknix_first`, so an unset R36S PSP game plays in pocket-core.
/// Whose Runs on START on a console page opens: the shelf's, or opened from a game's card, that game's folder system
/// (`genesis` on a merged Mega Drive shelf).
pub(crate) fn console_choice_id(shelf: &System, card_game: Option<&Path>) -> String {
    card_game.map_or_else(|| shelf.name.clone(), |p| shelf.own_id(p).to_string())
}

pub(crate) fn kids_inputs(inputs: Inputs<'_>, kids: bool) -> Inputs<'_> {
    Inputs { rocknix_first: inputs.rocknix_first && !kids, ..inputs }
}

/// dArkOS's port: pocket-core plays what es_systems.cfg gives its `pocket-core` emulator, with its first core.
fn darkos_inputs<'a>(sys: &'a System, path: Option<&Path>, host_bin: bool, fell_back: bool) -> Inputs<'a> {
    Inputs {
        pocket_core: host_bin.then(|| sys.emulators.iter().find(|e| e.name == emu_choice::POCKET_CORE)
            .and_then(|e| e.cores.first()).map(String::as_str)).flatten(),
        // armGBA where the port carries it (`armgba`).
        pocket_cores: pocket_ui::armgba::pocket_cores(&sys.name, &[]),
        file_ok: path.is_none_or(|p| hostsys::hosts_file(&sys.name, p)),
        fell_back,
        default_override: None,
        rocknix_first: false,
    }
}

/// pocket-core's core for the game at `path` where nobody chose, by who made its moments; `usual`: the console's.
fn game_core<'a>(system: &str, path: Option<&Path>, usual: &'a str) -> &'a str {
    #[cfg(not(any(feature = "brick", target_os = "android")))]
    if let (Some(rom), "nds") = (path, system) {
        return pocket_ui::ds::default_for_game(pocket_ui::device::current().model, rom);
    }
    if !pocket_ui::device::darkos_port() && pocket_ui::h700_gba::is_gba(system) && pocket_ui::h700_gba::enabled() {
        return pocket_ui::h700_gba::default_core(system, path);
    }
    usual
}

/// What the console as a whole and each of `games` (`library::installed_games`: every one on the card) start with where nobody
/// chose, for Runs on: a save there must not leave one of them without its emulator (`Subject::others`). Nothing, and the
/// games not asked for, where everything the console can start with is installed. Mode 7's core is left out: it only stands in where it
/// is there (`mode7_hd::available`).
pub(crate) fn other_starts(sys: &System, games: impl FnOnce() -> Vec<PathBuf>, host_bin: bool, fell_back: impl Fn(&Path) -> bool) -> Vec<OtherStart> {
    let i = inputs_for(sys, None, host_bin, false);
    let ctx = emu_choice::Ctx {
        system: &sys.name,
        emulators: &sys.emulators,
        pocket_core: i.pocket_core,
        pocket_cores: i.pocket_cores,
        file_ok: true,
        fell_back: false,
        default_override: i.default_override,
        rocknix_first: i.rocknix_first,
    };
    if emu_choice::choices(&ctx).iter().all(|r| installed_here(r, &sys.name)) {
        return Vec::new();
    }
    let console = OtherStart { file: None, pocket_core: i.pocket_core.map(str::to_string), file_ok: true, fell_back: false };
    std::iter::once(console)
        .chain(games().iter().filter_map(|p| {
            Some(OtherStart {
                file: Some(p.file_name()?.to_str()?.to_string()),
                pocket_core: i.pocket_core.map(|usual| game_core(&sys.name, Some(p), usual).to_string()),
                // As `inputs_for`: DS games are taken as they are, except in the Brick's build.
                file_ok: (cfg!(not(feature = "brick")) && sys.name == "nds") || hostsys::hosts_file(&sys.name, p),
                fell_back: fell_back(p),
            })
        }))
        .collect()
}

#[cfg(not(feature = "brick"))]
pub(crate) fn inputs_for<'a>(sys: &'a System, path: Option<&Path>, host_bin: bool, fell_back: bool) -> Inputs<'a> {
    if sys.name=="nds" {
        return Inputs {
            // The game's own default: melonDS for a game whose newest moment is melonDS's, where DSperate became the default
            // (`ds::default_for_game`); the console's otherwise.
            pocket_core:host_bin.then(|| game_core("nds", path, pocket_ui::ds::default_core())),
            pocket_cores:pocket_ui::ds::CORES,
            file_ok:true,
            // A two-screen handheld (the RG DS Plus): ROCKNIX's DraStic first, over both screens; pocket-core's DS cores
            // stay a choice in Runs on (`hostsys::two_screens_rocknix_first`).
            fell_back,default_override:None,rocknix_first:hostsys::two_screens_rocknix_first(&sys.name, pocket_ui::device::current().model),
        };
    }
    if pocket_ui::device::darkos_port() {
        return darkos_inputs(sys, path, host_bin, fell_back);
    }
    let system = sys.name.as_str();
    let bios = hostsys::bios_dir();
    let bios = bios.as_path();
    // pocket-core opens zip and 7z files itself (`archive`, `seven_zip`): only file types its core doesn't take stay
    // with RetroArch.
    let file_ok = path.is_none_or(|path| hostsys::hosts_file(system, path));
    let pocket_core = HOST_CORES
        .iter()
        .find(|(s, _)| *s == system)
        .map(|(_, core)| *core)
        .or_else(|| hostsys::route(system, bios))
        .filter(|_| host_bin);
    // H700 class: gpSP by default, mGBA kept for a game whose moment it made; armGBA by default on a Brick run of this
    // build (`h700_gba`: `armgba_default`).
    let gba = pocket_ui::h700_gba::is_gba(system) && pocket_ui::h700_gba::enabled() && pocket_core.is_some();
    let pocket_core = pocket_core.map(|usual| game_core(system, path, usual));
    // Options → Picture → Mode 7: HD and HD widescreen start a Super Nintendo game with bsnes-hd (`mode7_hd`).
    let pocket_core = pocket_core.map(|c| mode7_core(system, path, c));
    Inputs {
        pocket_core,
        // armGBA beside them for Game Boy and Game Boy Advance where it is here (`armgba`).
        pocket_cores: pocket_ui::armgba::pocket_cores(system, if gba { pocket_ui::h700_gba::CORES } else { &[] }),
        file_ok,
        fell_back,
        // PICO-8 without the official binary: RetroArch's fake08 instead of start_pico8.sh (`hostsys`).
        default_override: hostsys::default_emulator(system, bios),
        rocknix_first: hostsys::rocknix_first(system),
    }
}

#[cfg(feature = "brick")]
pub(crate) fn inputs_for<'a>(sys: &'a System, path: Option<&Path>, host_bin: bool, fell_back: bool) -> Inputs<'a> {
    if pocket_ui::device::darkos_port() {
        return darkos_inputs(sys, path, host_bin, fell_back);
    }
    let system = sys.name.as_str();
    let bios = hostsys::bios_dir();
    if system == "pico-8" && pocket_ui::baseos::host() {
        let roms = bios.parent().unwrap_or(bios.as_path());
        let native_ready = pocket_ui::pico8_splore::baseos_native_ready(roms);
        let is_splore = path.is_some_and(hostsys::is_splore);
        let archive_cart = !is_splore && path.is_some_and(pocket_ui::pico8_splore::is_archive_cart);
        let prefer_native = native_ready && !archive_cart;
        let file_ok = if is_splore {
            false
        } else {
            path.is_none_or(|p| hostsys::hosts_file(system, p))
        };
        return Inputs {
            pocket_core: host_bin.then_some("fake08"),
            pocket_cores: &[],
            file_ok,
            fell_back,
            default_override: prefer_native.then_some(("pico-8", "")),
            rocknix_first: prefer_native,
        };
    }
    // pocket-core opens zip and 7z files itself (`archive`, `seven_zip`): only file types its core doesn't take stay
    // with RetroArch.
    let file_ok = path.is_none_or(|path| hostsys::hosts_file(system, path));
    let pocket_core = HOST_CORES.iter().find(|(s, _)| *s == system).map(|(_, core)| *core).or_else(|| hostsys::route(system, &bios));
    // The Brick has other cores than the default ones (`brick_profile::core_for`), for the verified systems (PlayStation, Sega) as well.
    #[cfg(feature = "brick")]
    let pocket_core = pocket_ui::brick_profile::additional_core(system).or_else(|| pocket_core.map(pocket_ui::brick_profile::core_for));
    let pocket_core = pocket_core.filter(|_| host_bin);
    // The Brick: armGBA by default where it is on the card, gpSP or mGBA kept for a game whose moment it made
    // (`h700_gba::armgba_default`). dArkOS's boards are H700 rows: gpSP by default, mGBA kept the same
    // way, with the gpSP of dArkOS's RetroArch (start.sh points POCKETUI_GBA_CORE at it).
    let gba = pocket_ui::h700_gba::is_gba(system) && pocket_ui::h700_gba::enabled() && pocket_core.is_some();
    let pocket_core = pocket_core.map(|usual| game_core(system, path, usual));
    let extra_cores: &'static [&'static str] = if gba {
        pocket_ui::h700_gba::CORES
    } else if system == "dreamcast" && pocket_ui::card_host::here_or_own_brick() {
        pocket_ui::brick_profile::dreamcast_cores_on_card(pocket_ui::brick_profile::has_nodosumi_core())
    } else {
        &[]
    };
    Inputs {
        pocket_core,
        // The Brick lists its pocket-core cores in its own es_systems.cfg (`emu_choice`'s Brick `choices`).
        // armGBA beside them for Game Boy and Game Boy Advance where it is here (`armgba`), and Nodosumi/Flycast for Dreamcast.
        pocket_cores: pocket_ui::armgba::pocket_cores(system, extra_cores),
        file_ok,
        fell_back,
        // PICO-8 without the official binary: RetroArch's fake08 instead of start_pico8.sh (`hostsys`).
        default_override: hostsys::default_emulator(system, &bios),
        rocknix_first: hostsys::rocknix_first(system),
    }
}

/// The core pocket-core starts a game with after Options → Picture → Mode 7 (`mode7_hd::linux_core`): the game's (else
/// its console's) choice, only where this handheld offers the row. Reads the game's settings file, as the start does.
#[cfg(not(feature = "brick"))]
fn mode7_core<'a>(system: &str, path: Option<&Path>, usual: &'a str) -> &'a str {
    use pocket_ui::mode7_hd;
    // Only a card swaps the core: the Android app's player plays SNES with its own bsnes (HD built in, `mode7_hd`).
    if cfg!(target_os = "android") {
        return usual;
    }
    let (Some(path), Some(offer)) = (path, mode7_hd::here_for(system)) else { return usual };
    let data = PathBuf::from(std::env::var("POCKETUI_DATA").unwrap_or_else(|_| "/storage/.config/pocket-ui".into()));
    mode7_hd::start_core(&data, system, path, usual, Some(offer), mode7_hd::available())
}

/// The launch's choice from `inputs` and system.cfg's cached choices (`emu_choice::cached`).
pub(crate) fn resolve_with(sys: &System, path: Option<&Path>, i: Inputs<'_>) -> Resolved {
    resolve_noting_with(sys, path, i).0
}

/// [`resolve_with`], and the saved choice it had to pass over (`emu_choice::dropped_choice`): the start says so (`swap_note`).
pub(crate) fn resolve_noting_with(sys: &System, path: Option<&Path>, i: Inputs<'_>) -> (Resolved, Option<emu_choice::Dropped>) {
    let ctx = emu_choice::Ctx {
        system: &sys.name,
        emulators: &sys.emulators,
        pocket_core: i.pocket_core,
        pocket_cores: i.pocket_cores,
        file_ok: i.file_ok,
        fell_back: i.fell_back,
        default_override: i.default_override,
        rocknix_first: i.rocknix_first,
    };
    let file = path.and_then(|p| p.file_name()).and_then(|n| n.to_str());
    let cfg = emu_choice::cached();
    (emu_choice::resolve(&ctx, &cfg, file), emu_choice::dropped_choice(&ctx, &cfg, file))
}

/// Whether Runs on can offer `r` on this Linux handheld.
pub(crate) fn installed_here(r: &Runner, system: &str) -> bool {
    if Path::new("/usr/bin/runemu.sh").is_file() && !pocket_ui::device::darkos_port() {
        emu_choice::rocknix_external_ready(r, system, |p| p.is_file())
    } else {
        emu_choice::installed(r, system, |p| p.exists())
    }
}

/// The same external-player check is used by launch preparation and the release probe.
#[cfg(target_os = "linux")]
pub(crate) fn rocknix_problem(runner: &Runner, system: &str) -> Option<String> {
    use pocket_ui::{device, hakux};
    if system == "xbox" && !hakux::supported(device::current()) {
        return Some("Xbox games need a stronger handheld, like the Retroid Pocket 5 or Mini V2.".into());
    }
    if runner.emulator == "hakux" && !hakux::installed() {
        return Some("hakuX is missing. Install a pocket-ui update to play Xbox games.".into());
    }
    if runner.emulator == "pico-8"
        && device::baseos_host()
        && !emu_choice::installed(runner, system, |p| p.is_file())
    {
        let emulator = emu_choice::label(runner, &[]);
        return Some(format!("{emulator} is missing. Update your system or choose another emulator under Runs on."));
    }
    if !runner.is_pocket_core() && runner.emulator != "hakux"
        && Path::new("/usr/bin/runemu.sh").is_file() && !device::darkos_port()
        && !emu_choice::rocknix_external_ready(runner, system, |p| p.is_file())
    {
        let emulator = emu_choice::label(runner, &[]);
        return Some(format!("{emulator} is missing. Update your system or choose another emulator under Runs on."));
    }
    None
}

/// Read-only release probe. One game per populated system goes through the same resolver as the shelf.
/// Compare the entire map so newly offered or silently dropped systems fail alongside changed routes.
#[cfg(target_os = "linux")]
pub(crate) fn route_check(expected: Option<&str>) -> Result<(), String> {
    use std::collections::BTreeMap;
    use std::io::Read;
    type Routes = BTreeMap<String, [String; 3]>;
    let es = std::env::var_os("POCKETUI_ES_SYSTEMS").unwrap_or_else(|| "/storage/.config/emulationstation/es_systems.cfg".into());
    let data = std::env::var_os("POCKETUI_DATA").unwrap_or_else(|| "/storage/.config/pocket-ui".into());
    let systems = pocket_ui::library::load(Path::new(&es))?;
    let fallback = pocket_ui::fallback::Fallback::load(Path::new(&data));
    let host = Path::new(host_bin()).is_file();
    // A merged shelf (`region_pairs`) answers for each of its folders, under its own id, as when they were shelves of their own.
    let each: Vec<(std::borrow::Cow<'_, System>, &Path)> = systems.iter().flat_map(|sys| {
        let first = sys.games.iter().find(|g| sys.part_for(&g.path).is_none()).map(|g| (std::borrow::Cow::Borrowed(sys), g.path.as_path()));
        let parts = sys.parts.iter().filter_map(move |p| sys.games.iter().find(|g| sys.part_for(&g.path).is_some_and(|q| q.name == p.name)).map(|g| (sys.for_game(&g.path), g.path.as_path())));
        first.into_iter().chain(parts)
    }).collect();
    let actual: Routes = each.iter().filter_map(|(sys, path)| {
        let (sys, path) = (sys.as_ref(), *path);
        let inputs = inputs_for(sys, Some(path), host, fallback.contains(path));
        let runner = resolve_with(sys, Some(path), inputs).runner;
        let Runner { emulator, core } = &runner;
        let state = if sys.name == "xbox" && !pocket_ui::hakux::supported(pocket_ui::device::current()) {
            "unsupported"
        } else if rocknix_problem(&runner, &sys.name).is_some()
            || (runner.is_pocket_core() && !pocket_ui::store::core_path(core).is_file()) {
            "missing"
        } else {
            "ready"
        };
        Some((sys.name.clone(), [emulator.clone(), core.clone(), state.into()]))
    }).collect();
    if actual.is_empty() { return Err("no test games were found on this device".into()); }
    println!("{}", serde_json::to_string_pretty(&actual).map_err(|e| e.to_string())?);
    if let Some(file) = expected {
        let mut text = String::new();
        if file == "-" {
            std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
        } else {
            text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        }
        let want: Routes = serde_json::from_str(&text).map_err(|e| format!("expected emulator routes: {e}"))?;
        compare_routes(&want, &actual)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn compare_routes(
    expected: &std::collections::BTreeMap<String, [String; 3]>,
    actual: &std::collections::BTreeMap<String, [String; 3]>,
) -> Result<(), String> {
    let keys: std::collections::BTreeSet<_> = expected.keys().chain(actual.keys()).collect();
    let changes: Vec<_> = keys.into_iter().filter_map(|system| {
        let (want, got) = (expected.get(system), actual.get(system));
        (want != got).then(|| format!("{system}: expected {want:?}, got {got:?}"))
    }).collect();
    if changes.is_empty() { Ok(()) } else { Err(changes.join("\n")) }
}

impl App {
    pub(crate) fn runner_for_path(&self, system: &str, path: &Path) -> (String, String) {
        self.systems
            .iter()
            .find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system))
            .map(|s| self.route(s, Some(path), Path::new(host_bin()).exists()))
            .unwrap_or_default()
    }

    pub(crate) fn core_for_path(&self, system: &str, path: &Path) -> String {
        self.runner_for_path(system, path).1
    }
    /// `inputs_for` with the phone's own ways first (Android's handheld view, `app_runs_on_android`) and this game's
    /// failed start (`fallback.json`).
    fn runner_inputs<'a>(&self, sys: &'a System, path: Option<&Path>, host_bin: bool) -> Inputs<'a> {
        self.runner_inputs_for(sys, path, host_bin, self.kids_live())
    }

    /// `runner_inputs`, for a Kids Mode's game when `kids`: ROCKNIX's emulator first by default (`hostsys::rocknix_first`,
    /// PSP on the R36S) gives way to pocket-core, whose moments the mode keeps; standalone PPSSPP can't be offered there
    /// (`kids::route_keeps_moment`). A saved choice still wins.
    pub(crate) fn runner_inputs_for<'a>(&self, sys: &'a System, path: Option<&Path>, host_bin: bool, kids: bool) -> Inputs<'a> {
        if let Some(phone) = pocket_ui::play_route::phone() {
            return self.phone_inputs(sys, &phone, path);
        }
        kids_inputs(inputs_for(sys, path, host_bin, path.is_some_and(|p| self.fallback.contains(p))), kids)
    }

    /// The emulator and core `sys`'s game at `path` (None: the system as a whole) starts with, and why: the game's
    /// choice, the console's, or the default (`emu_choice::resolve`). `host_bin`: pocket-core is installed.
    pub(crate) fn resolve_runner(&self, sys: &System, path: Option<&Path>, host_bin: bool) -> Resolved {
        self.resolve_runner_for(sys, path, host_bin, self.kids_live())
    }

    /// `resolve_runner` as inside Kids Mode (`kids`) or outside it: the mode's picker asks before the mode is on.
    pub(crate) fn resolve_runner_for(&self, sys: &System, path: Option<&Path>, host_bin: bool, kids: bool) -> Resolved {
        // A game in another folder of a merged shelf (`genesis/` on the Mega Drive's) starts as that folder's system.
        let own = path.map(|p| sys.for_game(p));
        let sys = own.as_deref().unwrap_or(sys);
        // An Android game (Android's handheld view) is its app: Android starts it, nothing to choose (`app_android_games`).
        if sys.name == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile() {
            return Resolved { runner: Runner::new(pocket_ui::android_games::EMULATOR, ""), from: emu_choice::From::Default };
        }
        // Android's handheld view: `play_route`'s one decision, the Mobile view's too (`app_runs_on_android`).
        if let Some(resolved) = self.phone_resolve(sys, path) {
            return resolved;
        }
        resolve_with(sys, path, self.runner_inputs_for(sys, path, host_bin, kids))
    }

    /// [`Self::resolve_runner`] for a start, with the saved choice it passed over (`swap_note`). Android's own ways
    /// (`phone_resolve`, an Android game) decide there and have nothing to pass over.
    pub(crate) fn resolve_noting(&self, sys: &System, path: &Path, host_bin: bool) -> (Resolved, Option<emu_choice::Dropped>) {
        let own = sys.for_game(path);
        let sys = own.as_ref();
        let android = (sys.name == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile()) || pocket_ui::play_route::phone().is_some();
        if android {
            return (self.resolve_runner(sys, Some(path), host_bin), None);
        }
        resolve_noting_with(sys, Some(path), self.runner_inputs(sys, Some(path), host_bin))
    }

    /// Whether pocket-core can play `path` of `sys` (its host and core), whatever plays it now: the picture, extras and
    /// controls of "Game options" are for it.
    pub(crate) fn emu_hostable(&self, sys: &System, path: &Path) -> bool {
        let own = sys.for_game(path);
        let sys = own.as_ref();
        self.runner_inputs(sys, Some(path), true).pocket_core.is_some()
    }

    /// The shelf `system` stands on, and the system Runs on is about. A game's is its folder's (`genesis` on the merged Mega
    /// Drive shelf); so is a part's own, asked by its id (Settings › Games › Emulators' `genesis` row).
    fn emu_system(&self, system: &str, game: Option<&Path>) -> Option<(&System, std::borrow::Cow<'_, System>)> {
        let shelf = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system))?;
        let own = match game {
            Some(p) => Some(shelf.for_game(p)),
            None if shelf.name != system => shelf.part_system(system).map(std::borrow::Cow::Owned),
            None => None,
        };
        Some((shelf, own.unwrap_or(std::borrow::Cow::Borrowed(shelf))))
    }

    /// `Subject::others` for `sys` on `shelf`: from the card as it was last read, or, `now`, read again.
    fn emu_others(&self, shelf: &System, sys: &System, host_bin: bool, now: bool) -> Vec<OtherStart> {
        let remembered = (!now).then_some(self.data_dir.as_path());
        let games = || pocket_ui::library::installed_games(&self.es_systems, remembered, &sys.name, shelf);
        other_starts(sys, games, host_bin, |p| self.fallback.contains(p))
    }

    fn emu_subject(&self, system: &str, game: Option<(&str, &Path)>, host_bin: bool) -> Option<Subject> {
        let (shelf, own) = self.emu_system(system, game.map(|(_, p)| p))?;
        let sys = own.as_ref();
        let i = self.runner_inputs(sys, game.map(|(_, p)| p), host_bin);
        let phone = pocket_ui::play_route::phone();
        let others = if phone.is_some() {
            Vec::new()
        } else {
            self.emu_others(shelf, sys, host_bin, false)
        };
        // A console of a merged shelf is named with its folder, as its row in Settings › Games › Emulators ("Mega Drive
        // (megadrive)"): which folder the choice is for.
        let system_name = if game.is_none() && !shelf.parts.is_empty() {
            super::app_emulators::row_name(&sys.fullname, &sys.name, true)
        } else {
            sys.fullname.clone()
        };
        Some(Subject {
            system: sys.name.clone(),
            system_name,
            game: game.and_then(|(name, p)| Some((name.to_string(), p.file_name()?.to_str()?.to_string()))),
            emulators: phone.as_ref().map_or_else(|| sys.emulators.clone(), |phone| App::phone_emulators(phone, &sys.name)),
            phone: phone.as_ref().map(|phone| self.phone_subject(phone, &sys.name, game.map(|(_, p)| p))),
            pocket_core: i.pocket_core.map(str::to_string),
            pocket_cores: i.pocket_cores,
            default_override: i.default_override.map(|(e, c)| (e.to_string(), c.to_string())),
            others,
            file_ok: i.file_ok,
            fell_back: i.fell_back,
        })
    }

    /// Opens the page for a system and maybe one of its games, reading system.cfg now (two small files: well under the
    /// 50 ms a page may take to open; logged).
    pub(crate) fn open_emu_choice(&mut self, system: &str, game: Option<(&str, &Path)>, from: Opener) -> bool {
        let started = Instant::now();
        // As the Emulators list and the console page say it (`--snapshot` draws pocket-core installed, as on the device).
        let host_bin = super::app_console::pocket_core_installed();
        let Some(subject) = self.emu_subject(system, game, host_bin) else {
            return false;
        };
        // A game in another folder of a merged shelf is its folder's system on this page (`emu_subject`).
        let own = subject.system.clone();
        let system = own.as_str();
        let shelf = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, system));
        // A part of a merged shelf with its own games (`genesis`), else the shelf.
        let part = shelf.filter(|s| s.name != system).and_then(|s| s.part_system(system));
        let sys = part.as_ref().or(shelf);
        let (cfg, shipped, on_phone) = match (pocket_ui::play_route::phone(), sys) {
            // Android: the choices of launcher.json in system.cfg's words; no ROCKNIX file to read.
            (Some(_), Some(sys)) => (self.phone_cfg(sys, None), Cfg::default(), true),
            _ => (Cfg::read(&emu_choice::system_cfg_path()), Cfg::read(Path::new(emu_choice::SHIPPED_CFG)), false),
        };
        let own_selectable = subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_none_or(|o| o.present || o.channel_open);
        let page = EmuChoicePage::new(subject, cfg, shipped, |r| {
            if on_phone {
                // Our player where its core is on the phone or offered by the open download channel; every app in the list is installed.
                !r.is_pocket_core() || own_selectable
            } else {
                installed_here(r, system)
            }
        });
        emu_choice::find_shaders_in_background();
        println!("emulator choice: page for {system} opened in {:?}", started.elapsed());
        self.emu.page = Some((page, from));
        self.emu.opened += 1;
        true
    }

    /// The page is open over the shelf (a card or a console page).
    pub(crate) fn emu_choice_on_shelf(&self) -> bool {
        matches!(self.emu.page, Some((_, Opener::Shelf))) && self.running.is_none()
    }

    /// START on a console page.
    pub(crate) fn emu_choice_for_console(&mut self, s: usize) {
        let Some(shelf) = self.systems.get(s) else {
            return;
        };
        // Opened from a game's card (X More › Console, the Cabinet's way): the game's folder system on a merged shelf
        // (`genesis` on the Mega Drive's), whose choice that game plays with.
        // The card that opened this page: kept on the page (`OpenConsole::card`), or, over another console page, on the way
        // back to that one (`open_console_from_card`); a page a link led to has none there.
        let card_game = self.console.as_ref().and_then(|o| match o.back.last() {
            Some((_, _, card)) => card.as_ref(),
            None => o.card.as_ref(),
        }).map(|c| c.path.as_path());
        let system = console_choice_id(shelf, card_game);
        if !self.open_emu_choice(&system, None, Opener::Shelf) {
            pocket_ui::ui_sound::refuse();
        }
    }

    /// Options in the pause menu of the running game: the page, over the paused game.
    pub(crate) fn emu_choice_in_menu(&mut self) {
        let Some(run) = self.running.as_ref() else { return };
        let (system, name, path) = (run.system.clone(), run.name.clone(), run.path.clone());
        let retroarch = run.emulator == "retroarch";
        if self.open_emu_choice(&system, Some((&name, &path)), Opener::Menu) {
            // A RetroArch game's HOME shortcuts are listed from here: its Options is this page (`app_shortcut_list`).
            if let Some((page, _)) = self.emu.page.as_mut() {
                page.shortcuts = retroarch;
            }
            if let Some(m) = self.menu.as_mut() {
                m.page = Page::EmuChoice;
            }
        } else {
            // A system the library doesn't list (it can't be, for a running game): stay where the menu was.
            pocket_ui::ui_sound::refuse();
            self.emu_choice_back_to_menu();
        }
    }

    /// Save changes is about to be confirmed: the console's other games are looked for on the card now. The page may have
    /// been open for long, and a game can come onto the card or leave it meanwhile (the web companion, RomM, a computer).
    fn emu_choice_look_again(&mut self) {
        let Some((page, _)) = self.emu.page.as_ref() else { return };
        if !matches!(page.mode, Mode::Save { .. }) || page.subject.phone.is_some() {
            return;
        }
        let started = Instant::now();
        let (system, path) = (page.subject.system.clone(), self.emu_page_path());
        let Some((shelf, sys)) = self.emu_system(&system, path.as_deref()).filter(|(_, sys)| sys.name == system) else { return };
        let others = self.emu_others(shelf, &sys, super::app_console::pocket_core_installed(), true);
        if let Some((page, _)) = self.emu.page.as_mut() {
            page.set_others(others, |r| installed_here(r, &system));
        }
        println!("emulator choice: the games of {system} looked at again in {:?}", started.elapsed());
    }

    pub(crate) fn emu_choice_input(&mut self, b: Button) {
        if b == CONFIRM {
            self.emu_choice_look_again();
        }
        let Some((page, from)) = self.emu.page.as_mut() else {
            // The pause menu's page without its state: back to the menu rather than stuck on an empty page.
            if self.menu.as_ref().is_some_and(|m| m.page == Page::EmuChoice) {
                self.emu_choice_back_to_menu();
            }
            return;
        };
        let from = *from;
        match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => {
                self.emu.page = None;
                if from == Opener::Menu {
                    self.emu_choice_back_to_menu();
                }
            }
            Action::Download { core } => self.phone_download(&core),
            Action::Shortcuts => self.open_shortcut_list(),
            // Neither the cache nor the file is touched, and the page says why.
            Action::Refused => {
                println!("emulator choice: {}", page.note.as_deref().unwrap_or("not saved"));
                pocket_ui::ui_sound::refuse();
            }
            Action::Save { edits, clear_fallback } => {
                let play_on_save = self.emu.page.as_mut().and_then(|(p, _)| p.take_play_on_save());
                let play_on_system = self.emu.page.as_ref().map(|(p, _)| p.subject.system.clone());
                println!(
                    "emulator choice: {}",
                    edits
                        .iter()
                        .map(|(k, v)| format!("{k}={}", v.as_deref().unwrap_or("(removed)")))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if let (Some((choice, play_on)), Some(sys)) = (play_on_save, play_on_system) {
                    let game_path = self.emu_page_path();
                    use pocket_ui::emu_choice_page::SaveChoice;
                    let ok = match choice {
                        SaveChoice::Console => pocket_ui::second_display::save_play_on_console(&self.data_dir, &sys, game_path.as_deref(), play_on),
                        // Only the display: the game's file gets its `play_on` alone, its picture keeps following the
                        // console (`game_settings::SEPARATE`).
                        SaveChoice::Game => match game_path.as_deref() {
                            Some(rom) => pocket_ui::game_settings::Files::new(&self.data_dir, &sys, rom)
                                .set_game_separate(pocket_ui::second_display::PLAY_ON_KEY, Some(play_on.value())),
                            None => false,
                        },
                        SaveChoice::Defaults => pocket_ui::second_display::clear_play_on(&self.data_dir, &sys, game_path.as_deref()),
                        SaveChoice::Discard => true,
                    };
                    let stored = pocket_ui::second_display::read_play_on(&self.data_dir, &sys, game_path.as_deref());
                    if let Some((p, _)) = self.emu.page.as_mut() {
                        p.sync_play_on(stored, ok);
                    }
                    if !ok {
                        eprintln!("play_on: failed to save {play_on:?} ({choice:?}) for {sys}");
                    }
                }
                // Android: launcher.json, the Mobile view's file, and what the next launch asks.
                if pocket_ui::play_route::phone().is_some() {
                    self.phone_save(&edits);
                    self.emu_choice_refresh_console();
                } else {
                    // The next start sees it at once; the file is written on a thread, under ROCKNIX's lock.
                    emu_choice::apply_to_cache(&edits);
                    if clear_fallback {
                        if let Some(path) = self.emu_page_path() {
                            self.fallback.remove(&path);
                        }
                    }
                    #[cfg(feature = "brick")]
                    self.emu_choice_write_brick(edits);
                    #[cfg(not(feature = "brick"))]
                    emu_choice::write_in_background(edits);
                    self.emu_choice_refresh_console();
                }
                self.cabinet.clear_fan_edition();
                self.big_patch_changed();
                // Saved from the question B asked (`EmuChoicePage::closing`): the page goes, as B meant.
                if self.emu.page.as_ref().is_some_and(|(p, _)| p.closing) {
                    self.emu.page = None;
                    if from == Opener::Menu {
                        self.emu_choice_back_to_menu();
                    }
                }
            }
        }
    }

    /// On the Brick and BaseOS the choice goes to system.cfg without ROCKNIX's shell functions (their cards have none), and the
    /// page hears whether it got there (`emu_choice_written`). Other devices write as without the brick feature.
    #[cfg(feature = "brick")]
    fn emu_choice_write_brick(&mut self, edits: Vec<(String, Option<String>)>) {
        if !emu_choice::native_writer_here() {
            emu_choice::write_in_background(edits);
            return;
        }
        let proxy = self.proxy.clone();
        let serial = self.emu.opened;
        let thread = std::thread::Builder::new().name("system-cfg".into());
        // The journey tests ask for a thread no system starts: a stack larger than any address space.
        let thread = match super::test_driver_dir() {
            Some(dir) if dir.join("no-writer-thread").exists() => thread.stack_size(isize::MAX as usize & !0xffff),
            _ => thread,
        };
        let write = thread.spawn(move || {
            let started = std::time::Instant::now();
            let result = emu_choice::write_here(&edits, &emu_choice::system_cfg_path());
            match &result {
                Ok(()) => println!("emulator choice: wrote {} system.cfg key(s) in {:?}", edits.len(), started.elapsed()),
                Err(e) => eprintln!("emulator choice: {e}"),
            }
            let _ = proxy.send_event(super::UserEvent::EmuChoiceWritten(result, serial));
        });
        // No thread (the system is out of memory or processes): nobody else will say that nothing was written.
        if let Err(e) = write {
            let why = format!("system.cfg: no thread to write it: {e}");
            eprintln!("emulator choice: {why}");
            self.emu_choice_written(Err(why), serial);
        }
    }

    /// The Brick's write came back. A failed one takes the choice back out of the cache (it would have held only until the next
    /// start) and says so instead of "Saved".
    #[cfg(feature = "brick")]
    pub(crate) fn emu_choice_written(&mut self, result: Result<(), String>, serial: u64) {
        if result.is_ok() {
            return;
        }
        emu_choice::reload_cache();
        // Only the page that saved says so; the warning below tells the player wherever they are.
        self.emu.mark_not_saved(serial, || Cfg::read(&emu_choice::system_cfg_path()));
        self.emu_choice_refresh_console();
        // Settings › Games › Emulators under it says what plays now, not the choice that failed.
        if self.settings_page == Some(super::SettingsPage::Emulators) {
            self.emulators_refresh();
        }
        self.warn("The emulator choice couldn't be saved on the card. Nothing was changed.");
        self.request_redraw();
    }

    /// The game the page is about, as a path in the library.
    fn emu_page_path(&self) -> Option<PathBuf> {
        let (page, from) = self.emu.page.as_ref()?;
        let file = page.subject.game.as_ref().map(|(_, f)| f.as_str())?;
        let in_card = self.card.as_ref().map(|o| o.path.clone()).filter(|_| *from == Opener::Shelf);
        let running = self.running.as_ref().map(|r| r.path.clone()).filter(|_| *from == Opener::Menu);
        in_card.or(running).filter(|p| p.file_name().and_then(|n| n.to_str()) == Some(file))
    }

    /// The console page under the page says what runs the system now.
    fn emu_choice_refresh_console(&mut self) {
        if let Some(open) = self.card.as_ref() {
            let patch = self.patch_option(&open.system, &open.path);
            if let Some(page) = self.this_game.as_mut() {
                page.set_patch(patch);
            }
            self.curator_card_refresh();
        }
        let Some(s) = self.console.as_ref().map(|o| o.system) else { return };
        let runs_on = self.system_runs_on(s);
        if let Some(open) = self.console.as_mut() {
            open.page.data.runs_on = runs_on;
        }
    }

    /// B on the page in the pause menu: pocket-core's Options list (on its Runs on entry), else the main page (on
    /// Options).
    fn emu_choice_back_to_menu(&mut self) {
        let Some(menu) = self.menu.as_mut() else { return };
        menu.page = if menu.hosted {
            Page::Options {
                sel: super::opt_pos(menu.emu.as_ref(), menu.cheats.is_some(), super::OptEntry::RunsOn),
            }
        } else {
            menu.sel = menu.items().iter().position(|i| *i == MainItem::Options).unwrap_or(0);
            Page::Main
        };
    }

    /// The pause menu went away (Continue, Quit, the game ended) while the page was open.
    pub(crate) fn emu_choice_menu_closed(&mut self) {
        if matches!(self.emu.page, Some((_, Opener::Menu))) {
            self.emu.page = None;
        }
    }

    /// Where the page stands, for the menu sounds and haptics.
    pub(crate) fn emu_choice_mark(&self) -> Option<pocket_ui::emu_choice_page::Mark> {
        self.emu.page.as_ref().map(|(p, _)| p.mark())
    }

    /// `--snapshot emu:<system>[:<game file>][:<runner emulator>/<core>][:save][:launch|:play][:<row>]`: the page with a made-up
    /// system.cfg (a RetroArch choice made in EmulationStation for `gba`), the presets of a Mini V2.
    pub(crate) fn emu_choice_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("emu:") else { return false };
        let mut parts = rest.split(':');
        let system = parts.next().unwrap_or("gba").to_string();
        let mut game: Option<String> = None;
        let mut runner: Option<Runner> = None;
        let (mut save, mut row, mut launch, mut play) = (false, 0usize, false, false);
        for p in parts {
            if p == "save" {
                save = true;
            } else if p == "launch" {
                launch = true;
            } else if p == "play" {
                // A on the game as a player presses it: the start goes on until it has decided.
                (launch, play) = (true, true);
            } else if let Ok(n) = p.parse() {
                row = n;
            } else if let Some((e, c)) = p.split_once('/') {
                runner = Some(Runner::new(e, c));
            } else {
                game = Some(p.to_string());
            }
        }
        let Some(sys) = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system)) else {
            eprintln!("emu:{system}: no such system in the library");
            return false;
        };
        let path = game.as_ref().map(|g| {
            sys.games
                .iter()
                .find(|x| x.path.file_name().and_then(|n| n.to_str()) == Some(g.as_str()))
                .map_or_else(|| PathBuf::from(format!("/storage/roms/{system}/{g}")), |x| x.path.clone())
        });
        let name = path.as_ref().map(|p| p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string());
        // Android's handheld view (`POCKETUI_PHONE`): the page as a player opens it, or what A on the game does (`launch`).
        if pocket_ui::play_route::phone().is_some() {
            let (Some(name), Some(path)) = (name.clone(), path.clone()) else { return self.open_emu_choice(&system, None, Opener::Shelf) };
            if launch {
                self.queue_launch(system.clone(), name, path);
                // `play`: as on a device, the start goes on after its first frame (`launch_response_painted`) until it has
                // decided (the game's start, or a notice).
                if play {
                    self.launch_response_painted();
                    let t0 = std::time::Instant::now();
                    while self.pending_launch.is_some() && t0.elapsed() < std::time::Duration::from_secs(5) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        self.launch_poll();
                    }
                }
            } else if !self.open_emu_choice(&system, Some((&name, &path)), Opener::Shelf) {
                return false;
            }
            if let Some((page, _)) = self.emu.page.as_mut().filter(|_| !launch) {
                page.sel = row.min(page.rows().len() - 1);
                if save {
                    page.sel = page.rows().len() - 1;
                    page.mode = Mode::Save { sel: 0 };
                }
            }
            return true;
        }
        let Some(subject) = self.emu_subject(&system, name.as_deref().zip(path.as_deref()), true) else {
            return false;
        };
        let cfg = Cfg::parse(SNAPSHOT_CFG);
        emu_choice::set_cached(Cfg::choices_only(SNAPSHOT_CFG));
        emu_choice::set_shader_presets(
            [
                "crt/zfast-crt.slangp",
                "crt/crt-geom.slangp",
                "crt/crt-easymode.slangp",
                "handheld/lcd-grid-v2.slangp",
                "handheld/gameboy.slangp",
                "interpolation/sharp-bilinear-simple.slangp",
            ]
            .map(String::from)
            .to_vec(),
        );
        let mut page = EmuChoicePage::new(subject, cfg, Cfg::parse(SNAPSHOT_SHIPPED), |r| r.core != "gpsp" && r.core != "drastic-sa");
        if let Some(r) = runner {
            page.runner = r;
        }
        page.sel = row.min(page.rows().len() - 1);
        if save {
            page.sel = page.rows().len() - 1;
            page.mode = Mode::Save {
                sel: 1.min(page.save_choices().len() - 1),
            };
        }
        self.emu.page = Some((page, Opener::Shelf));
        true
    }

    /// `--snapshot runs-on[:<row>]`: the page as Options opens it in a RetroArch game's pause menu.
    pub(crate) fn emu_choice_snapshot_in_menu(&mut self, row: usize) -> bool {
        let game = self
            .systems
            .iter()
            .find(|s| s.name == "gba")
            .and_then(|s| s.games.first())
            .and_then(|g| g.path.file_name()?.to_str().map(str::to_string));
        let state = format!("emu:gba:{}:retroarch/mgba:{row}", game.unwrap_or_else(|| "Game.gba".into()));
        if !self.emu_choice_snapshot(&state) {
            return false;
        }
        if let Some((page, from)) = self.emu.page.as_mut() {
            *from = Opener::Menu;
            page.shortcuts = true;
        }
        true
    }

    pub(crate) fn paint_emu_choice(&mut self, c: &mut Canvas) {
        let Some((page, from)) = self.emu.page.take() else { return };
        // In the pause menu the page is drawn over the dimmed game, in the menu's dark colours (`paint_menu`).
        if from != Opener::Menu {
            c.clear(pal().void);
        } else {
            // Long explanations over a busy game: darker than the menu's own dimming.
            c.fade(150);
        }
        self.paint_emu_choice_page(c, &page);
        self.emu.page = Some((page, from));
    }

    fn paint_emu_choice_page(&mut self, c: &mut Canvas, page: &EmuChoicePage) {
        let pad = NU_PAD;
        self.status_pill(c);
        let right = c.w - pad;
        let title = page.subject.game.as_ref().map_or(page.subject.system_name.as_str(), |(n, _)| n.as_str());
        let title = self.text.fit(Face::Title, 50, title, c.w - 2 * pad - 2 * NU_BTN_PAD - 330);
        self.text.draw(c, Face::Title, 50, pad + NU_BTN_PAD, pocket_ui::kit::header_title(c.h), pal().chalk, &title);
        let sub = match (&page.subject.game, page.mode) {
            // B with a change not saved: the question is where it goes.
            (_, Mode::Save { .. }) if page.closing => format!("Keep your change? · {}", page.subject.system_name),
            (_, Mode::Save { .. }) => format!("Save changes · {}", page.subject.system_name),
            (Some(_), _) => page.subject.system_name.clone(),
            (None, _) => format!("{}: every game", page.subject.system_name),
        };
        // Lower by as much as its letters would meet the title's (Large at the Brick's millimetres on the 720x720 square:
        // "Super Nintendo" over "Save changes · Super Nintendo"); where they clear, where it always stood.
        let title_base = pocket_ui::kit::header_title(c.h);
        let clear = self.text.lower_under((Face::Title, 50, &title), (Face::Body, 28, &sub), (pad + 104 - title_base).max(0));
        self.text.draw(c, Face::Body, 28, pad + NU_BTN_PAD, pad + 104 + clear, pal().dust, &sub);
        let top = pocket_ui::kit::header_bottom(c.h) + 46;

        // The rows: the page's own, or the three ways to save.
        let lines: Vec<(String, Option<String>)> = match page.mode {
            Mode::List => page
                .rows()
                .iter()
                .map(|r| (page.label(*r).to_string(), (!matches!(*r, Row::Save | Row::Shortcuts)).then(|| page.value(*r))))
                .collect(),
            Mode::Save { .. } => page.save_choices().iter().map(|s| (s.label().to_string(), None)).collect(),
        };
        let sel = match page.mode {
            Mode::List => page.sel,
            Mode::Save { sel } => sel,
        };
        let font = if lines.len() > 6 { 34u32 } else { 36u32 };
        // Nine rows of 54 ended under the hints on 720 lines (the Smart Pro): 48 there.
        let long = if c.h < 768 { 48 } else { 54 };
        let row = pocket_ui::type_scale::row(if lines.len() > 6 { long } else { 66 }, font);
        // As many rows as stand above the hint bar (1280x720 and 1024x768 in Large text: nine rows ran under it); the list
        // scrolls, with a bar at the edge, when there are more.
        let visible = (((pocket_ui::kit::hint_bar_top(c.h) - 8 - top) / row).max(3) as usize).min(lines.len());
        let first = crate::window_start(sel, visible, lines.len());
        if lines.len() > visible {
            pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, lines.len());
        }
        for (i, (name, value)) in lines.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = i == sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            let vx = right - NU_BTN_PAD;
            match value {
                Some(value) => {
                    let room = right - pad - 2 * NU_BTN_PAD - self.text.width(Face::Body, font, name) - 60;
                    let shown = if selected { format!("‹ {value} ›") } else { value.clone() };
                    let shown = self.text.fit(Face::Body, font, &shown, room);
                    pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &shown, selected);
                    if selected {
                        let vw = self.text.width(Face::Body, font, &shown);
                        let aw = self.text.width(Face::Body, font, "‹ ") + 24;
                        self.hits.button(Area::new(vx - vw - 24, y, aw, row), Button::Left);
                        self.hits.button(Area::new(vx - aw + 24, y, aw, row), Button::Right);
                    }
                }
                None if matches!(page.mode, Mode::List) => {
                    pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, ">", selected);
                }
                None => {}
            }
        }
        self.hits.list(sel, lines.len(), 0.0, row as f32);

        // What the selected row is for and what its value means, then where the settings come from.
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut y = top + visible as i32 * row + 36;
        let [what, choice] = match page.mode {
            Mode::List => page.describe(page.row()),
            Mode::Save { sel } => [
                save_desc(page.save_choices()[sel.min(page.save_choices().len() - 1)]).to_string(),
                page.level_line(),
            ],
        };
        // Everything under the list stays above the hints; with larger text a paragraph that reaches them ends with "…".
        let hints_top = pocket_ui::kit::hint_bar_top(c.h) - 16;
        for (text, color) in [(what.as_str(), pal().dust), (choice.as_str(), pal().text)] {
            y = self.text.paragraph(c, Face::Body, NU_SMALL, (left, y), width, pocket_ui::type_scale::line(NU_SMALL, 12), hints_top, color, text);
            y += 6;
        }
        y += 10;
        let mut notes: Vec<(String, u32)> = Vec::new();
        if let Some(n) = &page.note {
            notes.push((n.clone(), pal().chalk));
        } else if page.unsaved() && matches!(page.mode, Mode::List) {
            notes.push(("Not saved yet: Save changes keeps it.".to_string(), pal().amber));
        }
        // The Save changes row and its choices say it in their own text.
        if matches!(page.mode, Mode::List) && !matches!(page.row(), Row::Save | Row::Shortcuts) {
            notes.push((page.level_line(), pal().quiet));
        }
        if let Some(f) = page.footer() {
            notes.push((f.to_string(), pal().quiet));
        }
        for (text, color) in notes {
            y = self.text.paragraph(c, Face::Body, 24, (left, y), width, pocket_ui::type_scale::line(24, 8), hints_top, color, &text);
            y += 4;
        }

        let hints: &[(&str, &str)] = match page.mode {
            Mode::List if matches!(page.row(), Row::Save | Row::Shortcuts) => &[("B", "Back"), ("A", "Open")],
            // Download: A only while the channel is open and no download runs (the navigation explorer's rule: no hint for a key that does nothing).
            Mode::List if page.row() == Row::Download && page.download_ready() => &[("B", "Back"), ("A", "Download now")],
            Mode::List if page.row() == Row::Download => &[("B", "Back")],
            // One emulator for this console: nothing for A or Left/Right to step to (the navigation explorer, 2026-11-07).
            Mode::List if !page.changes(page.row()) => &[("B", "Back")],
            Mode::List => &[("B", "Back"), ("A", "Next"), ("< >", "Change")],
            Mode::Save { .. } if page.closing => &[("B", "Leave unchanged"), ("A", "OK")],
            Mode::Save { .. } => &[("B", "Cancel"), ("A", "Save")],
        };
        self.nu_hints(c, hints);
    }
}

fn save_desc(s: pocket_ui::emu_choice_page::SaveChoice) -> &'static str {
    use pocket_ui::emu_choice_page::SaveChoice::*;
    match s {
        Console => "Every game on this console starts with these. A game's own choices are removed.",
        Game => "Only this game starts with these: what differs from the console's is kept for it.",
        // Where there is no ROCKNIX, the defaults are pocket-ui's own.
        Defaults if pocket_ui::card_host::without_rocknix() => "Back to pocket-ui's default emulator and settings for this console and this game.",
        Defaults => "Back to ROCKNIX's settings and pocket-ui's default emulator for this console and this game.",
        Discard => "Your change goes: games start with what was saved before.",
    }
}

/// The system.cfg of `--snapshot emu:`: a RetroArch choice made in EmulationStation for the GBA, ROCKNIX's defaults.
const SNAPSHOT_CFG: &str =
    "global.ratio=core\nglobal.autosave=1\nglobal.rewind=0\nglobal.runahead=0\ngba.ratio=3/2\ngba.emulator=retroarch\ngba.core=gpsp\nsnes.ratio=4/3\n";
const SNAPSHOT_SHIPPED: &str = "global.ratio=core\nglobal.autosave=1\nglobal.rewind=0\nglobal.runahead=0\ngba.ratio=3/2\nsnes.ratio=4/3\n";

#[cfg(test)]
mod tests {
    use super::*;

    /// Restore defaults names ROCKNIX only where it is underneath.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn restore_defaults_names_rocknix_only_where_it_is() {
        crate::hosts::check_hosts(|h| {
            let said = save_desc(pocket_ui::emu_choice_page::SaveChoice::Defaults);
            assert_eq!(said.contains("ROCKNIX"), h == "linux", "{h}: {said}");
            assert!(said.contains("pocket-ui's default emulator"), "{said}");
        });
    }

    /// Runs on offers Nodosumi beside Flycast on every card of our own that has it, and never where ROCKNIX plays the
    /// Dreamcast.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn dreamcast_cores_per_host() {
        crate::hosts::check_hosts_with_cores(&["flycast", "nodosumi"], |h| {
            let sys = System { name: "dreamcast".into(), fullname: String::new(), emulator: None, core: None, emulators: Vec::new(), games: Vec::new(), parts: Vec::new() };
            let inputs = inputs_for(&sys, None, true, false);
            let card = matches!(h, "baseos" | "brick-card");
            assert_eq!(inputs.pocket_cores.contains(&"nodosumi"), card);
            assert_eq!(inputs.pocket_core, card.then_some("flycast"), "Flycast stays the default");
        });
    }

    /// gpSP is the console's choice, and Played Demo needs it: its moment is mGBA's, which isn't here. Hidden from the shelf it
    /// still counts: gpSP saved for the console again keeps the lines, the defaults are refused, and the moment stays. Shown
    /// again the game starts with gpSP. A game gone from the card holds nothing: gpSP is the default there, so the lines go.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_hidden_game_keeps_the_consoles_choice_it_needs() {
        use pocket_ui::emu_choice_page::SaveChoice;
        crate::hosts::check_hosts_with_cores(&["gpsp"], |h| {
            if h != "baseos" { return; }
            for (defaults, gone) in [(false, false), (true, false), (false, true), (true, true)] {
                let dir = tempfile::tempdir().unwrap();
                let at = dir.path();
                for folder in ["roms/gba", "states/gba", "data"] { std::fs::create_dir_all(at.join(folder)).unwrap(); }
                let (es, data, cfg) = (at.join("es_systems.cfg"), at.join("data"), at.join("system.cfg"));
                let (game, played, moment) = (at.join("roms/gba/Clock Demo.gba"), at.join("roms/gba/Played Demo.gba"), at.join("states/gba/Played Demo.pstate.auto"));
                for g in [&game, &played] { std::fs::write(g, vec![1; 32768]).unwrap(); }
                std::fs::write(&moment, vec![7u8; 397_888]).unwrap();
                std::fs::write(&es, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension><command>true</command><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core><core>mgba</core></cores></emulator><emulator name=\"retroarch\"><cores><core>nowhere</core></cores></emulator></emulators></system></systemList>", at.join("roms/gba").display())).unwrap();
                let chosen = "nes.core=fceumm\ngba.emulator=pocket-core\ngba.core=gpsp\n";
                std::fs::write(&cfg, chosen).unwrap();
                std::env::set_var("POCKETUI_STATES", at.join("states"));

                let shelf = || pocket_ui::library::load_shown(&es, &data).unwrap().into_iter().find(|s| s.name == "gba").unwrap();
                let mut meta = pocket_ui::library_meta::LibraryMeta::load(&data);
                meta.set_hidden(&played, true).unwrap();
                let sys = shelf();
                assert_eq!(sys.games.iter().map(|g| g.path.clone()).collect::<Vec<_>>(), [game.clone()], "hidden");
                if gone { std::fs::remove_file(&played).unwrap(); }

                let i = inputs_for(&sys, Some(&game), true, false);
                let others = other_starts(&sys, || pocket_ui::library::installed_games(&es, None, "gba", &sys), true, |_| false);
                assert_eq!(others.iter().any(|o| o.file.as_deref() == Some("Played Demo.gba")), !gone);
                let subject = Subject {
                    system: "gba".into(), system_name: sys.fullname.clone(), game: Some(("Clock Demo".into(), "Clock Demo.gba".into())),
                    emulators: sys.emulators.clone(), phone: None, pocket_core: i.pocket_core.map(str::to_string), pocket_cores: i.pocket_cores,
                    default_override: i.default_override.map(|(e, c)| (e.to_string(), c.to_string())), others, file_ok: i.file_ok, fell_back: false,
                };
                let mut page = EmuChoicePage::new(subject, Cfg::read(&cfg), Cfg::default(), |r| r.core == "gpsp");
                assert_eq!(page.runner, Runner::new("pocket-core", "gpsp"));
                let choice = if defaults { SaveChoice::Defaults } else { SaveChoice::Console };
                let (a, b) = (super::super::CONFIRM, super::super::CANCEL);
                while page.row() != Row::Save { page.press(Button::Down, a, b); }
                page.press(a, a, b);
                for _ in 0..page.save_choices().iter().position(|c| *c == choice).unwrap() { page.press(Button::Down, a, b); }
                match page.press(a, a, b) {
                    Action::Save { edits, .. } => {
                        assert!(!defaults || gone, "the defaults were not refused: {edits:?}");
                        emu_choice::write_system_cfg_brick(&edits, &cfg).unwrap();
                    }
                    Action::Refused => {
                        assert!(defaults && !gone, "refused: {:?}", page.note);
                        assert!(page.note.as_ref().is_some_and(|n| n.contains("mGBA")), "{:?}", page.note);
                    }
                    other => panic!("{other:?}"),
                }
                let saved = std::fs::read_to_string(&cfg).unwrap();
                assert_eq!(saved, if gone { "nes.core=fceumm\n" } else { chosen }, "defaults {defaults}, gone {gone}");
                assert_eq!(std::fs::read(&moment).unwrap(), vec![7u8; 397_888], "the moment stays");
                if gone { continue; }
                meta.set_hidden(&played, false).unwrap();
                let sys = shelf();
                emu_choice::set_cached(Cfg::choices_only(&saved));
                for g in [&game, &played] {
                    let (resolved, _) = resolve_noting_with(&sys, Some(g), inputs_for(&sys, Some(g), true, false));
                    assert_eq!(resolved.runner, Runner::new("pocket-core", "gpsp"), "shown again: {}", g.display());
                }
            }
        });
    }

    /// A 7z game goes to pocket-core as a zip does (`seven_zip`; the R36S's card has every GBA game as a 7z). Red before:
    /// every 7z stayed with RetroArch.
    /// 30.11.2026: on the R36S an unset PSP game defaults to standalone PPSSPP (`hostsys::rocknix_first`), which
    /// Kids Mode can't offer (its menus stay open): the mode's picker left every PSP game out and the child's shelf
    /// stopped at the start. Inside the mode the default is pocket-core again, which keeps the mode's moments.
    #[test]
    fn kids_mode_plays_an_unset_r36s_psp_game_built_in() {
        let emulators = vec![
            pocket_ui::emu_choice::EsEmulator { name: "ppsspp".into(), cores: vec!["ppsspp-sa".into()], default_core: Some(0) },
            pocket_ui::emu_choice::EsEmulator { name: "retroarch".into(), cores: vec!["ppsspp".into()], default_core: None },
        ];
        let sys = System { name: "psp".into(), fullname: String::new(), emulator: None, core: None, emulators, games: Vec::new(), parts: Vec::new() };
        let rom = Path::new("/nonexistent/roms/psp/Lumines (USA).iso");
        let inputs = || Inputs { pocket_core: Some("ppsspp"), pocket_cores: &[], file_ok: true, fell_back: false, default_override: None, rocknix_first: true };
        let hosted = pocket_ui::hostsys::find("psp").is_some_and(|h| h.no_states.is_none());
        let shelf = resolve_with(&sys, Some(rom), kids_inputs(inputs(), false)).runner;
        assert_eq!((shelf.emulator.as_str(), shelf.core.as_str()), ("ppsspp", "ppsspp-sa"), "the normal shelf: standalone first");
        let kids = resolve_with(&sys, Some(rom), kids_inputs(inputs(), true)).runner;
        assert_eq!((kids.emulator.as_str(), kids.core.as_str()), ("pocket-core", "ppsspp"), "inside Kids Mode: built in");
        assert!(pocket_ui::kids::route_keeps_moment("psp", &kids.emulator, &kids.core, rom, hosted).is_some(), "the mode offers it");
    }

    /// A phone page about `system` whose own player's core is `core`, not on the phone yet.
    fn phone_page(system: &str, core: &str) -> EmuChoicePage {
        use pocket_ui::emu_choice_page::{OwnCore, PhoneSubject};
        let subject = Subject {
            system: system.into(),
            system_name: system.into(),
            game: None,
            emulators: Vec::new(),
            pocket_core: Some(core.into()),
            pocket_cores: &[],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject { labels: Vec::new(), own: Some(OwnCore { core: core.into(), name: system.into(), size: 1, present: false, channel_open: true }), app_first: false, play_on: None }),
        };
        EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |r| !r.is_pocket_core())
    }

    /// The Android download's news went to whatever page was open. Start the PSP core's download, B, open
    /// N64's page: "System installed" and our player ready landed on N64, whose core was still missing. Red before: the
    /// poll marked the open page (`page.download_state` on `self.emu.page`, whatever it was about).
    #[test]
    fn a_download_marks_only_a_page_about_its_core() {
        use pocket_ui::emu_choice_page::Download;
        let mut ui = EmuChoiceUi { download: Some("ppsspp".into()), ..Default::default() };
        ui.page = Some((phone_page("n64", "mupen64plus_next"), Opener::Shelf));
        assert!(!ui.download_news(Download::Busy("40 %".into()), None), "another console's page hears nothing");
        assert!(!ui.download_news(Download::Idle, Some(true)), "nor that the download ended");
        let (n64, _) = ui.page.as_ref().unwrap();
        assert!(n64.note.is_none() && n64.download == Download::Idle, "N64's page stays as it was: {:?}", n64.note);
        assert!(!n64.subject.phone.as_ref().unwrap().own.as_ref().unwrap().present, "N64's core is still to download");
        assert!(ui.download.is_none(), "the ended download is forgotten");
        // The page about the core that downloads takes it, also opened again since.
        let mut ui = EmuChoiceUi { download: Some("ppsspp".into()), ..Default::default() };
        ui.page = Some((phone_page("psp", "ppsspp"), Opener::Settings));
        assert!(ui.download_news(Download::Busy("40 %".into()), None));
        assert!(ui.download_news(Download::Idle, Some(true)));
        let (psp, _) = ui.page.as_ref().unwrap();
        assert!(psp.subject.phone.as_ref().unwrap().own.as_ref().unwrap().present, "PSP's page: installed");
    }

    /// The Brick writes system.cfg on a thread; its failure, coming back after the page was closed and
    /// another one opened, marked that other page "Not saved." although nothing was saved there. Red before: the answer
    /// carried no page and `emu_choice_written` marked the open one.
    #[test]
    fn a_late_failed_write_marks_only_the_page_that_saved() {
        let mut ui = EmuChoiceUi::default();
        ui.page = Some((phone_page("gba", "mgba"), Opener::Settings));
        ui.opened = 1;
        let saved_by = ui.opened;
        // B, A on another console's row: a new page.
        ui.page = Some((phone_page("snes", "snes9x"), Opener::Settings));
        ui.opened += 1;
        assert!(!ui.mark_not_saved(saved_by, Cfg::default), "the SNES page saved nothing");
        assert!(ui.page.as_ref().unwrap().0.note.is_none());
        // The page that saved, still open: it says so.
        assert!(ui.mark_not_saved(ui.opened, Cfg::default));
        assert_eq!(ui.page.as_ref().unwrap().0.note.as_deref(), Some("Not saved."));
        // No page open: nothing to mark (the warning still tells the player).
        ui.page = None;
        assert!(!ui.mark_not_saved(ui.opened, Cfg::default));
    }

    /// In the Cabinet a Genesis game's X More › Console page, START opened the merged Mega Drive shelf's
    /// Runs on; saving there changed the `megadrive` folder, not the game's `genesis`. Red before: START always took the
    /// shelf's id.
    #[test]
    fn start_on_a_console_page_from_a_card_is_the_games_folder_systems() {
        let part = pocket_ui::library::Part { name: "genesis".into(), fullname: "Sega Genesis".into(), folders: vec![PathBuf::from("/roms/genesis")], emulator: None, core: None, emulators: Vec::new() };
        let shelf = System { name: "megadrive".into(), fullname: "Mega Drive".into(), emulator: None, core: None, emulators: Vec::new(), games: Vec::new(), parts: vec![part] };
        assert_eq!(console_choice_id(&shelf, Some(Path::new("/roms/genesis/Sonic (USA).md"))), "genesis");
        assert_eq!(console_choice_id(&shelf, Some(Path::new("/roms/megadrive/Sonic (Japan).md"))), "megadrive");
        assert_eq!(console_choice_id(&shelf, None), "megadrive", "a console page of the shelf itself");
    }

    #[test]
    fn a_7z_game_is_pocket_cores_as_a_zip_is() {
        let system = |name: &str| System { name: name.into(), fullname: String::new(), emulator: None, core: None, emulators: Vec::new(), games: Vec::new(), parts: Vec::new() };
        for (sys, game) in [("gba", "Pocket Demo (World).7z"), ("gba", "Pocket Demo (World).zip"), ("gba", "Pocket Demo (World).gba"), ("nds", "Pocket Demo.7z"), ("snes", "Pocket Demo.7Z")] {
            assert!(inputs_for(&system(sys), Some(Path::new(game)), true, false).file_ok, "{sys} {game}");
        }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn baseos_pico8_defaults_to_native_when_installed_and_keeps_fake08_as_choice() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_PICO8_CHOICE";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = PathBuf::from(dir);
            let roms = dir.join("roms");
            let es = dir.join("es_systems.cfg");
            let systems = pocket_ui::library::load(&es).unwrap();
            let pico = systems.iter().find(|s| s.name == "pico-8").expect("pico-8 in BaseOS es_systems.cfg");
            let cart = roms.join("pico-8/Celeste.p8.png");
            let splore = roms.join("pico-8/Splore.png");
            let empty_cfg = Cfg::default();

            let resolve_cfg = |sys: &System, path: Option<&Path>, cfg: &Cfg| {
                let i = inputs_for(sys, path, true, false);
                let ctx = emu_choice::Ctx {
                    system: &sys.name,
                    emulators: &sys.emulators,
                    pocket_core: i.pocket_core,
                    pocket_cores: i.pocket_cores,
                    file_ok: i.file_ok,
                    fell_back: i.fell_back,
                    default_override: i.default_override,
                    rocknix_first: i.rocknix_first,
                };
                let file = path.and_then(|p| p.file_name()).and_then(|n| n.to_str());
                (emu_choice::resolve(&ctx, cfg, file), emu_choice::choices(&ctx))
            };

            // 1. Without pico8_64 + pico8.dat (or with empty/non-ELF pico8_64): defaults cleanly to pocket-core/fake08.
            let (res_no_bin, _) = resolve_cfg(pico, Some(&cart), &empty_cfg);
            assert_eq!(res_no_bin.runner, Runner::new("pocket-core", "fake08"));
            assert!(!emu_choice::installed(&Runner::new("pico-8", ""), "pico-8", |p| p.exists()));

            std::fs::write(roms.join("pico-8/pico8_64"), b"").unwrap();
            std::fs::write(roms.join("pico-8/pico8.dat"), b"data").unwrap();
            let (res_empty_bin, _) = resolve_cfg(pico, Some(&cart), &empty_cfg);
            assert_eq!(res_empty_bin.runner, Runner::new("pocket-core", "fake08"), "empty pico8_64 must stay on FAKE-08");

            // 2. With valid AArch64 ELF pico8_64 + pico8.dat + pico8-run: defaults to Standalone pico-8 and keeps FAKE-08 selectable!
            let mut valid_elf = vec![0u8; 64 + 56 + 16];
            let total = valid_elf.len() as u64;
            let base_vaddr: u64 = 0x0040_0000;
            valid_elf[..7].copy_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1]);
            valid_elf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
            valid_elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
            valid_elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
            valid_elf[24..32].copy_from_slice(&(base_vaddr + 120).to_le_bytes()); // e_entry
            valid_elf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
            valid_elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
            valid_elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
            valid_elf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
            valid_elf[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
            valid_elf[68..72].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
            valid_elf[72..80].copy_from_slice(&0u64.to_le_bytes()); // p_offset
            valid_elf[80..88].copy_from_slice(&base_vaddr.to_le_bytes()); // p_vaddr
            valid_elf[88..96].copy_from_slice(&base_vaddr.to_le_bytes()); // p_paddr
            valid_elf[96..104].copy_from_slice(&total.to_le_bytes()); // p_filesz
            valid_elf[104..112].copy_from_slice(&total.to_le_bytes()); // p_memsz
            valid_elf[112..120].copy_from_slice(&0x1000u64.to_le_bytes()); // p_align
            std::fs::write(roms.join("pico-8/pico8_64"), &valid_elf).unwrap();
            let (res_native, choices_native) = resolve_cfg(pico, Some(&cart), &empty_cfg);
            assert_eq!(res_native.runner, Runner::new("pico-8", ""));
            assert_eq!(emu_choice::label(&res_native.runner, &pico.emulators), "Standalone · PICO-8");
            assert!(choices_native.contains(&Runner::new("pico-8", "")), "{choices_native:?}");
            assert!(choices_native.contains(&Runner::new("pocket-core", "fake08")), "{choices_native:?}");
            assert_eq!(
                choices_native.iter().filter(|r| r.emulator == "pico-8").count(),
                1,
                "native pico-8 must appear once in Runs on: {choices_native:?}"
            );
            assert!(emu_choice::installed(&Runner::new("pico-8", ""), "pico-8", |p| p.exists()));

            // 2b. Archive carts (.zip / .7z) MUST stay on FAKE-08 even when native pico8_64 is installed!
            let zip_cart = roms.join("pico-8/Bundle.zip");
            let seven_z_cart = roms.join("pico-8/Bundle.7z");
            assert_eq!(resolve_cfg(pico, Some(&zip_cart), &empty_cfg).0.runner, Runner::new("pocket-core", "fake08"));
            assert_eq!(resolve_cfg(pico, Some(&seven_z_cart), &empty_cfg).0.runner, Runner::new("pocket-core", "fake08"));

            // 3. Console-wide FAKE-08 choice plays regular carts on FAKE-08, while Splore ALWAYS uses native pico-8!
            let fake08_cfg = Cfg::parse("pico-8.emulator=pocket-core\npico-8.core=fake08\n");
            let (res_cart_fake, _) = resolve_cfg(pico, Some(&cart), &fake08_cfg);
            assert_eq!(res_cart_fake.runner, Runner::new("pocket-core", "fake08"));
            let (res_splore, _) = resolve_cfg(pico, Some(&splore), &fake08_cfg);
            assert_eq!(res_splore.runner, Runner::new("pico-8", ""), "Splore must always resolve to native pico-8");

            // 4. Dreamcast on BaseOS: flycast stays default, nodosumi is offered cleanly alongside it.
            let dc = systems.iter().find(|s| s.name == "dreamcast").expect("dreamcast in BaseOS es_systems.cfg");
            let dc_game = roms.join("dreamcast/Sonic.chd");
            let (res_dc, choices_dc) = resolve_cfg(dc, Some(&dc_game), &empty_cfg);
            assert_eq!(res_dc.runner, Runner::new("pocket-core", "flycast"), "Dreamcast default must stay flycast");
            assert!(choices_dc.contains(&Runner::new("pocket-core", "flycast")), "{choices_dc:?}");
            assert!(choices_dc.contains(&Runner::new("pocket-core", "nodosumi")), "{choices_dc:?}");
            assert_eq!(emu_choice::core_label("nodosumi"), "Nodosumi");
            let nodo_cfg = Cfg::parse("dreamcast.emulator=pocket-core\ndreamcast.core=nodosumi\n");
            let (res_dc_nodo, _) = resolve_cfg(dc, Some(&dc_game), &nodo_cfg);
            assert_eq!(res_dc_nodo.runner, Runner::new("pocket-core", "nodosumi"));
            return;
        }
        let dir_guard = tempfile::tempdir().unwrap();
        let dir = dir_guard.path();
        let roms = dir.join("roms");
        std::fs::create_dir_all(roms.join("bios")).unwrap();
        std::fs::create_dir_all(roms.join("pico-8")).unwrap();
        std::fs::create_dir_all(roms.join("dreamcast")).unwrap();
        std::fs::write(roms.join("pico-8/Celeste.p8.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        std::fs::write(roms.join("dreamcast/Sonic.chd"), b"chd").unwrap();
        let launcher = dir.join("pico8-run");
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
        let es = dir.join("es_systems.cfg");
        let cfg = include_str!("../deploy/baseos/es_systems.cfg").replace("/storage/roms", &roms.to_string_lossy());
        std::fs::write(&es, cfg).unwrap();

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["app_emu_choice::tests::baseos_pico8_defaults_to_native_when_installed_and_keeps_fake08_as_choice", "--exact"])
            .env(CHILD, dir)
            .env("POCKETUI_HOST", "baseos")
            .env("POCKETUI_BIOS", roms.join("bios"))
            .env("BRICK_PICO8_RUN", &launcher)
            .env_remove("POCKETUI_PICO8_BIN")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }
}
