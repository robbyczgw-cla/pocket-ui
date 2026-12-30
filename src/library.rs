//! Game library read from ROCKNIX's es_systems.cfg: systems, their ROM folders and default cores.

use crate::background_io as fs;
use std::path::{Path, PathBuf};

#[path = "library_systems.rs"]
mod system_list;
pub use system_list::{issues as system_list_issues, status as system_list_status, Fallback as SystemListFallback, Issue as SystemListIssue, Status as SystemListStatus};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct System {
    /// Short id, also the runemu platform (`-P`), e.g. "gbc".
    pub name: String,
    pub fullname: String,
    pub emulator: Option<String>,
    pub core: Option<String>,
    /// Every emulator and core es_systems.cfg lists for the system: what "Runs on" offers (`emu_choice`).
    pub emulators: Vec<crate::emu_choice::EsEmulator>,
    pub games: Vec<Game>,
    /// The other folders of a console sold under regional names (`region_pairs`): `genesis` and `megadrive-japan` on the
    /// Mega Drive's shelf. Their games are in `games`; each keeps its own system for its start, saves and pictures
    /// (`System::for_game`). Empty for every other shelf.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

/// A folder of a merged shelf with its own es_systems.cfg entry (`System::parts`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Part {
    /// Its system id ("genesis").
    pub name: String,
    pub fullname: String,
    /// Its folder and the folders of another card read as it (`foreign_folders`).
    pub folders: Vec<PathBuf>,
    pub emulator: Option<String>,
    pub core: Option<String>,
    pub emulators: Vec<crate::emu_choice::EsEmulator>,
}

impl System {
    /// The part of a merged shelf that the game at `path` is in (`region_pairs`), if any.
    pub fn part_for(&self, path: &Path) -> Option<&Part> {
        self.parts.iter().filter(|p| p.folders.iter().any(|d| path.starts_with(d))).max_by_key(|p| p.folders.iter().filter(|d| path.starts_with(d)).map(|d| d.as_os_str().len()).max())
    }

    /// The system id of the game at `path`: its part's ("genesis"), else the shelf's.
    pub fn own_id(&self, path: &Path) -> &str {
        self.part_for(path).map_or(self.name.as_str(), |p| p.name.as_str())
    }

    /// The system the game at `path` starts as: on a merged shelf a game in another folder is that folder's system,
    /// with its own emulators and default (`-P genesis`, what es_systems.cfg and Runs on say for it); otherwise the
    /// shelf itself, not copied.
    pub fn for_game(&self, path: &Path) -> std::borrow::Cow<'_, System> {
        match self.part_for(path) {
            None => std::borrow::Cow::Borrowed(self),
            Some(p) => std::borrow::Cow::Owned(System {
                name: p.name.clone(),
                fullname: self.fullname.clone(),
                emulator: p.emulator.clone(),
                core: p.core.clone(),
                emulators: p.emulators.clone(),
                games: Vec::new(),
                parts: Vec::new(),
            }),
        }
    }

    /// What has its own emulator choice on this shelf: the shelf itself, or on a merged one (`region_pairs`) the lead's
    /// folder and each part with games, each as a system with its own emulators, default and games (`megadrive` and
    /// `genesis`: Settings › Games › Emulators lists both). A shelf without parts is itself, not copied.
    pub fn choice_systems(&self) -> Vec<std::borrow::Cow<'_, System>> {
        if self.parts.is_empty() {
            return vec![std::borrow::Cow::Borrowed(self)];
        }
        let lead: Vec<Game> = self.games.iter().filter(|g| self.part_for(&g.path).is_none()).cloned().collect();
        let mut out = Vec::new();
        if !lead.is_empty() {
            out.push(std::borrow::Cow::Owned(System { games: lead, parts: Vec::new(), ..self.clone_head() }));
        }
        out.extend(self.parts.iter().filter_map(|p| self.part_system(&p.name)).map(std::borrow::Cow::Owned));
        out
    }

    /// The part `id` of a merged shelf as a system of its own, with its games; None for an id that is no part with games.
    pub fn part_system(&self, id: &str) -> Option<System> {
        let p = self.parts.iter().find(|p| p.name == id)?;
        let games: Vec<Game> = self.games.iter().filter(|g| self.part_for(&g.path).is_some_and(|q| q.name == id)).cloned().collect();
        (!games.is_empty()).then(|| System {
            name: p.name.clone(),
            fullname: p.fullname.clone(),
            emulator: p.emulator.clone(),
            core: p.core.clone(),
            emulators: p.emulators.clone(),
            games,
            parts: Vec::new(),
        })
    }

    /// The shelf's own facts without games or parts.
    fn clone_head(&self) -> System {
        System { name: self.name.clone(), fullname: self.fullname.clone(), emulator: self.emulator.clone(), core: self.core.clone(), emulators: self.emulators.clone(), games: Vec::new(), parts: Vec::new() }
    }
}

/// ROCKNIX entries that are apps rather than game systems; they belong in settings, not on the shelf.
/// ("moonlight" is Home's "PC streaming" entry, `moonlight.rs`: the `.sh` scripts ROCKNIX's menu writes for it
/// don't start through runemu.sh. "imageviewer" is ES's "Screenshots" on `/storage/roms/screenshots`, where HOME + A
/// keeps its pictures: they are Settings → Screen & sound → Screenshots, `gallery.rs`, never games. "mplayer" and "videos"
/// are ES's film players: films are Pocket Media's.)
const NOT_GAMES: &[&str] = &["tools", "music", "moonlight", "imageviewer", "mplayer", "videos"];

/// Whether an entry of the system list holds no games, by its name or because its folder is Pocket Media's. Asked before
/// the folder or a kept list of it is read.
fn holds_no_games(name: &str, folder: &str) -> bool {
    NOT_GAMES.contains(&name) || crate::pocket_media::library::is_media_system(Path::new(folder))
}

/// Takes out of a list kept by an earlier version what is Pocket Media's: such a list knows its games' files, not the
/// folders of their systems. A system left without a game goes with them, as it does when the folders are read.
pub fn drop_media(systems: &mut Vec<System>) {
    systems.retain_mut(|s| {
        if NOT_GAMES.contains(&s.name.as_str()) {
            return false;
        }
        let before = s.games.len();
        s.games.retain(|g| !g.path.to_str().is_some_and(|p| crate::document_library::is_media_document("", p)));
        s.games.len() == before || !s.games.is_empty()
    });
}

/// Entries the device brings itself (the Odin's Steam list, PortMaster's own launcher): they are on Home but not the
/// player's games, so the first-start pages leave them out of "your games" (first-start walk 2026-11-04).
pub fn supplied_by_device(system_id: &str, path: &Path) -> bool {
    system_id.eq_ignore_ascii_case("steam")
        || (system_id.eq_ignore_ascii_case("ports") && path.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("portmaster")))
}

/// `supplied_by_device` for a path alone (the folder name is the system's): Setup knows its games by path.
pub fn path_supplied_by_device(path: &Path) -> bool {
    let folder = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    supplied_by_device(folder, path)
}

/// Loads every system from `es_systems` that has at least one game, sorted by full name.
pub fn load(es_systems: &Path) -> Result<Vec<System>, String> {
    load_with(es_systems, None)
}

/// Whether the checksum cache may be read for cartridge names (`names_ready`).
static NAMES_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(crate) static NAMES_READY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The app has read its games' checksums once: lists made from now on show a cartridge by the name its checksum gave
/// ("Supar Mario Land 2" is "Super Mario Land 2"). Before, a list shows file names, as it did before the checksums.
pub fn names_ready(on: bool) {
    NAMES_READY.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether cached cartridge checksum names are currently applied during [`load_with`].
pub fn names_are_ready() -> bool {
    NAMES_READY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Where the EmulationStation gamelists are read from and cached while the list is made (`gamelist`).
pub struct Gamelists<'a> {
    pub data_dir: &'a Path,
    pub places: &'a crate::gamelist::Locations,
}

/// [`load`], with the names a game's `gamelist.xml` gives a cryptic file name (`gamelist::better_name`) when
/// `gamelists` says where to look. The names are in the list before it is sorted and told apart, and so in the cache,
/// the search, Recent and Favorites, which all follow the list.
pub fn load_with(es_systems: &Path, gamelists: Option<&Gamelists>) -> Result<Vec<System>, String> {
    load_with_known(es_systems, gamelists, names_are_ready())
}

/// [`load_with`] with explicit control over whether cached cartridge checksum names are applied.
pub fn load_with_known(es_systems: &Path, gamelists: Option<&Gamelists>, use_cartridge_names: bool) -> Result<Vec<System>, String> {
    let (xml, _) = system_list::read(es_systems);
    let doc = roxmltree::Document::parse(&xml).map_err(|e| format!("{}: {e}", es_systems.display()))?;
    let child_text = |node: roxmltree::Node, tag: &str| {
        node.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).map(|t| t.trim().to_string())
    };

    // Folders of another card ("Game Boy Advance (GBA)", "Sega Genesis") that are a system's, read in place (`foreign_folders`).
    let foreign = foreign_by_system(es_systems);
    // The RomM games each system's shelf has that are not on the card, published when the whole read is through
    // (`romm_shelf`: the art downloads leave them out while Box art is for downloaded games).
    let remote_seen: std::cell::RefCell<std::collections::HashMap<String, Vec<PathBuf>>> = Default::default();
    // Show games: Downloaded (`romm_shelf`) keeps them off the shelf, aside for Search; read once per read of the library.
    let downloaded_only = std::cell::OnceCell::new();
    let off_shelf: std::cell::RefCell<Vec<System>> = Default::default();
    // Checksum/serial cache loaded at most once across all systems in this scan.
    let known_lookup = std::cell::RefCell::new(crate::rom_id::KnownLookup::default());
    let systems: Vec<(System, Vec<PathBuf>)> = doc
        .descendants()
        .filter(|n| n.has_tag_name("system"))
        .filter_map(|sys| {
            let path = child_text(sys, "path")?;
            let name = child_text(sys, "name").filter(|n| !holds_no_games(n, &path))?;
            let path = PathBuf::from(path);
            let mut exts: Vec<String> = child_text(sys, "extension")
                .unwrap_or_default()
                .split_whitespace()
                .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                .collect();
            let (emulator, core) = default_core(sys);
            // Systems pocket-core hosts may list more: DOS zips, game folders (`hostsys`).
            exts.extend(crate::hostsys::shelf_extensions(&name).iter().map(|e| e.to_string()));
            let data_dir = gamelists.map(|g| g.data_dir);
            let others = foreign.get(&name).map_or(&[][..], Vec::as_slice);
            let mut games = games_in_folders(&name, &path, others, |dir| scan_for_cached(&name, dir, &exts, data_dir));
            let roms = path.parent().unwrap_or(Path::new("/storage/roms"));
            let mut system_dirs = vec![path.clone()];
            for d in others {
                if !system_dirs.contains(d) {
                    system_dirs.push(d.clone());
                }
            }
            // The names the gamelist gives are kept as they are; the others are file names, cased for the shelf below.
            let mut from_list = std::collections::HashSet::new();
            if name == "pico-8" {
                for scan_dir in &system_dirs {
                    for fav in crate::pico8_splore::favourites_for(scan_dir, &games) {
                        from_list.insert(fav.path.clone());
                        games.push(fav);
                    }
                }
                // BaseOS has no init script creating Splore.png on FAT32: synthesize a read-only
                // Splore entry whenever official AArch64 pico8_64 + pico8.dat + launcher are ready.
                if crate::device::baseos_host()
                    && crate::pico8_splore::baseos_native_ready(roms)
                    && !games.iter().any(|g| crate::hostsys::is_splore(&g.path))
                {
                    let splore_path = path.join("Splore.png");
                    from_list.insert(splore_path.clone());
                    games.push(Game { name: "Splore".into(), path: splore_path });
                }
            }
            let numbered_titles = name == "snes";
            {
                let data = gamelists.map(|g| crate::gamelist::system(g.data_dir, g.places, &name, &path));
                for game in games.iter_mut().filter(|_| data.is_some() || numbered_titles) {
                    let without_number = numbered_titles.then(|| collection_title(&game.name)).flatten();
                    // `display_name` already took a "0239 " off: the gamelist's name still counts for such a file.
                    let numbered = without_number.is_some()
                        || (numbered_titles && game.path.file_stem().and_then(|s| s.to_str()).is_some_and(crate::library_names::has_release_number));
                    let better = data.as_ref().and_then(|entries| entries.get(&game.path)).and_then(|e| {
                        if numbered { crate::gamelist::usable_name(&e.name, None) }
                        else { crate::gamelist::better_name(&game.name, &e.name) }
                    });
                    if let Some(better) = better {
                        game.name = better;
                        from_list.insert(game.path.clone());
                    } else if let Some(title) = without_number {
                        game.name = title.to_string();
                    }
                }
            }
            // The paired RomM server's games (`romm`): one that came from there keeps RomM's name, and the ones not on the card
            // yet stand at the path their download will have (Settings → Games → RomM).
            let mut off = Vec::new();
            if let Some(g) = gamelists {
                let names = crate::romm::names_in(g.data_dir, &name);
                if !names.is_empty() {
                    for game in games.iter_mut() {
                        if from_list.contains(&game.path) {
                            continue;
                        }
                        if let Some(n) = game.path.file_name().and_then(|f| f.to_str()).and_then(|f| names.get(&f.to_lowercase())) {
                            game.name = n.clone();
                            from_list.insert(game.path.clone());
                        }
                    }
                    let remote = crate::romm::not_on_card(g.data_dir, &name, &path, &games);
                    remote_seen.borrow_mut().entry(name.clone()).or_default().extend(remote.iter().map(|g| g.path.clone()));
                    if *downloaded_only.get_or_init(|| crate::romm_shelf::Prefs::load(g.data_dir).games_downloaded_only()) {
                        off = remote;
                    } else {
                        from_list.extend(remote.iter().map(|g| g.path.clone()));
                        games.extend(remote);
                    }
                }
            }
            // A game the checksum (cartridges, `rom_id`) or the serial (PlayStation discs, `disc_serial`) named shows that
            // name: "SLES_556.73.Something" is "Final Fantasy VII", "Supar Mario Land 2" is "Super Mario Land 2" and
            // "Metroid - Fusoin" that is really Advance Wars says so (new-user test 2026-10-30: the cover said one
            // game, the title another). A gamelist's name comes first; the name is read from the card only (no image,
            // nothing downloaded), so the scan stays quick. A file name that only differs in case, tags and
            // punctuation keeps its own spelling.
            // A cartridge's name waits until the app has had its checksums read once (`names_ready`): the first list of a
            // start stays as quick as ever and never waits for the checksum file.
            // An arcade set ("sf2ce.zip") shows its title from the FBNeo list on the card (`arcade_names::shelf_titles`):
            // "Street Fighter II': Champion Edition", read from the card only; before the list's first download, the
            // file's name.
            let arcade = crate::arcade_names::is_arcade(&name);
            let identifiable = arcade || crate::disc_serial::dat(&name).is_some() || (crate::rom_id::dat_name(&name).is_some() && use_cartridge_names);
            if let Some(g) = gamelists.filter(|_| identifiable) {
                let identifiable: Vec<(String, PathBuf)> = games.iter().filter(|g| !from_list.contains(&g.path)).map(|g| (name.clone(), g.path.clone())).collect();
                if arcade {
                    take_arcade_titles(&mut games, &crate::arcade_names::shelf_titles(&crate::arcade_names::known(g.data_dir, &identifiable)));
                } else {
                    take_known_names(&mut games, &known_lookup.borrow_mut().lookup(g.data_dir, &identifiable));
                }
            }
            sort_games(&mut games);
            tell_apart(&mut games, numbered_titles);
            for game in games.iter_mut().filter(|g| !from_list.contains(&g.path)) {
                game.name = title_case(&game.name);
            }
            let mut folders = vec![path.clone()];
            folders.extend(foreign.get(&name).into_iter().flatten().cloned());
            let system = System {
                // A few systems get pocket-ui's own name instead of ES's (`system_names::own_long`), in the player's language.
                fullname: crate::system_names::own_long(&name).map(crate::i18n::tr)
                    .or_else(|| child_text(sys, "fullname")).unwrap_or_else(|| crate::document_library::system_name(&name)),
                name,
                emulator,
                core,
                emulators: crate::emu_choice::parse_emulators(sys),
                games: Vec::new(),
                parts: Vec::new(),
            };
            if !off.is_empty() {
                sort_games(&mut off);
                off_shelf.borrow_mut().push(System { games: off, ..system.clone() });
            }
            (!games.is_empty()).then(|| (System { games, ..system }, folders))
        })
        .collect();
    let mut systems = join_same_systems(join_region_pairs(systems));
    name_region_pairs(&mut systems);
    systems.sort_by_key(|s| s.fullname.to_lowercase());
    fs::check().map_err(|e| e.to_string())?;
    learn_names(&systems);
    if gamelists.is_some() {
        crate::romm_shelf::publish_remote(remote_seen.into_inner());
        crate::romm_shelf::publish_off_shelf(off_shelf.into_inner());
    }
    Ok(systems)
}

/// The names the checksums or serials gave (`rom_id::known`, by path) onto `games`; a name that only differs from the
/// file's in case, tags and punctuation leaves the file's spelling. By the map, not a search through `games` for every
/// name: that was quadratic, 13,500 identified SNES games were 90 million path comparisons on a 1 GB handheld.
fn take_known_names(games: &mut [Game], known: &crate::rom_id::Names) {
    if known.is_empty() {
        return;
    }
    for game in games.iter_mut() {
        if let Some(title) = known.get(&game.path) {
            let proper = crate::disc_serial::shelf_name(title);
            if crate::covers::normalize(&proper) != crate::covers::normalize(&game.name) {
                game.name = proper;
            }
        }
    }
}

/// The arcade sets' titles (`arcade_names::shelf_titles`, by path, already as shown) onto `games`.
fn take_arcade_titles(games: &mut [Game], titles: &crate::rom_id::Names) {
    for game in games.iter_mut() {
        if let Some(title) = titles.get(&game.path) {
            game.name = title.clone();
        }
    }
}

/// The folders of a console sold under regional names are one shelf (`region_pairs`): the games of `genesis` and
/// `megadrive-japan` stand on the Mega Drive's, nothing moves on the card. The shelf is the main id's entry when the
/// card has it (else the pair's first that has games), with its facts; every other entry of the pair becomes a part
/// with its own (`System::parts`), so each game still starts, saves and finds its pictures as its folder's system.
fn join_region_pairs(systems: Vec<(System, Vec<PathBuf>)>) -> Vec<System> {
    let mut out: Vec<System> = Vec::with_capacity(systems.len());
    // The shelf of each pair: the main id if it has games, else the one first in the pair's order.
    let lead = |pair: &crate::region_pairs::Pair| pair.ids.iter().find(|id| systems.iter().any(|(s, _)| s.name == **id)).copied();
    let leads: Vec<(&'static str, &'static str)> = crate::region_pairs::PAIRS.iter().filter_map(|p| Some((p.key, lead(p)?))).collect();
    let mut later: Vec<(System, Vec<PathBuf>)> = Vec::new();
    for (s, folders) in systems {
        let is_part = crate::region_pairs::pair_of(&s.name).and_then(|p| leads.iter().find(|(k, _)| *k == p.key)).is_some_and(|(_, l)| *l != s.name);
        if is_part {
            later.push((s, folders));
        } else {
            out.push(s);
        }
    }
    for (s, folders) in later {
        let shelf = out.iter_mut().find(|o| crate::region_pairs::same_shelf(&o.name, &s.name) && crate::region_pairs::pair_of(&o.name).is_some()).expect("the pair's lead is in the list");
        let have: std::collections::HashSet<PathBuf> = shelf.games.iter().map(|g| g.path.clone()).collect();
        shelf.games.extend(s.games.into_iter().filter(|g| !have.contains(&g.path)));
        match shelf.parts.iter_mut().find(|p| p.name == s.name) {
            Some(p) => p.folders.extend(folders),
            None => shelf.parts.push(Part { name: s.name, fullname: s.fullname, folders, emulator: s.emulator, core: s.core, emulators: s.emulators }),
        }
        sort_games(&mut shelf.games);
        let numbered = shelf.name == "snes";
        tell_apart(&mut shelf.games, numbered);
    }
    out
}

/// A shelf of a console sold under regional names shows the name the player chose (Settings → Look → Cozy extras), or
/// the one for the device's language and time zone (`region_pairs`), merged or not.
pub fn name_region_pairs(systems: &mut [System]) {
    for s in systems.iter_mut() {
        if let Some(n) = crate::region_pairs::current(&s.name) {
            s.fullname = n.long.to_string();
        }
    }
}

/// Entries of one system in several folders are one system on the shelf (Android's handheld view lists a system's folder on
/// internal storage and on a card, `android_handheld::es_systems`): the first entry's facts, the games of all, in name order.
fn join_same_systems(systems: Vec<System>) -> Vec<System> {
    let mut out: Vec<System> = Vec::with_capacity(systems.len());
    for s in systems {
        match out.iter_mut().find(|o| o.name == s.name) {
            Some(first) => {
                let mut have: std::collections::HashSet<PathBuf> = first.games.iter().map(|g| g.path.clone()).collect();
                first.games.extend(s.games.into_iter().filter(|g| have.insert(g.path.clone())));
                sort_games(&mut first.games);
                tell_apart(&mut first.games, first.name == "snes");
            }
            None => out.push(s),
        }
    }
    out
}

/// How often `read_sources` ran in this process: it parses es_systems.cfg and lists the card's ROM folders, so a caller
/// that asks per game (Easy's moment list at the start) shows up in its log line (`App::big_game_list`).
static SOURCE_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn source_reads() -> usize {
    SOURCE_READS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Every ROM folder of the card `es_systems` describes as (system id, folder): the systems' own and the folders of another
/// card that are a system's (`foreign_folders`). What the gamelists and picture folders are read from.
pub fn read_sources(es_systems: &Path) -> Vec<(String, PathBuf)> {
    SOURCE_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let catalog = all_systems(es_systems).unwrap_or_default();
    let mut sources: Vec<(String, PathBuf)> = catalog.iter().map(|s| (s.id.clone(), s.path.clone())).collect();
    sources.extend(other_folders(roms_root(&catalog).as_deref(), &catalog));
    sources
}

/// `other_folders` of the card `es_systems` describes, by system id.
fn foreign_by_system(es_systems: &Path) -> std::collections::HashMap<String, Vec<PathBuf>> {
    let mut by_system: std::collections::HashMap<String, Vec<PathBuf>> = Default::default();
    let Ok(catalog) = all_systems(es_systems) else { return by_system };
    for (id, dir) in other_folders(roms_root(&catalog).as_deref(), &catalog) {
        by_system.entry(id).or_default().push(dir);
    }
    by_system
}

/// All library roots where shelf games may live alongside `roms`: `roms` itself, ROCKNIX's
/// internal backing `games-internal/roms` when distinct, and any mounted second-slot games card
/// (`games_card_root`).
pub fn library_roots(roms: &Path) -> Vec<PathBuf> {
    let mut out = vec![roms.to_path_buf()];
    if roms.file_name().is_some_and(|n| n == "roms") {
        let internal = roms.with_file_name("games-internal").join("roms");
        if dir_identity(&internal).is_some_and(|id| Some(id) != dir_identity(roms)) {
            out.push(internal);
        }
    }
    if let Some(top) = games_card_root().filter(|t| t.as_path() != roms) {
        if !out.contains(&top) {
            out.push(top);
        }
    }
    out
}

/// The folders read besides the systems' own: another card's in `roms` (`foreign_folders`) and those at the top of a games
/// card of another system in the second slot (`card_folders`).
pub fn other_folders(roms: Option<&Path>, catalog: &[SysInfo]) -> Vec<(String, PathBuf)> {
    let mut out = roms.map(|r| foreign_folders(r, catalog)).unwrap_or_default();
    if let Some(roms) = roms.filter(|p| p.file_name().is_some_and(|n| n == "roms")) {
        // When ROCKNIX binds the external card over roms, its internal backing directory is still readable.
        // foreign_folders skips the backing directory's systems when roms is already bound to them.
        let internal = roms.with_file_name("games-internal").join("roms");
        if dir_identity(&internal).is_some_and(|id| Some(id) != dir_identity(roms)) {
            out.extend(foreign_folders(&internal, catalog));
        }
    }
    if let Some(top) = games_card_root().filter(|t| roms != Some(t.as_path())) {
        out.extend(card_folders(&top, catalog));
    }
    out
}

/// Where the image's `games-card.sh` names the top of a games card it mounted as it is (docs/OTHER-LAYOUTS.md, "ArkOS cards").
pub const GAMES_CARD_MARKER: &str = "/run/pocket-ui/games-card-root";

/// The top of a games card of another system in the second slot, read where its folders are: ArkOS, dArkOS and the R36S's
/// stock cards keep them there (`/gba`, `/psx`, `/bios`), not in a `roms` folder. The image's `games-card.sh` mounts such a
/// card without ROCKNIX's `roms` folder and writes its top into [`GAMES_CARD_MARKER`]; `POCKETUI_GAMES_CARD_ROOT` stands in
/// for the marker (tests, the virtual device). None without a card, or when the folder is gone (the card came out).
pub fn games_card_root() -> Option<PathBuf> {
    let named = std::env::var("POCKETUI_GAMES_CARD_ROOT").ok().filter(|v| !v.trim().is_empty())
        .or_else(|| fs::read_to_string(GAMES_CARD_MARKER).ok().and_then(|t| t.lines().next().map(str::to_string)))?;
    Some(PathBuf::from(named.trim())).filter(|p| p.is_absolute() && fs::is_dir(p))
}

/// The folders at the top of a games card that are a system's, read in place like another card's (`foreign_folders`): its
/// `gba` is read as Game Boy Advance, `turbografx` as PC Engine. Its `ports` stay unread: ArkOS's port scripts start
/// ArkOS's own programs, which this system doesn't have. `bios` is no system (its files are copied to the system's BIOS
/// folder when the card is mounted).
pub fn card_folders(top: &Path, catalog: &[SysInfo]) -> Vec<(String, PathBuf)> {
    foreign_folders(top, catalog).into_iter().filter(|(id, _)| id != "ports").collect()
}

/// Tells the interface that these are names of games (`i18n::learn_names`): a game called "Black" or "Time to Play"
/// is painted as it is in German, not as the table's word. Every list of games is made by `load_with` or read by
/// `library_cache::read`, and both call this; the names made from a file name elsewhere (`shelf_name`) learn their own.
pub fn learn_names(systems: &[System]) {
    crate::i18n::learn_names(systems.iter().flat_map(|s| s.games.iter().map(|g| g.name.as_str())));
    // And where the parts of merged shelves are: a cover or a state of a game in `genesis/` is looked for under its own
    // system, whatever shelf id a caller passes (`region_pairs::own_system`).
    for p in systems.iter().flat_map(|s| &s.parts) {
        crate::region_pairs::learn(&p.name, &p.folders);
    }
}

/// Takes the games the player hid (`library_meta`, "Hide from the shelf" on the card) out of `systems`, and a system
/// left without games with them, as `load` leaves out a system without games. Every list, the search, Curator and the
/// web companion are made from what is left, so a hidden game is gone from all of them at once.
pub fn without_hidden(systems: &mut Vec<System>, hidden: &std::collections::HashSet<PathBuf>) {
    if hidden.is_empty() {
        return;
    }
    for s in systems.iter_mut() {
        s.games.retain(|g| !hidden.contains(&g.path));
    }
    systems.retain(|s| !s.games.is_empty());
}

/// The games in a system's ROM folder `path` and in the folders of another card read as it (`others`, `foreign_folders`):
/// what the shelf shows of the card, before names, RomM and hiding. `scan` reads one of them.
fn games_in_folders(system: &str, path: &Path, others: &[PathBuf], scan: impl Fn(&Path) -> Vec<Game>) -> Vec<Game> {
    let mut games = scan(path);
    let mut have: std::collections::HashSet<PathBuf> = games.iter().map(|g| g.path.clone()).collect();
    for dir in others {
        let next = scan(dir);
        if path.parent() == dir.parent() {
            games.extend(next.into_iter().filter(|g| have.insert(g.path.clone())));
            continue;
        }
        // A copy on the other card has the same relative filename and extension.
        // Keep the established path so its history and saves still identify it.
        let existing: std::collections::HashSet<_> = games.iter()
            .filter_map(|g| g.path.strip_prefix(path).ok())
            .map(|p| p.to_string_lossy().to_lowercase()).collect();
        games.extend(next.into_iter().filter(|g| {
            let relative = g.path.strip_prefix(dir).expect("scanned inside this folder");
            !existing.contains(&relative.to_string_lossy().to_lowercase()) && have.insert(g.path.clone())
        }));
    }
    games.retain(|g| !crate::hostsys::not_a_game(system, &g.path));
    let listed: Vec<PathBuf> = games.iter().map(|g| g.path.clone()).collect();
    let roms = path.parent().unwrap_or(Path::new("/storage/roms"));
    let mut seen: std::collections::HashSet<PathBuf> = listed.iter().cloned().collect();
    for scan_dir in std::iter::once(path).chain(others.iter().map(PathBuf::as_path)) {
        for dir in crate::hostsys::folder_games(system, scan_dir, roms, &listed) {
            if seen.insert(dir.clone()) {
                let title = display_name(dir.file_name().and_then(|n| n.to_str()).unwrap_or("?"));
                games.push(Game { name: title, path: dir });
            }
        }
    }
    games
}

/// Every game that starts as the folder system `system` (`System::own_id`), read from its folders on the card. The
/// list on the shelf can be behind the card: a hidden game is not on it, one shown again or copied over is not on it yet,
/// and a new list waits while a card or a page is open (`library_swap_allowed`). What is changed for a whole console has
/// to count them all, and a game gone from the card no more. `shown`, the shelf's list, adds what the folders don't
/// name: RomM's games not downloaded yet, and with a card that can't be read the games known from before.
/// With `remembered` (the data folder) a folder that looks unchanged is not read again, as for the shelf's list; None
/// reads them all, for a folder's time can stay as it was when a game came (`library_cache::forget_dir_scans`).
pub fn installed_games(es_systems: &Path, remembered: Option<&Path>, system: &str, shown: &System) -> Vec<PathBuf> {
    let catalog = all_systems(es_systems).unwrap_or_default();
    let others: Vec<PathBuf> = other_folders(roms_root(&catalog).as_deref(), &catalog).into_iter().filter(|(id, _)| id == system).map(|(_, dir)| dir).collect();
    let mut found: Vec<PathBuf> = Vec::new();
    // Android lists a system once for each storage (`join_same_systems`).
    for s in catalog.iter().filter(|s| s.id == system) {
        let mut exts = s.extensions.clone();
        exts.extend(crate::hostsys::shelf_extensions(system).iter().map(|e| e.to_string()));
        let scan = |dir: &Path| match remembered {
            Some(_) => scan_for_cached(system, dir, &exts, remembered),
            None => scan_for(system, dir, &exts),
        };
        found.extend(games_in_folders(system, &s.path, &others, scan).into_iter().map(|g| g.path));
    }
    let on_card: std::collections::HashSet<&Path> = found.iter().map(PathBuf::as_path).collect();
    let more: Vec<PathBuf> = shown.games.iter().map(|g| &g.path)
        .filter(|p| shown.own_id(p) == system && !on_card.contains(p.as_path()))
        .filter(|p| crate::romm_shelf::is_remote(p) || !matches!(p.try_exists(), Ok(false)))
        .cloned().collect();
    found.extend(more);
    found
}

/// `load` with the names of EmulationStation's gamelists (`load_with`), without the games `data_dir`'s library.json
/// says are hidden.
pub fn load_shown(es_systems: &Path, data_dir: &Path) -> Result<Vec<System>, String> {
    load_shown_with_known(es_systems, data_dir, names_are_ready())
}

/// [`load_shown`] with explicit control over whether cached cartridge checksum names are applied.
pub fn load_shown_with_known(es_systems: &Path, data_dir: &Path, use_cartridge_names: bool) -> Result<Vec<System>, String> {
    let places = crate::gamelist::Locations::device();
    let mut systems = load_with_known(es_systems, Some(&Gamelists { data_dir, places: &places }), use_cartridge_names)?;
    crate::gamelist::flush(data_dir);
    without_hidden(&mut systems, &crate::library_meta::hidden_paths(data_dir));
    Ok(systems)
}


thread_local! {
    static ALL_SYSTEMS_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Number of times `all_systems` actually parsed `es_systems.cfg` from disk on this thread (tests: others run beside them).
pub fn all_systems_parses() -> usize {
    ALL_SYSTEMS_PARSES.get()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SystemsStamp {
    file: Option<(u64, i64, i64, i64, i64, u64)>,
    brick: bool,
    built_in_roms: Option<String>,
}

fn systems_stamp(es_systems: &Path) -> SystemsStamp {
    #[cfg(unix)]
    let file = std::fs::metadata(es_systems).ok().map(|m| {
        use std::os::unix::fs::MetadataExt;
        (m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.ino())
    });
    #[cfg(not(unix))]
    let file = std::fs::metadata(es_systems).ok().map(|m| {
        let secs = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        (m.len(), secs, 0, secs, 0, 0)
    });
    #[cfg(feature = "brick")]
    let brick = crate::device::brick();
    #[cfg(not(feature = "brick"))]
    let brick = false;
    let built_in_roms = file.is_none().then(|| std::env::var("POCKETUI_BUILT_IN_ROMS").ok()).flatten();
    SystemsStamp { file, brick, built_in_roms }
}

/// Every game system in `es_systems` (not Tools or Music), sorted by full name.
/// Results are cached in memory per `(path, file stamp)` so launches and background workers do not re-parse XML.
pub fn all_systems(es_systems: &Path) -> Result<Vec<SysInfo>, String> {
    all_systems_status(es_systems).map(|(systems, _)| systems)
}

/// [`all_systems`], and what reading the list found: with a [`SystemListFallback`] the systems are the built-in ones, not
/// the player's.
pub fn all_systems_status(es_systems: &Path) -> Result<(Vec<SysInfo>, SystemListStatus), String> {
    type Read = (SystemsStamp, Vec<SysInfo>, SystemListStatus);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Read>>> =
        std::sync::OnceLock::new();
    let stamp = systems_stamp(es_systems);
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((cached_stamp, systems, status)) = guard.get(es_systems) {
            if *cached_stamp == stamp {
                return Ok((systems.clone(), status.clone()));
            }
        }
    }
    ALL_SYSTEMS_PARSES.set(ALL_SYSTEMS_PARSES.get() + 1);
    let (xml, status) = system_list::read(es_systems);
    let doc = roxmltree::Document::parse(&xml).map_err(|e| format!("{}: {e}", es_systems.display()))?;
    let child_text = |node: roxmltree::Node, tag: &str| {
        node.children().find(|n| n.has_tag_name(tag)).and_then(|n| n.text()).map(|t| t.trim().to_string())
    };
    let mut all: Vec<SysInfo> = doc
        .descendants()
        .filter(|n| n.has_tag_name("system"))
        .filter_map(|sys| {
            let path = child_text(sys, "path")?;
            let id = child_text(sys, "name").filter(|n| !holds_no_games(n, &path))?;
            // The share starts at /storage/roms; a few apps keep their files elsewhere and show their own path.
            let path = path.trim_end_matches('/');
            let folder = path.strip_prefix("/storage/").filter(|p| p.starts_with("roms/")).unwrap_or(path).to_string();
            // On the Brick's card a computer sees the games under "Roms/<system>" (bound onto /storage/roms, deploy/brick/start.sh).
            #[cfg(feature = "brick")]
            let folder = match folder.strip_prefix("roms/") {
                Some(rest) if crate::device::brick() => format!("Roms/{rest}"),
                _ => folder,
            };
            let mut extensions: Vec<String> = Vec::new();
            for e in child_text(sys, "extension").unwrap_or_default().split_whitespace() {
                let e = e.trim_start_matches('.').to_ascii_lowercase();
                if !e.is_empty() && !extensions.contains(&e) {
                    extensions.push(e);
                }
            }
            Some(SysInfo { name: child_text(sys, "fullname").unwrap_or_else(|| crate::document_library::system_name(&id)), id, folder, path: PathBuf::from(path), extensions })
        })
        .collect();
    all.sort_by_key(|s| s.name.to_lowercase());
    // A read that failed is no answer to keep: the same file may be readable the next time.
    if matches!(status.fallback, Some(SystemListFallback::Unreadable(_))) {
        return Ok((all, status));
    }
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert(es_systems.to_path_buf(), (stamp, all.clone(), status.clone()));
    }
    Ok((all, status))
}

/// How many games `dir` holds for the system `system` taking `exts`, counted the way the shelf finds them.
pub fn count_games(system: &str, dir: &Path, exts: &[String]) -> usize {
    scan_for(system, dir, exts).len()
}

/// A disc sheet (`.cue`, `.gdi`) the shelf leaves out because a file it names is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokenDisc {
    /// The sheet.
    pub sheet: PathBuf,
    /// The first file it names that is missing, as the sheet writes it ("Lost Bin (Europe).bin").
    pub missing: String,
}

/// `count_games`, and the disc sheets of the folder left out because a file they name is missing, for Add games.
pub fn look_at_folder(system: &str, dir: &Path, exts: &[String]) -> (usize, Vec<BrokenDisc>) {
    let mut broken = Vec::new();
    let games = if crate::hostsys::folders_are_games(system) { scan_flat_into(dir, exts, &mut broken) } else { scan_into(dir, exts, &mut broken) };
    (games.iter().filter(|g| !crate::hostsys::not_a_game(system, &g.path)).count(), broken)
}

/// How many things the shelf leaves out unread: disc sheets with a file missing, folders in `roms` that no system
/// reads and game files straight in `roms` (what Add games and Game check list). Reads every ROM folder: on a thread only.
pub fn unread_count(catalog: &[SysInfo]) -> usize {
    let mut broken: Vec<BrokenDisc> = Vec::new();
    for s in catalog {
        broken.extend(look_at_folder(&s.id, &s.path, &s.extensions).1);
    }
    broken.sort_by(|a, b| a.sheet.cmp(&b.sheet));
    broken.dedup();
    let roms = roms_root(catalog);
    broken.len() + misfiled_count(catalog) + roms.as_ref().map_or(0, |roms| stray_folders(roms, catalog).len() + loose_in_roms(roms, catalog))
}

/// Game files straight in `roms`, beside the system folders (a beginner's first copy, beginner journeys 05.12.2026): a
/// type some system takes, none of them read. Game check names each with its folder ("Move it to gba.").
fn loose_in_roms(roms: &Path, catalog: &[SysInfo]) -> usize {
    let all: std::collections::HashSet<&str> = catalog.iter().flat_map(|s| s.extensions.iter().map(String::as_str)).collect();
    fs::read_dir(roms).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| fs::is_file(p)).filter(|p| {
        let ext = crate::game_check::extension(p);
        let litter = p.file_name().and_then(|n| n.to_str()).is_none_or(|n| computer_litter(n) || crate::game_check::belongs_in_roms(n));
        all.contains(ext.as_str()) && !litter && !crate::game_check::not_a_game_file(p, &ext)
    }).count()
}

/// Game files the shelf leaves out because of where or what they are: a file type another system takes (a `.gba` in
/// `snes`), a file no system reads as it is (a `.rar`, a copy that stopped, a typo in the type: `game_check::unreadable_as_is`)
/// and a game two or more folders down (only one level of subfolders is read). The cases Game check names
/// (`game_check::wrong_file`, `loose_files`), counted without its detail. Folders per game (DOS, ScummVM, ports)
/// and emulator data folders are left alone. Reads each system folder and two levels of subfolders: on a thread only.
pub fn misfiled_count(catalog: &[SysInfo]) -> usize {
    let mut seen: std::collections::HashSet<&Path> = Default::default();
    let mut n = 0;
    for s in catalog {
        if !seen.insert(s.path.as_path()) || crate::hostsys::folders_are_games(&s.id) || s.id == "ports" {
            continue;
        }
        let mine: Vec<&str> = catalog.iter().filter(|o| o.path == s.path).flat_map(|o| o.extensions.iter().map(String::as_str)).collect();
        // A system that takes no file type is not looked at, as in Game check.
        if mine.is_empty() {
            continue;
        }
        let takes_elsewhere = |ext: &str| !mine.contains(&ext) && catalog.iter().any(|o| o.path != s.path && o.extensions.iter().any(|e| e == ext));
        // The folder and one level below it: wrong types. Two levels below: any file the system does take.
        let mut subs: Vec<PathBuf> = Vec::new();
        let mut look = |dir: &Path, mut subs: Option<&mut Vec<PathBuf>>, deep: bool| {
            let tracks = if deep { Default::default() } else { sheet_tracks_in(dir, &mine) };
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if computer_litter(&name) {
                    continue;
                }
                let Ok(kind) = e.file_type() else { continue };
                let path = e.path();
                if kind.is_dir() {
                    if !name.starts_with('_') && !crate::game_check::DATA_FOLDERS.contains(&name.to_lowercase().as_str()) {
                        if let Some(subs) = subs.as_mut() {
                            subs.push(path);
                        }
                    }
                    continue;
                }
                if !deep && tracks.contains(&name.to_lowercase()) {
                    continue;
                }
                let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
                let hit = if deep {
                    mine.contains(&ext.as_str()) && !matches!(ext.as_str(), "zip" | "7z")
                } else {
                    (takes_elsewhere(&ext) && !crate::game_check::not_a_game_file(&path, &ext)) || crate::game_check::unreadable_as_is(&path, &ext, &mine)
                };
                if hit {
                    n += 1;
                    // A folder too deep is one thing, however many games it holds.
                    if deep {
                        break;
                    }
                }
            }
        };
        look(&s.path, Some(&mut subs), false);
        let mut deeper: Vec<PathBuf> = Vec::new();
        for sub in &subs {
            look(sub, Some(&mut deeper), false);
        }
        for dir in &deeper {
            look(dir, None, true);
        }
    }
    n
}

/// File names (lowercased) in `dir` that belong to a disc sheet (`.cue`, `.m3u`, `.gdi`, or `.ccd`
/// companion `.img`/`.sub`) that `exts` accepts. Used so `misfiled_count` and `game_check` do not
/// flag a disc's tracks as files from another system (for example `.bin` beside a `.cue` in
/// `pcenginecd`, `saturn`, `segacd`, or `dreamcast`).
pub(crate) fn sheet_tracks_in(dir: &Path, exts: &[&str]) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    if !exts.iter().any(|e| matches!(*e, "cue" | "m3u" | "gdi" | "ccd")) {
        return out;
    }
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if computer_litter(&name) {
            continue;
        }
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        if kind.is_dir() || (kind.is_symlink() && !path.is_file()) {
            continue;
        }
        let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if !exts.contains(&ext.as_str()) {
            continue;
        }
        if ext == "ccd" {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                let stem = stem.to_lowercase();
                out.insert(format!("{stem}.img"));
                out.insert(format!("{stem}.sub"));
            }
            continue;
        }
        if !matches!(ext.as_str(), "cue" | "m3u" | "gdi") || fs::metadata(&path).map_or(true, |m| m.len() > SHEET_MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        let own = name.to_lowercase();
        for target in sheet_references(&ext, &sheet_text(bytes)) {
            let target = target.strip_prefix("./").unwrap_or(&target);
            if !target.contains(['/', '\\']) && target.to_lowercase() != own {
                out.insert(target.to_lowercase());
            }
        }
    }
    out
}

/// A folder in `roms` that is no system's folder, so nothing in it is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrayFolder {
    /// Its name as it is on the card: "Atari Jaguar".
    pub name: String,
}

/// Folders of `roms` that ROCKNIX keeps for itself or that hold no games, never reported as strays.
const NOT_STRAYS: &[&str] = &[
    "bios", "savestates", "screenshots", "videos", "music", "tools", "themes", "splash", "backups", "backup", "logs",
    "lost+found", "system volume information", "$recycle.bin", "moonlight", "ports_scripts", "bgm", "mplayer", "manuals",
    "downloads", "media", "images", "covers",
    // Bezel sets a player copied beside `bios` (`bezel::frame_dirs`).
    "frames",
    // Settings → System → About → Report a problem (`report`).
    "reports",
    // Up to 0.1.8 a port's game files waited here; what a player left behind is no games.
    "port-files",
];

/// The folder the systems' folders are in (`/storage/roms` on the device): the one most of them share.
pub fn roms_root(catalog: &[SysInfo]) -> Option<PathBuf> {
    let mut seen: Vec<(&Path, usize)> = Vec::new();
    for parent in catalog.iter().filter_map(|s| s.path.parent()) {
        match seen.iter_mut().find(|(p, _)| *p == parent) {
            Some((_, n)) => *n += 1,
            None => seen.push((parent, 1)),
        }
    }
    seen.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| p.to_path_buf())
}

/// What a Mac or Windows leaves on a drive, and never a game or a folder of games: anything hidden (`._Game.gba`,
/// `.Spotlight-V100`, `.Trashes`, `.fseventsd`, `.DS_Store`), Windows' `System Volume Information` and its recycle bins.
pub fn computer_litter(name: &str) -> bool {
    name.starts_with('.') || ["System Volume Information", "$RECYCLE.BIN", "RECYCLER"].iter().any(|w| name.eq_ignore_ascii_case(w))
}

/// Folders directly in `roms` that no system of `catalog` reads and that hold at least one file a system takes,
/// sorted by name. A folder whose name means a system ("Sega Genesis", "GBA", "Game Boy Advance (GBA)") is read as that
/// system (`foreign_folders`), so it is no stray: what is left is a name nothing knows. Hidden folders, those starting with
/// `_` and ROCKNIX's own ([`NOT_STRAYS`]) are left out. Reads `roms` and up to two levels of each other folder; call it on a thread.
pub fn stray_folders(roms: &Path, catalog: &[SysInfo]) -> Vec<StrayFolder> {
    let Ok(entries) = fs::read_dir(roms) else { return Vec::new() };
    let known: std::collections::HashSet<PathBuf> = catalog.iter().map(|s| s.path.clone()).collect();
    let exts: std::collections::HashSet<&str> = catalog.iter().flat_map(|s| s.extensions.iter().map(String::as_str)).collect();
    let mut out: Vec<StrayFolder> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| fs::is_dir(p) && !known.contains(p))
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_string();
            if name.starts_with(['.', '_']) || NOT_STRAYS.contains(&name.to_lowercase().as_str()) || system_for_folder(&name, catalog).is_some() || !holds_games(&p, &exts) {
                return None;
            }
            Some(StrayFolder { name })
        })
        .collect();
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

/// Whether `dir` or one of its subfolders holds a visible file with one of `exts`.
fn holds_games(dir: &Path, exts: &std::collections::HashSet<&str>) -> bool {
    let takes = |p: &Path| {
        let hidden = p.file_name().and_then(|n| n.to_str()).is_none_or(|n| n.starts_with('.'));
        !hidden && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| exts.contains(crate::document_library::game_type(n).as_str()))
    };
    let Ok(entries) = fs::read_dir(dir) else { return false };
    let mut subs = Vec::new();
    for p in entries.flatten().map(|e| e.path()) {
        if fs::is_dir(&p) {
            if !p.file_name().and_then(|n| n.to_str()).is_some_and(computer_litter) {
                subs.push(p);
            }
        } else if takes(&p) {
            return true;
        }
    }
    subs.iter().any(|s| fs::read_dir(s).is_ok_and(|e| e.flatten().any(|e| fs::is_file(e.path()) && takes(&e.path()))))
}

/// The system of `catalog` a folder called `name` is: a system's folder or full name written another way ("GBA",
/// "Game Boy Advance"), or the name another card gives it ("Game Boy Advance (GBA)", "Sega Genesis", `layouts::system_ids`).
pub(crate) fn system_for_folder<'a>(name: &str, catalog: &'a [SysInfo]) -> Option<&'a SysInfo> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let wanted = [plain(name), plain(crate::layouts::split_tag(name).0)];
    if wanted[0].is_empty() {
        return None;
    }
    let folder = |s: &SysInfo| s.path.file_name().and_then(|n| n.to_str()).map(plain).unwrap_or_else(|| plain(&s.id));
    let mine = |matches: &dyn Fn(&SysInfo, &str) -> bool| wanted.iter().find_map(|w| catalog.iter().find(|s| matches(s, w)));
    if let Some(s) = mine(&|s, w| folder(s) == *w || plain(&s.id) == *w) {
        return Some(s);
    }
    if let Some(s) = mine(&|s, w| plain(&s.name) == *w) {
        return Some(s);
    }
    crate::layouts::system_ids(name).into_iter().find_map(|id| catalog.iter().find(|s| s.id == id))
}

/// Folders of `roms` that are no system's folder but mean one: "Game Boy Advance (GBA)" from another handheld's card, "GBA",
/// "Sega Genesis" (`system_for_folder`). They are read as that system, in place: the card keeps its names and nothing is
/// moved or written. (system id, folder), sorted by folder. A folder that is one system's folder already (also on a card that
/// ignores case, where `GBA` is `gba`) is not in the list. Reads `roms` only.
pub fn foreign_folders(roms: &Path, catalog: &[SysInfo]) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(roms) else { return Vec::new() };
    let known: std::collections::HashSet<(u64, u64)> = catalog.iter().filter_map(|s| dir_identity(&s.path)).collect();
    let mut out: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() || (t.is_symlink() && fs::is_dir(e.path()))))
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().to_str()?.to_string();
            if name.starts_with(['.', '_']) || NOT_STRAYS.contains(&name.to_lowercase().as_str()) || computer_litter(&name) {
                return None;
            }
            if catalog.iter().any(|s| s.path == path) || dir_identity(&path).is_some_and(|id| known.contains(&id)) {
                return None;
            }
            Some((system_for_folder(&name, catalog)?.id.clone(), path))
        })
        .collect();
    out.sort_by_key(|(_, p)| p.to_string_lossy().to_lowercase());
    out
}

fn dir_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

fn default_core(sys: roxmltree::Node) -> (Option<String>, Option<String>) {
    let emulators: Vec<_> = sys.descendants().filter(|n| n.has_tag_name("emulator")).collect();
    let pair = |emu: roxmltree::Node, core: Option<roxmltree::Node>| {
        (emu.attribute("name").map(str::to_string), core.and_then(|c| c.text()).map(|t| t.trim().to_string()))
    };
    for emu in &emulators {
        if let Some(core) = emu.descendants().find(|n| n.has_tag_name("core") && n.attribute("default") == Some("true")) {
            return pair(*emu, Some(core));
        }
    }
    match emulators.first() {
        Some(emu) => pair(*emu, emu.descendants().find(|n| n.has_tag_name("core"))),
        None => (None, None),
    }
}

thread_local! {
    static THREAD_DIR_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Number of actual ROM directory walks performed on the calling thread (for unit tests).
#[cfg(test)]
pub(crate) fn thread_dir_walks() -> usize {
    THREAD_DIR_WALKS.get()
}

#[cfg(test)]
pub(crate) fn reset_thread_dir_walks() {
    THREAD_DIR_WALKS.set(0);
}

/// Case-insensitive comparison matching `a.to_lowercase().cmp(&b.to_lowercase())` with zero heap
/// allocations for ASCII strings.
pub(crate) fn cmp_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
    } else {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

/// Sorts `games` by case-insensitive title only when out of order, skipping redundant full sorts.
fn sort_games(games: &mut [Game]) {
    if !games.windows(2).all(|w| cmp_ignore_case(&w[0].name, &w[1].name) != std::cmp::Ordering::Greater) {
        games.sort_by(|a, b| cmp_ignore_case(&a.name, &b.name));
    }
}

/// Cached variant of `scan_for`: reuses previous results for unchanged, settled directories
/// (checked via directory, subfolder, and sheet/symlink stamps) without re-walking or re-sorting.
fn scan_for_cached(system: &str, dir: &Path, exts: &[String], data_dir: Option<&Path>) -> Vec<Game> {
    if let Some(hit) = crate::library_cache::lookup_dir_scan(data_dir, system, dir, exts) {
        return hit;
    }
    THREAD_DIR_WALKS.set(THREAD_DIR_WALKS.get() + 1);
    let (scanned_at_secs, scanned_at_ns) = crate::library_cache::DirTreeStamp::now_unix();
    let root_stamp = crate::library_cache::EntryStamp::of(dir);
    let mut subdirs = Vec::new();
    let mut watched_files = Vec::new();
    let mut games = if crate::hostsys::folders_are_games(system) {
        scan_flat_stamped(dir, exts, &mut watched_files)
    } else {
        scan_stamped(dir, exts, &mut subdirs, &mut watched_files)
    };
    if system == "pico-8" {
        for rel in ["pico8_64", "pico8.dat", "aarch64/pico8_64", "aarch64/pico8.dat"] {
            if let Some(st) = crate::library_cache::EntryStamp::of(&dir.join(rel)) {
                watched_files.push((rel.to_string(), st));
            }
        }
        if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pico-8")) {
            for rel in [
                "../pico8/pico8_64",
                "../pico8/pico8.dat",
                "../pico8/aarch64/pico8_64",
                "../pico8/aarch64/pico8.dat",
            ] {
                if let Some(st) = crate::library_cache::EntryStamp::of(&dir.join(rel)) {
                    watched_files.push((rel.to_string(), st));
                }
            }
        }
    }
    games.retain(|g| !crate::hostsys::not_a_game(system, &g.path));
    if let Some(root) = root_stamp {
        if fs::check().is_ok() {
            let stamp = crate::library_cache::DirTreeStamp {
                scanned_at_secs,
                scanned_at_ns,
                root,
                subdirs,
                watched_files,
            };
            crate::library_cache::store_dir_scan(data_dir, system, dir, exts, stamp, &games);
        }
    }
    games
}

fn is_watched_sheet(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cue") || e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("gdi"))
}

fn record_watched_files(base: &Path, prefix: &str, files: &[PathBuf], symlinks: &[PathBuf], watched: &mut Vec<(String, crate::library_cache::EntryStamp)>) {
    for p in files.iter().filter(|p| is_watched_sheet(p)).chain(symlinks.iter()) {
        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
            let rel = if prefix.is_empty() { name.to_string() } else { format!("{prefix}/{name}") };
            if !watched.iter().any(|(r, _)| r == &rel) {
                if let Some(st) = crate::library_cache::EntryStamp::of(&base.join(&rel)) {
                    watched.push((rel, st));
                }
            }
        }
    }
}

/// The discs the playlists among `files` name two or more folders down: no folder that deep is stamped, so one copied there
/// later (its playlist was left out until then) is seen by the file itself.
fn record_deep_discs(base: &Path, prefix: &str, files: &[PathBuf], watched: &mut Vec<(String, crate::library_cache::EntryStamp)>) {
    for sheet in files.iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u"))) {
        if fs::metadata(sheet).map_or(true, |m| m.len() > SHEET_MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = fs::read(sheet) else { continue };
        for raw in sheet_references("m3u", &sheet_text(bytes)) {
            let Some(SheetRef::Subdir(folder, file)) = safe_sheet_ref(&raw) else { continue };
            if prefix.is_empty() && !folder.contains('/') {
                continue;
            }
            let rel = if prefix.is_empty() { format!("{folder}/{file}") } else { format!("{prefix}/{folder}/{file}") };
            if let Some(st) = crate::library_cache::EntryStamp::of(&base.join(&rel)) {
                watched.push((rel, st));
            }
        }
    }
}

fn scan_flat_stamped(dir: &Path, exts: &[String], watched: &mut Vec<(String, crate::library_cache::EntryStamp)>) -> Vec<Game> {
    let (files, _, symlinks) = scan_entries_with_links(dir);
    record_watched_files(dir, "", &files, &symlinks, watched);
    scan_files(files, exts, &mut Vec::new())
}

fn scan_stamped(
    dir: &Path,
    exts: &[String],
    subdirs: &mut Vec<(String, crate::library_cache::EntryStamp)>,
    watched: &mut Vec<(String, crate::library_cache::EntryStamp)>,
) -> Vec<Game> {
    let (files, folders, symlinks) = scan_entries_with_links(dir);
    record_watched_files(dir, "", &files, &symlinks, watched);
    record_deep_discs(dir, "", &files, watched);
    let mut broken = Vec::new();
    let mut games = scan_files(files, exts, &mut broken);
    let nested = nested_references(&games);
    for sub in folders {
        let folder = sub.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if folder.starts_with('_') || computer_litter(folder) || folder.eq_ignore_ascii_case(crate::softpatch::PATCHES_DIR) {
            continue;
        }
        if let Some(st) = crate::library_cache::EntryStamp::of(&sub) {
            subdirs.push((folder.to_string(), st));
        }
        let (sub_files, _, sub_links) = scan_entries_with_links(&sub);
        record_watched_files(dir, folder, &sub_files, &sub_links, watched);
        record_deep_discs(dir, folder, &sub_files, watched);
        let mut inside = scan_files(sub_files, exts, &mut broken);
        let lower = folder.to_lowercase();
        inside.retain(|g| !g.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| nested.contains(&format!("{lower}/{}", n.to_lowercase()))));
        let is_m3u = |g: &Game| g.path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("m3u"));
        let playlists: Vec<Game> = inside.iter().filter(|g| is_m3u(g)).cloned().collect();
        if playlists.len() == 1 {
            inside = playlists;
        }
        if inside.len() == 1 {
            inside[0].name = display_name(folder);
        }
        games.extend(inside);
    }
    sort_games(&mut games);
    games
}

/// The games of a system's ROM folder: `scan`, except that a system whose game folders pocket-core starts itself
/// (DOS, ScummVM: `hostsys::folder_games`) is read flat.
fn scan_for(system: &str, dir: &Path, exts: &[String]) -> Vec<Game> {
    let mut games = if crate::hostsys::folders_are_games(system) { scan_flat(dir, exts) } else { scan(dir, exts) };
    games.retain(|g| !crate::hostsys::not_a_game(system, &g.path));
    games
}

/// `scan_flat` plus one level of subfolders, the way ES-DE and RetroArch read a folder per game. A subfolder with an
/// `.m3u` is one game (that playlist); one with a single launchable file left after the duplicate rules is one game
/// named after the folder; otherwise each launchable file is a game of its own. Hidden folders, those starting
/// with `_` ("_saves-import") and what a computer leaves ([`computer_litter`]) are skipped, and nothing is read two levels down.
fn scan(dir: &Path, exts: &[String]) -> Vec<Game> {
    scan_into(dir, exts, &mut Vec::new())
}

/// `scan`, adding the disc sheets it left out for a missing file to `broken`.
fn scan_into(dir: &Path, exts: &[String], broken: &mut Vec<BrokenDisc>) -> Vec<Game> {
    let (files, folders) = scan_entries(dir);
    let mut games = scan_files(files, exts, broken);
    let nested = nested_references(&games);
    for sub in folders {
        let folder = sub.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if folder.starts_with('_') || computer_litter(folder) || folder.eq_ignore_ascii_case(crate::softpatch::PATCHES_DIR) {
            continue;
        }
        let mut inside = scan_flat_into(&sub, exts, broken);
        // A disc a sheet beside the folder names ("Game.m3u" with "Game/Disc 1.iso") is part of that game, as one next to
        // the sheet is (night QA 27.11.2026: the playlist and both discs were on the shelf).
        let lower = folder.to_lowercase();
        inside.retain(|g| !g.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| nested.contains(&format!("{lower}/{}", n.to_lowercase()))));
        let is_m3u = |g: &Game| g.path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("m3u"));
        let playlists: Vec<Game> = inside.iter().filter(|g| is_m3u(g)).cloned().collect();
        if playlists.len() == 1 {
            inside = playlists;
        }
        if inside.len() == 1 {
            inside[0].name = display_name(folder);
        }
        games.extend(inside);
    }
    sort_games(&mut games);
    games
}

/// Files directly in `dir` whose extension is in `exts`, sorted by name; hidden files are skipped.
fn scan_flat(dir: &Path, exts: &[String]) -> Vec<Game> {
    scan_flat_into(dir, exts, &mut Vec::new())
}

/// `scan_flat`, adding the disc sheets it left out for a missing file to `broken`.
fn scan_flat_into(dir: &Path, exts: &[String], broken: &mut Vec<BrokenDisc>) -> Vec<Game> {
    scan_files(scan_entries(dir).0, exts, broken)
}

/// Classify each entry once. `file_type` uses d_type where available and falls back
/// to metadata for filesystems without it. Follow symlinks as Path::is_file/is_dir
/// did, including links to game folders; a broken link is neither.
fn scan_entries(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (files, folders, _) = scan_entries_with_links(dir);
    (files, folders)
}

fn scan_entries_with_links(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
    let (mut files, mut folders, mut symlinks) = (Vec::new(), Vec::new(), Vec::new());
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Ok(mut kind) = entry.file_type() else { continue };
            let is_link = kind.is_symlink();
            if is_link {
                symlinks.push(entry.path());
                let Ok(metadata) = fs::metadata(entry.path()) else { continue };
                kind = metadata.file_type();
            }
            if kind.is_file() { files.push(entry.path()); }
            else if kind.is_dir() { folders.push(entry.path()); }
        }
    }
    (files, folders, symlinks)
}

fn scan_files(files: Vec<PathBuf>, exts: &[String], broken: &mut Vec<BrokenDisc>) -> Vec<Game> {
    let mut games: Vec<Game> = files
        .iter()
        .filter(|p| {
            // By the type the shelf reads (`document_library::game_type`): `Celeste.p8.png` is a `p8`, `cover.png` a `png`.
            let name = p.file_name().and_then(|n| n.to_str());
            let hidden = name.is_some_and(|n| n.starts_with('.'));
            !hidden && name.is_some_and(|n| exts.contains(&crate::document_library::game_type(n)))
        })
        .map(|p| {
            let stem = p.file_name().and_then(|n| n.to_str()).map(crate::document_library::game_stem);
            Game { name: display_name(stem.as_deref().unwrap_or("?")), path: p.clone() }
        })
        .collect();
    // A disc image that a sheet or playlist of the folder names is part of that game, not a game of its own
    // (RetroArch's playlist scan does the same): Twelve Snakes.cue + Twelve Snakes.iso is one entry, the .cue.
    let sheets = read_sheets(&games);
    let referenced: std::collections::HashSet<String> = sheets.iter().flat_map(|(_, names, _)| names.iter().map(|n| n.to_lowercase())).collect();
    games.retain(|g| !g.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| referenced.contains(&n.to_lowercase())));
    // A cue or gdi sheet whose track file is missing can't start (finding #11 of the first-run test, 2026-10-24): it
    // is left out, and Add games names it (`look_at_folder`). A sheet that names nothing, or a file in a subfolder
    // we don't look into, stays. Names are compared ignoring case (a cue written on Windows), as above.
    let here: std::collections::HashSet<String> = if sheets.is_empty() {
        Default::default()
    } else {
        files.iter().filter_map(|p| p.file_name().and_then(|n| n.to_str())).map(str::to_lowercase).collect()
    };
    let kind_of = |sheet: &Path| sheet.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    let mut lost: std::collections::HashSet<String> = Default::default();
    for (sheet, names, _) in &sheets {
        if !matches!(kind_of(sheet).as_str(), "cue" | "gdi") {
            continue;
        }
        if let Some(missing) = names.iter().find(|n| !here.contains(&n.to_lowercase())) {
            games.retain(|g| g.path != *sheet);
            lost.insert(sheet.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase());
            broken.push(BrokenDisc { sheet: sheet.clone(), missing: missing.clone() });
        }
    }
    // A playlist none of whose discs can start (a file missing, or a sheet just found broken) can't start either.
    for (sheet, names, nested) in &sheets {
        // A playlist with a disc that is there in a folder beside it (`nested_disc_here`) starts from that one, whatever is
        // missing next to it.
        if kind_of(sheet) != "m3u" || *nested {
            continue;
        }
        let usable = |n: &String| here.contains(&n.to_lowercase()) && !lost.contains(&n.to_lowercase());
        if let Some(missing) = names.iter().find(|n| !usable(n)).filter(|_| !names.iter().any(usable)) {
            games.retain(|g| g.path != *sheet);
            broken.push(BrokenDisc { sheet: sheet.clone(), missing: missing.clone() });
        }
    }
    sort_games(&mut games);
    games
}

/// Sheets and playlists are read up to this size; a real one is a few hundred bytes.
const SHEET_MAX_BYTES: u64 = 1 << 20;

/// A validated relative path inside a `.cue`, `.m3u` or `.gdi` sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SheetRef {
    /// A plain file name next to the sheet (`"Game (Disc 1).chd"`).
    SameDir(String),
    /// A file in a folder below the sheet: the folder's path as the sheet writes it, `/` between its parts, and the file
    /// name (`"Game", "Disc 1.iso"`, `"discs/Game", "Disc 1.chd"`).
    Subdir(String, String),
}

/// How many folders deep a sheet's file may be. Real sets use one to three; a longer path is no disc set's.
const SHEET_REF_FOLDERS: usize = 8;

/// Validates a path written inside a `.cue`, `.m3u` or `.gdi` sheet, rejecting absolute paths,
/// Windows drive prefixes (`C:...`), `..` traversal, `.` file names, hidden segments and NUL bytes.
pub(crate) fn safe_sheet_ref(raw: &str) -> Option<SheetRef> {
    let s = raw.trim();
    if s.is_empty() || s.contains('\0') {
        return None;
    }
    let norm = s.replace('\\', "/");
    let drive = norm.as_bytes().len() >= 2 && norm.as_bytes()[0].is_ascii_alphabetic() && norm.as_bytes()[1] == b':';
    if norm.starts_with('/') || drive {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in norm.split('/') {
        match seg {
            "" => return None,
            "." => {
                if !parts.is_empty() {
                    return None;
                }
            }
            ".." => return None,
            other => {
                if other.starts_with('.') {
                    return None;
                }
                parts.push(other);
            }
        }
    }
    match parts.as_slice() {
        [file] => Some(SheetRef::SameDir((*file).to_string())),
        [folders @ .., file] if !folders.is_empty() && folders.len() <= SHEET_REF_FOLDERS => Some(SheetRef::Subdir(folders.join("/"), (*file).to_string())),
        _ => None,
    }
}

/// The `.cue`, `.m3u` and `.gdi` sheets among `games`, each with the file names (no folder, as the sheet writes them)
/// it points at, not counting a file that names itself, and whether it names a disc that is there in a folder below it
/// (`nested_disc_here`). Only sheets that are
/// in the list count: a system that does not list `.cue` keeps its `.bin`.
fn read_sheets(games: &[Game]) -> Vec<(PathBuf, Vec<String>, bool)> {
    let mut out = Vec::new();
    for g in games {
        let Some(own) = g.path.file_name().and_then(|n| n.to_str()).map(str::to_lowercase) else { continue };
        let kind = g.path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if !matches!(kind.as_str(), "cue" | "m3u" | "gdi") || fs::metadata(&g.path).map_or(true, |m| m.len() > SHEET_MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = fs::read(&g.path) else { continue };
        let text = sheet_text(bytes);
        let mut names = Vec::new();
        let mut nested = false;
        for raw in sheet_references(&kind, &text) {
            match safe_sheet_ref(&raw) {
                Some(SheetRef::SameDir(file)) if file.to_lowercase() != own => names.push(file),
                Some(SheetRef::Subdir(folder, file)) => {
                    if nested_disc_here(&g.path, &folder, &file) {
                        nested = true;
                    }
                }
                _ => {}
            }
        }
        out.push((g.path.clone(), names, nested));
    }
    out
}

/// Whether `folder/file` (already validated by [`safe_sheet_ref`]; `folder` may be several folders deep) is a file below
/// `sheet`'s folder that is there, matching names case-insensitively.
fn nested_disc_here(sheet: &Path, folder: &str, file: &str) -> bool {
    let Some(dir) = sheet.parent() else { return false };
    if dir.join(folder).join(file).is_file() {
        return true;
    }
    let find = |dir: &Path, name: &str| -> Option<PathBuf> {
        fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
    };
    folder.split('/').chain([file]).try_fold(dir.to_path_buf(), |at, name| find(&at, name)).is_some_and(|p| p.is_file())
}

/// The files in folders below that the sheets among `games` name ("Game/Disc 1.iso", `\\` and `./` as written on
/// Windows), as "folder/file" in lower case. Traversal paths are ignored.
fn nested_references(games: &[Game]) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for g in games {
        let kind = g.path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if !matches!(kind.as_str(), "cue" | "m3u" | "gdi") || fs::metadata(&g.path).map_or(true, |m| m.len() > SHEET_MAX_BYTES) {
            continue;
        }
        let Ok(bytes) = fs::read(&g.path) else { continue };
        for raw in sheet_references(&kind, &sheet_text(bytes)) {
            if let Some(SheetRef::Subdir(folder, file)) = safe_sheet_ref(&raw) {
                out.insert(format!("{folder}/{file}").to_lowercase());
            }
        }
    }
    out
}

/// The files a disc sheet names: `FILE "x.bin" BINARY` lines of a cue sheet, the lines of an m3u playlist, the
/// file column of a gdi.
pub use crate::library_names::{display_name, name_extras, shelf_name, split_version, strip_inner_ext, title_case, upload_folders, SysInfo};
pub(crate) use crate::library_names::{sheet_references, sheet_text};

/// A stock SNES collection can start a file name with its four-digit position.
fn collection_title(name: &str) -> Option<&str> {
    let (number, title) = name.split_at_checked(4)?;
    if !number.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let title = title.strip_prefix(' ')?.trim_start();
    (!title.is_empty()).then_some(title)
}

/// What a game's name was made from: its file name without the extension, or for a game named after its folder
/// (a folder per game, `scan`; a DOS folder) that folder's name.
fn name_source(g: &Game, numbered_titles: bool) -> String {
    let matches = |raw: &str| {
        let name = display_name(raw);
        name == g.name || (numbered_titles && collection_title(&name) == Some(g.name.as_str()))
    };
    let stem = g.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    if matches(stem) {
        return stem.to_string();
    }
    let folder = g.path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
    if matches(folder) {
        folder.to_string()
    } else {
        stem.to_string()
    }
}

/// The ways `tell_apart` may lengthen a game's name, in its order: what `display_name` left out of it, then
/// the file type ("(ZIP)"), then the folder it is in ("(Hacks)").
fn name_suffixes(g: &Game, numbered_titles: bool) -> [Vec<String>; 3] {
    let ext = g.path.extension().and_then(|e| e.to_str());
    let folder = g.path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str());
    [
        name_extras(&name_source(g, numbered_titles)),
        ext.map(|e| format!("({})", e.to_uppercase())).into_iter().collect(),
        folder.map(|f| format!("({f})")).into_iter().collect(),
    ]
}

/// Games of one system with the same name ("Tobu Tobu Girl (World)" and "(Europe)" are both "Tobu Tobu Girl") get
/// back what tells them apart: first the tags and version only one of them has ("Tobu Tobu Girl (Europe)"), then,
/// if that is not enough, the file type and the folder. `games` is sorted by name; each group keeps its place, its
/// games ordered by their new names, and every other game is left as it is. Only the name changes: what is kept
/// about a game (favourites, play time, covers, Curator) goes by its path.
fn tell_apart(games: &mut [Game], numbered_titles: bool) {
    let same = |a: &str, b: &str| a.len() == b.len() && a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase));
    let mut start = 0;
    while start < games.len() {
        let end = start + games[start..].iter().take_while(|g| same(&g.name, &games[start].name)).count();
        if end - start > 1 {
            let group = &mut games[start..end];
            let suffixes: Vec<[Vec<String>; 3]> = group.iter().map(|g| name_suffixes(g, numbered_titles)).collect();
            let mut names: Vec<String> = group.iter().map(|g| g.name.clone()).collect();
            // `level` picks the same kind of suffix of every game of the group.
            #[allow(clippy::needless_range_loop)]
            for level in 0..3 {
                let unique = |names: &[String]| {
                    let mut seen = std::collections::HashSet::new();
                    names.iter().all(|n| seen.insert(n.to_lowercase()))
                };
                if unique(&names) {
                    break;
                }
                let lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
                let mut next = names.clone();
                for (i, name) in names.iter().enumerate() {
                    // Only names that are still doubled grow, and only by what the others of the double lack.
                    let twins: Vec<usize> = (0..names.len()).filter(|&j| lower[j] == lower[i]).collect();
                    if twins.len() < 2 {
                        continue;
                    }
                    let own: Vec<&String> =
                        suffixes[i][level].iter().filter(|s| !twins.iter().all(|&j| suffixes[j][level].contains(s))).collect();
                    if !own.is_empty() {
                        next[i] = format!("{name} {}", own.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
                    }
                }
                names = next;
            }
            let mut order: Vec<usize> = (0..group.len()).collect();
            order.sort_by(|&a, &b| names[a].to_lowercase().cmp(&names[b].to_lowercase()).then_with(|| group[a].path.cmp(&group[b].path)));
            let sorted: Vec<Game> = order.iter().map(|&i| Game { name: names[i].clone(), path: group[i].path.clone() }).collect();
            group.clone_from_slice(&sorted);
        }
        start = end;
    }
}

/// Drops a second extension that is part of the format, e.g. "Game (USA).nkit" from "Game (USA).nkit.iso".
#[cfg(test)]
mod tests {
    use super::{all_systems, display_name, SysInfo};
    use crate::testutil::TestDir;

    /// Films and music are Pocket Media's: whatever the system list calls their folders, the games, the systems to add games
    /// to and the folders reported as unread stay as they are without them.
    #[test]
    fn a_film_player_in_the_system_list_changes_no_list_of_games() {
        let dir = TestDir::new("library-media");
        let roms = dir.join("roms");
        for f in ["gba/Game.gba", "Videos/Show/1.mkv", "Videos/Extra/disc.bin", "Music/Album/1.wav", "psx/Music/Disc.cue"] {
            std::fs::create_dir_all(roms.join(f).parent().unwrap()).unwrap();
            std::fs::write(roms.join(f), b"x").unwrap();
        }
        std::fs::write(roms.join("psx/Music/Disc.cue"), "").unwrap();
        let system = |id: &str, folder: &str, exts: &str| format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}</path><extension>{exts}</extension></system>", roms.join(folder).display());
        let games = system("gba", "gba", ".gba") + &system("psx", "psx", ".cue .bin");
        let films = system("mplayer", "Videos", ".mkv .bin") + &system("films", "Videos", ".mkv") + &system("jukebox", "Music/Album", ".wav") + &system("videos", "clips", ".mkv");
        let read = |name: &str, xml: &str| {
            let cfg = dir.join(name);
            std::fs::write(&cfg, format!("<systemList>{xml}</systemList>")).unwrap();
            let shelves: Vec<_> = super::load(&cfg).unwrap().iter().map(|s| (s.name.clone(), s.games.iter().map(|g| g.path.clone()).collect::<Vec<_>>())).collect();
            let known = all_systems(&cfg).unwrap();
            (shelves, known.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), super::stray_folders(&roms, &known))
        };
        let without = read("without.cfg", &games);
        // Only the folders straight in `roms` are media folders: a system's own folder called Music stays its games'.
        assert_eq!(without.0.iter().map(|s| s.1.len()).collect::<Vec<_>>(), [1, 1]);
        assert_eq!(read("with.cfg", &(films + &games)), without);
    }

    /// One system in two folders (internal storage and a card in Android's handheld view): one entry on the shelf with the
    /// games of both, not two "Game Boy Advance".
    #[test]
    fn phone_games_get_a_name_players_read_not_rocknixs_bare_j2me() {
        let dir = crate::testutil::TestDir::new("library-j2me");
        let roms = dir.join("j2me");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::write(roms.join("Shooter.jar"), b"PK").unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>j2me</name><fullname>J2ME</fullname><path>{}</path><extension>.jar</extension></system></systemList>", roms.display())).unwrap();
        assert_eq!(super::load(&cfg).unwrap()[0].fullname, "Java phone games (J2ME)");
    }

    /// A merged Mega Drive shelf has a choice per folder system with games (`choice_systems`): the lead's games and the
    /// part's, each with its own name and emulators; a shelf without parts is just itself.
    #[test]
    fn a_merged_shelf_offers_a_choice_per_folder_system() {
        let dir = TestDir::new("choice-systems");
        let mut xml = String::from("<systemList>");
        for (id, name, game) in [("megadrive", "Sega Mega Drive", "Sonic (Japan).md"), ("genesis", "Sega Genesis", "Sonic (USA).md"), ("gba", "Game Boy Advance", "Pocket.gba")] {
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::write(dir.join(id).join(game), b"x").unwrap();
            xml += &format!("<system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>.md .gba</extension></system>", dir.join(id).display());
        }
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, xml + "</systemList>").unwrap();
        let systems = super::load(&cfg).unwrap();
        let md = systems.iter().find(|s| s.name == "megadrive").expect("the merged shelf");
        let choices: Vec<(String, String, usize)> = md.choice_systems().iter().map(|s| (s.name.clone(), s.fullname.clone(), s.games.len())).collect();
        assert_eq!(choices.iter().map(|c| (c.0.as_str(), c.2)).collect::<Vec<_>>(), [("megadrive", 1), ("genesis", 1)], "{choices:?}");
        assert_eq!(choices[1].1, "Sega Genesis");
        assert!(md.part_system("megadrive").is_none() && md.part_system("genesis").is_some());
        let gba = systems.iter().find(|s| s.name == "gba").unwrap();
        assert!(matches!(gba.choice_systems().as_slice(), [std::borrow::Cow::Borrowed(_)]));
    }

    #[test]
    fn a_system_in_two_folders_is_one_system_with_the_games_of_both() {
        let dir = TestDir::new("twofolders");
        for (d, f) in [("a/gba", "Golden Sun.gba"), ("b/GBA", "Advance Wars.gba")] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
            std::fs::write(dir.join(d).join(f), b"x").unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList>\n  <system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system>\n  <system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system>\n</systemList>", dir.join("a/gba").display(), dir.join("b/GBA").display())).unwrap();
        let systems = super::load(&cfg).unwrap();
        assert_eq!(systems.len(), 1, "one Game Boy Advance");
        let names: Vec<&str> = systems[0].games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Advance Wars", "Golden Sun"]);
    }

    /// After a Boktai EU .7z was missing on Android: the TrimUI Brick's list named .7z for N64 only, so a
    /// GBA, SNES or other cartridge game packed as .7z was left off the Brick's shelf and counted as a misfiled file.
    /// pocket-core unpacks a .7z as it does a .zip (at most 64 MB unpacked, `archive::MAX_ROM`). Arcade sets, DOS and
    /// disc systems stay as they are.
    #[test]
    fn the_brick_takes_7z_wherever_a_cartridge_system_takes_zip() {
        let dir = TestDir::new("brick-7z");
        let roms = dir.join("roms");
        let cfg = dir.join("es_systems.cfg");
        let brick = include_str!("../deploy/brick/es_systems.cfg");
        std::fs::write(&cfg, brick.replace("<path>/storage/roms/", &format!("<path>{}/", roms.display()))).unwrap();
        for (folder, file) in [("gba", "Boktai - The Sun Is in Your Hand (Europe).7z"), ("snes", "Demon's Crest (USA).7Z")] {
            std::fs::create_dir_all(roms.join(folder)).unwrap();
            std::fs::write(roms.join(folder).join(file), b"7z").unwrap();
        }
        let catalog = super::all_systems(&cfg).unwrap();
        assert_eq!(super::misfiled_count(&catalog), 0, "a .7z in a cartridge folder is no stray");
        let shelf = super::load(&cfg).unwrap();
        for (system, title) in [("gba", "Boktai"), ("snes", "Demon's Crest")] {
            let s = shelf.iter().find(|s| s.name == system).unwrap_or_else(|| panic!("{system} on the shelf"));
            assert!(s.games.iter().any(|g| g.name.contains(title)), "{system}: {:?}", s.games);
        }
        // The class: every system that takes .zip takes .7z, except arcade sets, DOS, and disc systems.
        // Brick keeps DS on unpacked .nds only until DSperate's native zip cache is hardened against symlinked cache dirs.
        let discs = ["cue", "chd", "iso", "cdi", "gdi", "pbp", "m3u"];
        for s in &catalog {
            let takes = |t: &str| s.extensions.iter().any(|e| e == t);
            let arcade_or_dos = ["fbn", "fbneo", "arcade", "neogeo", "cps1", "cps2", "cps3", "pc"].contains(&s.id.as_str());
            if takes("zip") && !arcade_or_dos && !discs.iter().any(|d| takes(d)) {
                assert!(takes("7z"), "{}: a cartridge system that takes .zip leaves its .7z games out", s.id);
            }
            if arcade_or_dos {
                assert!(takes("zip"), "{}: expected .zip support", s.id);
                assert!(!takes("7z"), "{}: arcade sets and DOS stay zips", s.id);
            }
        }
        let brick_nds = catalog.iter().find(|s| s.id == "nds").expect("nds on Brick");
        assert!(brick_nds.extensions.iter().any(|e| e == "nds"));
        assert!(!brick_nds.extensions.iter().any(|e| e == "zip" || e == "7z"), "Brick DS stays unpacked .nds only");
    }

    #[test]
    fn all_systems_lists_every_game_system_without_games() {
        let dir = TestDir::new("allsys");
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(
            &cfg,
            r#"<systemList>
  <system><name>tools</name><fullname>Tools</fullname><path>/storage/roms/tools</path><extension>.sh</extension></system>
  <system><name>snes</name><fullname>Super Nintendo</fullname><path>/storage/roms/snes</path><extension>.smc .SFC .sfc .zip</extension></system>
  <system><name>gba</name><fullname>Game Boy Advance</fullname><path>/storage/roms/gba</path><extension>.gba .GBA .zip .7z</extension></system>
  <system><name>sfc</name><fullname>Super Famicom</fullname><path>/storage/roms/sfc</path></system>
</systemList>"#,
        )
        .unwrap();
        let all = all_systems(&cfg).unwrap();
        assert_eq!(
            all,
            vec![
                SysInfo { id: "gba".into(), name: "Game Boy Advance".into(), folder: "roms/gba".into(), path: "/storage/roms/gba".into(), extensions: vec!["gba".into(), "zip".into(), "7z".into()] },
                SysInfo { id: "sfc".into(), name: "Super Famicom".into(), folder: "roms/sfc".into(), path: "/storage/roms/sfc".into(), extensions: vec![] },
                SysInfo { id: "snes".into(), name: "Super Nintendo".into(), folder: "roms/snes".into(), path: "/storage/roms/snes".into(), extensions: vec!["smc".into(), "sfc".into(), "zip".into()] },
            ],
            "no folder needed, Tools left out, extensions lowercase and once"
        );
    }

    #[test]
    fn r36s_test7_snes_collection_numbers_are_only_removed_from_filename_titles() {
        use super::{load_with, Gamelists};
        let dir = TestDir::new("stock-snes-titles");
        let snes = dir.join("roms/snes");
        let other = dir.join("roms/nes");
        std::fs::create_dir_all(&snes).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for file in ["0239 Tiny Toon Adventures.sfc", "0240 Reported Name.sfc", "2020.sfc", "12345 Longer.sfc", "123 Abbreviated.sfc", "0239-Other.sfc"] {
            std::fs::write(snes.join(file), b"fixture").unwrap();
        }
        std::fs::write(other.join("0239 Another Game.sfc"), b"fixture").unwrap();
        std::fs::write(other.join("2020 Super Baseball.sfc"), b"fixture").unwrap();
        std::fs::write(snes.join("gamelist.xml"), "<gameList><game><path>./0240 Reported Name.sfc</path><name>0240 Hand-picked title</name></game></gameList>").unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>snes</name><path>{}</path><extension>.sfc</extension></system><system><name>nes</name><path>{}</path><extension>.sfc</extension></system></systemList>", snes.display(), other.display())).unwrap();
        let places = crate::gamelist::Locations::none();
        let data = dir.join("data");
        let systems = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        let title = |system: &str, file: &str| systems.iter().find(|s| s.name == system).unwrap().games.iter()
            .find(|g| g.path.file_name().unwrap() == file).unwrap().name.as_str();
        assert_eq!(title("snes", "0239 Tiny Toon Adventures.sfc"), "Tiny Toon Adventures");
        assert_eq!(title("snes", "0240 Reported Name.sfc"), "0240 Hand-picked title");
        assert_eq!(title("snes", "2020.sfc"), "2020");
        assert_eq!(title("snes", "12345 Longer.sfc"), "12345 Longer");
        assert_eq!(title("snes", "123 Abbreviated.sfc"), "123 Abbreviated");
        // Some sets glue the number on ("1572-Some Game"), and a 0 in front is no title anywhere
        // (`library_names::strip_release_number`, 25.11.2026).
        assert_eq!(title("snes", "0239-Other.sfc"), "Other");
        assert_eq!(title("nes", "0239 Another Game.sfc"), "Another Game");
        assert_eq!(title("nes", "2020 Super Baseball.sfc"), "2020 Super Baseball");
    }

    /// EmulationStation's gamelist.xml in a ROM folder: a cryptic file name gets the name it gives, a file name that
    /// reads as a name keeps pocket-ui's own, and a list made without gamelists (`load`) is what it was.
    #[test]
    fn a_gamelist_names_a_cryptic_file_and_leaves_the_other_names_alone() {
        use super::{load, load_with, Gamelists};
        let dir = TestDir::new("gamelist-lib");
        let roms = dir.join("arcade");
        std::fs::create_dir_all(&roms).unwrap();
        for f in ["sf2ce.zip", "kof98.zip", "Tetris (World).zip", "mslug.zip"] {
            std::fs::write(roms.join(f), b"x").unwrap();
        }
        std::fs::write(
            roms.join("gamelist.xml"),
            "<gameList><game><path>./sf2ce.zip</path><name>Street Fighter II' &amp; Co</name></game>\
             <game><path>./kof98.zip</path><name>kof98</name></game>\
             <game><path>./Tetris (World).zip</path><name>Tetris The Soviet Mind Game</name></game>\
             <game><path>./mslug.zip</path><name>Metal Slug</name></game></gameList>",
        )
        .unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>arcade</name><fullname>Arcade</fullname><path>{}</path><extension>.zip</extension></system></systemList>", roms.display())).unwrap();
        let names = |l: Vec<super::System>| l[0].games.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(load(&cfg).unwrap()), ["kof98", "Mslug", "sf2ce", "Tetris"], "without gamelists: a lowercase file name is cased for the shelf");
        let places = crate::gamelist::Locations::none();
        let data = dir.join("data");
        let with = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert_eq!(names(with), ["kof98", "Metal Slug", "Street Fighter II' & Co", "Tetris"], "sorted by the new names; the same name as the file and a real name stay");
        // A broken file changes nothing and breaks nothing.
        std::fs::write(roms.join("gamelist.xml"), b"\xff\xfe<<<not xml & garbage").unwrap();
        let broken = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert_eq!(names(broken), ["kof98", "Mslug", "sf2ce", "Tetris"]);
    }

    /// An FBNeo rompack (RG35XX Plus check 02.12.2026): with the FBNeo list on the card, the shelf shows each set's
    /// title, not "sf2ce"; a gamelist's name still comes first, a set the list lacks keeps its file name, a file named
    /// like a game keeps its name, and the shelf is in the order of the titles. Nothing on the card is renamed.
    #[test]
    fn an_arcade_set_shows_its_title_and_a_gamelist_name_comes_first() {
        use super::{load_with, Gamelists};
        let dir = TestDir::new("arcade-titles-lib");
        let roms = dir.join("fbneo");
        std::fs::create_dir_all(&roms).unwrap();
        let files = ["sf2ce.zip", "kof98.zip", "mslug.zip", "dino.zip", "pocketdragonz.zip", "Bomb Jack (World).zip"];
        for f in files {
            std::fs::write(roms.join(f), b"x").unwrap();
        }
        std::fs::write(roms.join("gamelist.xml"), "<gameList><game><path>./mslug.zip</path><name>My Metal Slug</name></game></gameList>").unwrap();
        let data = dir.join("data");
        std::fs::create_dir_all(data.join("identify")).unwrap();
        std::fs::write(
            data.join("identify/FBNeo - Arcade Games.sets.tsv"),
            "dino\tCadillacs and Dinosaurs (World 930201)\n\
             kof98\tThe King of Fighters '98 - The Slugfest / King of Fighters '98 - Dream Match Never Ends (NGM-2420)\n\
             mslug\tMetal Slug - Super Vehicle-001\n\
             sf2ce\tStreet Fighter II': Champion Edition (World 920513)\n",
        )
        .unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>fbneo</name><fullname>Final Burn Neo</fullname><path>{}</path><extension>.zip</extension></system></systemList>", roms.display())).unwrap();
        let places = crate::gamelist::Locations::none();
        let list = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        let names: Vec<&str> = list[0].games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            ["Bomb Jack", "Cadillacs and Dinosaurs", "My Metal Slug", "Pocketdragonz", "Street Fighter II': Champion Edition", "The King of Fighters '98 - The Slugfest"],
            "titles, in their order"
        );
        let sf2 = list[0].games.iter().find(|g| g.name.starts_with("Street Fighter")).unwrap();
        assert_eq!(sf2.path, roms.join("sf2ce.zip"), "the game is still its file");
        for f in files {
            assert!(roms.join(f).is_file(), "{f} stays as it is");
        }
        // Without the list (offline before its first download): the file names, as before.
        std::fs::remove_file(data.join("identify/FBNeo - Arcade Games.sets.tsv")).unwrap();
        let list = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert!(list[0].games.iter().any(|g| g.name == "sf2ce"), "{:?}", list[0].games);
    }

    /// A system the list gives no full name ("snes" with no `<fullname>`) is named as the player knows it everywhere a
    /// system is named ("Super Nintendo, played just now"), never by its folder ("snes, just now").
    #[test]
    fn a_system_without_a_full_name_is_not_named_by_its_folder() {
        let dir = TestDir::new("nofullname");
        let roms = dir.join("roms/snes");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::write(roms.join("Super Metroid (USA).sfc"), b"x").unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>snes</name><path>{}</path><extension>.sfc</extension></system></systemList>", roms.display())).unwrap();
        assert_eq!(super::load(&cfg).unwrap()[0].fullname, "Super Nintendo");
        assert_eq!(all_systems(&cfg).unwrap()[0].name, "Super Nintendo");
    }

    /// PlayStation 1/2 discs: the shelf shows the title the disc's serial gave (`disc_serial`), a gamelist's name
    /// comes first, and a disc no list knows keeps its file name without the serial in front.
    #[test]
    fn a_disc_shows_the_title_of_its_serial_and_a_gamelist_name_comes_first() {
        use super::{load_with, Gamelists};
        let dir = TestDir::new("disc-lib");
        let roms = dir.join("psx");
        std::fs::create_dir_all(&roms).unwrap();
        let cnf = |serial: &str| crate::disc_serial::test_image(&format!("BOOT = cdrom:\\{serial};1\r\nTCB = 4\r\n"), 2048);
        let files = [
            ("SLES_556.73.Something.iso", cnf("SLES_556.73")), // the list knows it: "Final Fantasy VII"
            ("SLES_556.74.iso", cnf("SLES_556.74")),           // its second disc: "... (Disc 2)"
            ("SCES_003.44.Crash Bandicoot.iso", cnf("SCES_003.44")), // a title in the file name too
            ("SCUS_999.99.iso", cnf("SCUS_999.99")),           // the gamelist names this one
            ("SCES_999.98.iso", cnf("SCES_999.98")),           // a serial no list knows
        ];
        for (name, bytes) in &files {
            std::fs::write(roms.join(name), bytes).unwrap();
        }
        // A gamelist's name is the player's own: it comes before the serial's title.
        std::fs::write(
            roms.join("gamelist.xml"),
            "<gameList><game><path>./SCUS_999.99.iso</path><name>My own disc name</name></game></gameList>",
        )
        .unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.iso</extension></system></systemList>", roms.display())).unwrap();
        let data = dir.join("data");
        let games: Vec<(String, std::path::PathBuf)> = files.iter().map(|(name, _)| ("psx".to_string(), roms.join(name))).collect();
        let dat = "clrmamepro (\n\tname \"Sony - PlayStation\"\n)\n\
                   game (\n\tname \"Final Fantasy VII (Europe)\"\n\tserial \"SLES-55673\"\n)\n\
                   game (\n\tname \"Final Fantasy VII (Europe) (Disc 2)\"\n\tserial \"SLES-55674\"\n)\n\
                   game (\n\tname \"Crash Bandicoot (Europe)\"\n\tserial \"SCES-00344\"\n)\n";
        let run = crate::rom_id::run_until(&data, &games, &|_| Some(dat.to_string()), true, || false);
        assert_eq!(run.names.len(), 3, "three discs named, the two unknown serials not");
        let names = |l: Vec<super::System>| l[0].games.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        let places = crate::gamelist::Locations::none();
        let with = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert_eq!(
            names(with),
            ["Crash Bandicoot", "Final Fantasy VII", "Final Fantasy VII (Disc 2)", "My own disc name", "SCES_999.98"],
            "the serial's title (without its region, with its disc), the gamelist's name, and the file name of the disc no list knows"
        );
        // Before the serial was read (or without the list), the file name stays, without the serial in front.
        let empty = dir.join("fresh-data");
        let plain = load_with(&cfg, Some(&Gamelists { data_dir: &empty, places: &places })).unwrap();
        assert_eq!(names(plain), ["Crash Bandicoot", "My own disc name", "SCES_999.98", "SLES_556.74", "Something"]);
        // Two discs of one game that share a title keep what tells them apart, and a system that is no disc system is
        // left to its names (`disc_serial::dat`).
        assert_eq!(crate::disc_serial::dat("ps2"), Some("Sony - PlayStation 2"));
        assert_eq!(crate::disc_serial::dat("gba"), None);
    }

    /// New-user test 2026-10-30: "Supar Mario Land 2" got the right cover (by checksum) but kept the typo as its title,
    /// and a file called "Metroid - Fusoin" that is Advance Wars showed Metroid's name over Advance Wars' box.
    #[test]
    fn a_cartridge_the_checksum_names_shows_its_proper_title_not_the_typo() {
        use super::{load_with, Gamelists};
        let _guard = super::NAMES_READY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = super::names_are_ready();
        super::names_ready(true);
        let dir = TestDir::new("cart-names");
        let roms = dir.join("gba");
        std::fs::create_dir_all(&roms).unwrap();
        let files: [(&str, &[u8]); 4] = [
            ("Supar Mario Land 2.gba", b"mario-land-two"),
            ("Metroid - Fusoin (Europe).gba", b"advance-wars-content"),
            ("Tetris (World).gba", b"tetris-bytes"),
            ("Homebrew Thing.gba", b"nobody knows this"),
        ];
        for (name, bytes) in &files {
            std::fs::write(roms.join(name), bytes).unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", roms.display())).unwrap();
        let data = dir.join("data");
        let games: Vec<(String, std::path::PathBuf)> = files.iter().map(|(name, _)| ("gba".to_string(), roms.join(name))).collect();
        let crc = |name: &str| format!("{:08X}", crate::rom_id::checksums("gba", &roms.join(name)).unwrap().unwrap().crc);
        let dat = format!(
            "clrmamepro (\n\tname \"Nintendo - Game Boy Advance\"\n)\n\
             game (\n\tname \"Super Mario Land 2 (USA)\"\n\trom ( name \"a.gba\" size 1 crc {} )\n)\n\
             game (\n\tname \"Advance Wars (USA)\"\n\trom ( name \"b.gba\" size 1 crc {} )\n)\n\
             game (\n\tname \"Tetris (World)\"\n\trom ( name \"c.gba\" size 1 crc {} )\n)\n",
            crc("Supar Mario Land 2.gba"),
            crc("Metroid - Fusoin (Europe).gba"),
            crc("Tetris (World).gba"),
        );
        let run = crate::rom_id::run_until(&data, &games, &|_| Some(dat.clone()), true, || false);
        assert_eq!(run.names.len(), 3);
        let names = |l: Vec<super::System>| l[0].games.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        let places = crate::gamelist::Locations::none();
        let with = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert_eq!(names(with), ["Advance Wars", "Homebrew Thing", "Super Mario Land 2", "Tetris"]);
        // Before the checksum is worked out, the file names show.
        let fresh = dir.join("fresh-data");
        let plain = load_with(&cfg, Some(&Gamelists { data_dir: &fresh, places: &places })).unwrap();
        assert_eq!(names(plain), ["Homebrew Thing", "Metroid - Fusoin", "Supar Mario Land 2", "Tetris"]);
        super::names_ready(prev);
    }

    /// A big card where the checksums named every game (the R36S card: 13,500 SNES games): naming them looked each one
    /// up by a search through the whole system, 90 million path comparisons on every library read. Thread CPU, so a
    /// loaded host doesn't fail it; the quadratic search took seconds here.
    #[test]
    fn naming_every_game_of_a_big_system_by_checksum_is_linear() {
        let mut games: Vec<super::Game> =
            (0..30_000).map(|i| super::Game { name: format!("Gaem {i:05}"), path: format!("/storage/roms/snes/Gaem {i:05}.sfc").into() }).collect();
        let known: crate::rom_id::Names = games.iter().enumerate().map(|(i, g)| (g.path.clone(), format!("Game {i:05} (USA)"))).collect();
        let cpu = || {
            let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) }, 0);
            std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
        };
        let t = cpu();
        super::take_known_names(&mut games, &known);
        let took = cpu() - t;
        assert_eq!(games[0].name, "Game 00000");
        assert_eq!(games[29_999].name, "Game 29999");
        assert!(took < std::time::Duration::from_millis(1500), "naming 30,000 games took {took:?} of CPU");
    }

    #[test]
    fn an_article_glued_to_its_title_by_missing_spaces_is_still_moved_to_the_front() {
        assert_eq!(display_name("Legend of Zelda,The-Oracle of Ages"), "The Legend of Zelda - Oracle of Ages");
        assert_eq!(display_name("Legend of Zelda,The-Oracle of Ages (USA)"), "The Legend of Zelda - Oracle of Ages");
        assert_eq!(display_name("Legend of Zelda, The-Oracle of Seasons"), "The Legend of Zelda - Oracle of Seasons");
        assert_eq!(display_name("Legend of Zelda,The"), "The Legend of Zelda");
        assert_eq!(display_name("Spider-Man"), "Spider-Man");
        assert_eq!(display_name("Hunter,Anna-X"), "Hunter,Anna-X", "an article must end where it ends");
    }

    #[test]
    fn title_case_names_a_file_name_without_capitals_and_leaves_every_other_name_alone() {
        use super::title_case;
        let cases = [
            // The two names from the real run.
            ("libbet and the magic floor", "Libbet and the Magic Floor"),
            ("concentration room", "Concentration Room"),
            // Small words stay small, except first and after a subtitle dash or colon.
            ("a link to the past", "A Link to the Past"),
            ("lord of the rings - the two towers", "Lord of the Rings - The Two Towers"),
            ("legend of zelda: link's awakening", "Legend of Zelda: Link's Awakening"),
            ("in and out", "In and Out"),
            // Roman numerals stay upper case.
            ("super mario land ii", "Super Mario Land II"),
            ("final fantasy iv", "Final Fantasy IV"),
            // Words with a digit are kept as they are.
            ("sf2ce", "sf2ce"),
            ("tetris 2x", "Tetris 2x"),
            // Hyphens start a new word, punctuation stays.
            ("spider-man", "Spider-Man"),
            ("dr. mario & friends", "Dr. Mario & Friends"),
            // A name with any capital letter is left alone, and so is an empty one.
            ("Super mario", "Super mario"),
            ("Tetris", "Tetris"),
            ("", ""),
        ];
        for (name, cased) in cases {
            assert_eq!(title_case(name), cased, "{name:?}");
        }
    }

    #[test]
    fn a_lowercase_file_shows_cased_and_a_gamelist_name_is_kept_as_it_is() {
        use super::{load_with, Gamelists};
        let dir = TestDir::new("title-lib");
        let roms = dir.join("gb");
        std::fs::create_dir_all(&roms).unwrap();
        for f in ["libbet and the magic floor.gb", "concentration room.gb", "sf2ce.gb"] {
            std::fs::write(roms.join(f), b"x").unwrap();
        }
        std::fs::write(
            roms.join("gamelist.xml"),
            "<gameList><game><path>./sf2ce.gb</path><name>street fighter ii</name></game></gameList>",
        )
        .unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension></system></systemList>", roms.display())).unwrap();
        let names = |l: Vec<super::System>| l[0].games.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        let places = crate::gamelist::Locations::none();
        let data = dir.join("data");
        let with = load_with(&cfg, Some(&Gamelists { data_dir: &data, places: &places })).unwrap();
        assert_eq!(names(with), ["Concentration Room", "Libbet and the Magic Floor", "street fighter ii"], "the gamelist's name is not cased");
    }

    #[test]
    fn moonlights_scripts_are_not_games_on_the_shelf() {
        let dir = TestDir::new("moonlight-lib");
        for (sys, file) in [("moonlight", "Steam.sh"), ("gba", "Game.gba")] {
            std::fs::create_dir_all(dir.join(sys)).unwrap();
            std::fs::write(dir.join(sys).join(file), b"x").unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        let entry = |name: &str, ext: &str| format!("<system><name>{name}</name><path>{}</path><extension>{ext}</extension></system>", dir.join(name).display());
        std::fs::write(&cfg, format!("<systemList>{}{}</systemList>", entry("moonlight", ".sh"), entry("gba", ".gba"))).unwrap();
        let names: Vec<String> = super::load(&cfg).unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["gba".to_string()]);
        assert_eq!(all_systems(&cfg).unwrap().len(), 1, "nor a tile in Add games");
    }

    /// VDEV-ROUND-2026-10-25: ROCKNIX's es_systems.cfg has "imageviewer" ("Screenshots") on the folder HOME + A writes
    /// to, with .png among its extensions: the screenshots were a system of "games" on Home after the next scan.
    #[test]
    fn screenshots_are_not_a_system_of_games() {
        let dir = TestDir::new("imageviewer-lib");
        for (sys, file) in [("screenshots/gba", "Game 2026-10-25 18-10-00.png"), ("gba", "Game.gba")] {
            std::fs::create_dir_all(dir.join(sys)).unwrap();
            std::fs::write(dir.join(sys).join(file), b"x").unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        let entry = |name: &str, folder: &str, ext: &str| format!("<system><name>{name}</name><fullname>Screenshots</fullname><path>{}</path><extension>{ext}</extension></system>", dir.join(folder).display());
        std::fs::write(&cfg, format!("<systemList>{}{}</systemList>", entry("imageviewer", "screenshots", ".jpg .png .mp4"), entry("gba", "gba", ".gba"))).unwrap();
        let names: Vec<String> = super::load(&cfg).unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["gba".to_string()]);
        assert_eq!(all_systems(&cfg).unwrap().len(), 1, "nor a tile in Add games");
    }

    /// What a whole console's choice reaches is what its folders on the card hold, whatever the shelf's list says: hidden
    /// games, and ones that came after the list was read. Those of another console, of another folder of a merged shelf, or
    /// gone from the card don't count.
    #[test]
    fn installed_games_are_the_cards_whatever_the_shelf_lists() {
        let dir = TestDir::new("installed-lib");
        let add = |f: &str| {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), b"x").unwrap();
        };
        ["megadrive/Shown.md", "megadrive/Hidden.md", "megadrive/Gone.md", "megadrive/Deleted.md", "genesis/Other.md", "genesis/Off.md",
            "Mega Drive/Second card.md", "gba/Else.gba"].map(add);
        let cfg = dir.join("es_systems.cfg");
        let entry = |name: &str, full: &str, ext: &str| format!("<system><name>{name}</name><fullname>{full}</fullname><path>{}</path><extension>{ext}</extension></system>", dir.join(name).display());
        std::fs::write(&cfg, format!("<systemList>{}{}{}</systemList>", entry("megadrive", "Sega Mega Drive", ".md"), entry("genesis", "Sega Genesis", ".md"), entry("gba", "Game Boy Advance", ".gba"))).unwrap();
        let data = dir.join("data");
        let mut meta = crate::library_meta::LibraryMeta::load(&data);
        let hide = ["megadrive/Hidden.md", "megadrive/Gone.md", "genesis/Off.md", "Mega Drive/Second card.md", "gba/Else.gba"];
        meta.set_hidden_many(&hide.map(|f| dir.join(f))).unwrap();

        // The shelf's list stays as it is from here on.
        let systems = super::load_shown(&cfg, &data).unwrap();
        let [shelf] = &systems[..] else { panic!("one merged shelf: {systems:?}") };
        std::fs::remove_file(dir.join("megadrive/Gone.md")).unwrap();
        std::fs::remove_file(dir.join("megadrive/Deleted.md")).unwrap();
        ["megadrive/Late.md", "megadrive/Folder/Late too.md", "genesis/Late other.md", "gba/Late else.gba"].map(add);

        for remembered in [None, Some(data.as_path())] {
            let found = |system: &str| {
                let mut found = super::installed_games(&cfg, remembered, system, shelf);
                found.sort();
                found
            };
            let paths = |files: &[&str]| files.iter().map(|f| dir.join(f)).collect::<Vec<_>>();
            assert_eq!(found("megadrive"), paths(&["Mega Drive/Second card.md", "megadrive/Folder/Late too.md", "megadrive/Hidden.md", "megadrive/Late.md", "megadrive/Shown.md"]));
            assert_eq!(found("genesis"), paths(&["genesis/Late other.md", "genesis/Off.md", "genesis/Other.md"]));
        }

        // The console's folders are not named any more: what the shelf lists and the card still has stays counted.
        std::fs::write(&cfg, format!("<systemList>{}</systemList>", entry("gba", "Game Boy Advance", ".gba"))).unwrap();
        assert_eq!(super::installed_games(&cfg, None, "megadrive", shelf), [dir.join("megadrive/Shown.md")]);
    }

    /// A game can come while its folder's time stays as it was (FAT's coarse steps, a copy with its dates kept). The list
    /// remembered from the last scan misses it; read for a save (no `remembered`), the folder itself is asked.
    #[test]
    fn installed_games_read_for_a_save_trust_no_remembered_folder() {
        let dir = TestDir::new("installed-remembered");
        let gba = dir.join("gba");
        std::fs::create_dir_all(&gba).unwrap();
        std::fs::write(gba.join("Game.gba"), b"x").unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>gba</name><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
        let data = dir.join("data");
        let systems = super::load_shown(&cfg, &data).unwrap();
        let unchanged = crate::library_cache::remember_as_unchanged(&gba);
        std::fs::write(gba.join("Played.gba"), b"x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2150)); // The folder settles (`library_cache`).
        unchanged();
        let count = |remembered| super::installed_games(&cfg, remembered, "gba", &systems[0]).len();
        assert_eq!(count(Some(data.as_path())), 1, "the folder looks unchanged");
        assert_eq!(count(None), 2);
    }

    #[test]
    fn hidden_games_leave_the_list_and_a_system_left_empty_goes_with_them() {
        let dir = TestDir::new("hidden-lib");
        for (sys, file) in [("gba", "Alpha.gba"), ("gba", "Beta.gba"), ("gb", "Solo.gb")] {
            std::fs::create_dir_all(dir.join(sys)).unwrap();
            std::fs::write(dir.join(sys).join(file), b"x").unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        let entry = |name: &str, ext: &str| format!("<system><name>{name}</name><path>{}</path><extension>{ext}</extension></system>", dir.join(name).display());
        std::fs::write(&cfg, format!("<systemList>{}{}</systemList>", entry("gba", ".gba"), entry("gb", ".gb"))).unwrap();
        let data = dir.join("data");
        assert_eq!(super::load_shown(&cfg, &data).unwrap(), super::load(&cfg).unwrap(), "nothing hidden, no library.json: the same list");
        let mut meta = crate::library_meta::LibraryMeta::load(&data);
        meta.set_hidden(&dir.join("gba/Beta.gba"), true).unwrap();
        meta.set_hidden(&dir.join("gb/Solo.gb"), true).unwrap();
        let shown = super::load_shown(&cfg, &data).unwrap();
        let names: Vec<(String, Vec<String>)> = shown.iter().map(|s| (s.name.clone(), s.games.iter().map(|g| g.name.clone()).collect())).collect();
        assert_eq!(names, vec![("gba".to_string(), vec!["Alpha".to_string()])], "Beta and the Game Boy (its only game) are gone");
        meta.set_hidden(&dir.join("gb/Solo.gb"), false).unwrap();
        assert_eq!(super::load_shown(&cfg, &data).unwrap().len(), 2, "shown again");
    }

    fn disc_dir(tag: &str, files: &[(&str, &str)]) -> crate::testutil::TestDir {
        let dir = TestDir::new(&format!("disc-{tag}"));
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    fn names(games: &[super::Game]) -> Vec<String> {
        games.iter().map(|g| g.path.file_name().unwrap().to_str().unwrap().to_string()).collect()
    }

    fn exts(list: &[&str]) -> Vec<String> {
        list.iter().map(|e| e.to_string()).collect()
    }

    #[test]
    fn a_disc_image_a_cue_sheet_points_at_is_not_listed_twice() {
        // The Saturn homebrew of the virtual device: Twelve Snakes.cue + Twelve Snakes.iso are one game.
        let dir = disc_dir(
            "cue",
            &[
                ("Twelve Snakes.cue", "FILE \"Twelve Snakes.iso\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n"),
                ("Twelve Snakes.iso", "x"),
                ("Lone Disc.iso", "x"),
                ("Other.chd", "x"),
            ],
        );
        let games = super::scan(&dir, &exts(&["cue", "iso", "chd"]));
        assert_eq!(names(&games), ["Lone Disc.iso", "Other.chd", "Twelve Snakes.cue"], "the sheet stays, the image it names goes, unreferenced files stay");
        assert_eq!(super::count_games("saturn", &dir, &exts(&["cue", "iso", "chd"])), 3, "Add games counts them the same way");
    }

    #[test]
    fn m3u_playlists_hide_their_discs_and_the_tracks_of_those() {
        let dir = disc_dir(
            "m3u",
            &[
                ("Game.m3u", "Game (Disc 1).cue\r\n# a comment\n\nGame (Disc 2).cue\n"),
                ("Game (Disc 1).cue", "FILE \"Game (Disc 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n"),
                ("Game (Disc 2).cue", "FILE \"game (disc 2).BIN\" BINARY\n  TRACK 01 MODE2/2352\n"),
                ("Game (Disc 1).bin", "x"),
                ("Game (Disc 2).bin", "x"),
                ("Other.cue", "FILE \"Other.bin\" BINARY\n"),
                ("Other.bin", "x"),
            ],
        );
        let games = super::scan(&dir, &exts(&["m3u", "cue", "bin"]));
        assert_eq!(names(&games), ["Game.m3u", "Other.cue"], "the playlist hides its cues, and the cues (hidden or not) hide their bins; matching ignores case");
    }

    #[test]
    fn a_playlist_hides_its_discs_in_a_folder_beside_it() {
        // Night QA 27.11.2026 (Android, the same scan): "Game.m3u" naming "Game/Disc 1.iso" put the playlist and both
        // discs on the shelf; with the discs next to it, one entry. Every way of writing the folder, every disc type.
        let dir = TestDir::new("m3u-subfolder");
        let put = |rel: &str, text: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("Night QA Disc Switch.m3u", "Night QA Disc Switch/Disc 1.iso\r\n./night qa disc switch/DISC 2.ISO\n");
        put("Night QA Disc Switch/Disc 1.iso", "x");
        put("Night QA Disc Switch/Disc 2.iso", "x");
        put("Windows.m3u", "Win Discs\\Win (Disc 1).cue\nWin Discs\\Win (Disc 2).chd\n");
        put("Win Discs/Win (Disc 1).cue", "FILE \"Win (Disc 1).bin\" BINARY\n");
        put("Win Discs/Win (Disc 1).bin", "x");
        put("Win Discs/Win (Disc 2).chd", "x");
        // A disc the playlist doesn't name stays a game; one two folders down was never on the shelf.
        put("Extras/Bonus.iso", "x");
        // A playlist with one disc in its folder and one beside it that is gone still starts from the first;
        // one whose discs are all gone, in its folder and beside it, can't start and is named as broken.
        put("Mixed.m3u", "Mixed/Disc 1.iso\nMixed Disc 2.iso\n");
        put("Mixed/Disc 1.iso", "x");
        put("Gone.m3u", "Gone/Disc 1.iso\nGone Disc 2.iso\n");
        put("Gone/Other.iso", "x");
        let types = exts(&["m3u", "cue", "bin", "chd", "iso"]);
        let games = super::scan(&dir, &types);
        let listed: Vec<String> = games.iter().map(|g| g.path.strip_prefix(&dir).unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(listed, ["Extras/Bonus.iso", "Gone/Other.iso", "Mixed.m3u", "Night QA Disc Switch.m3u", "Windows.m3u"], "one entry per playlist");
        assert_eq!(super::count_games("psx", &dir, &types), 5, "Add games counts the same");
        let mut broken = Vec::new();
        super::scan_into(&dir, &types, &mut broken);
        assert_eq!(broken.iter().map(|b| b.sheet.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), ["Gone.m3u"]);
    }

    #[test]
    fn a_playlist_starts_from_discs_several_folders_down() {
        let dir = TestDir::new("m3u-deep");
        let put = |rel: &str, text: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        // Beside the playlist nothing is there; two folders down (written as Windows does, in other capitals) one disc is.
        put("Final Fantasy VII.m3u", "Final Fantasy VII (USA) (Disc 2).chd\nDiscs\\FF7\\Final Fantasy VII (USA) (Disc 1).chd\n");
        put("discs/ff7/Final Fantasy VII (USA) (Disc 1).chd", "x");
        // A disc three folders down that isn't there, and one outside the folder: neither starts the playlist.
        put("Gone.m3u", "Gone (Disc 1).chd\na/b/c/Gone (Disc 2).chd\n");
        put("roms/Outside.m3u", "Lost.chd\n../discs/ff7/Final Fantasy VII (USA) (Disc 1).chd\n");
        let types = exts(&["m3u", "chd"]);
        let mut broken = Vec::new();
        assert_eq!(names(&super::scan_into(&dir, &types, &mut broken)), ["Final Fantasy VII.m3u"]);
        let mut lost: Vec<_> = broken.iter().map(|b| b.sheet.file_name().unwrap().to_str().unwrap()).collect();
        lost.sort();
        assert_eq!(lost, ["Gone.m3u", "Outside.m3u"]);
        // Copied there later: the scan kept from before is no longer good, though no folder it stamped has changed.
        let (mut subdirs, mut watched) = (Vec::new(), Vec::new());
        std::fs::create_dir_all(dir.join("a/b/c")).unwrap();
        super::scan_stamped(&dir, &types, &mut subdirs, &mut watched);
        put("a/b/c/Gone (Disc 2).chd", "x");
        let changed = |list: &[(String, crate::library_cache::EntryStamp)]| list.iter().any(|(rel, was)| crate::library_cache::EntryStamp::of(&dir.join(rel)) != Some(*was));
        assert!(!changed(&subdirs) && changed(&watched), "{watched:?}");
    }

    #[test]
    fn gdi_sheets_hide_their_tracks_and_a_sheet_the_system_does_not_list_hides_nothing() {
        let dir = disc_dir(
            "gdi",
            &[
                ("Crazy.gdi", "3\n1 0 4 2352 track01.bin 0\n2 756 0 2352 \"track 02.raw\" 0\n3 45000 4 2352 track03.bin 0\n"),
                ("track01.bin", "x"),
                ("track 02.raw", "x"),
                ("track03.bin", "x"),
                ("Solo.cue", "FILE \"Solo.bin\" BINARY\n"),
                ("Solo.bin", "x"),
            ],
        );
        let games = super::scan(&dir, &exts(&["gdi", "bin", "raw"]));
        assert_eq!(names(&games), ["Crazy.gdi", "Solo.bin"], ".cue is not a type of this system: nothing may vanish because of a file it cannot list");
    }

    /// A real /storage/roms/psx: a folder per game, as the discs came from the dump.
    fn psx_folders(tag: &str) -> crate::testutil::TestDir {
        let dir = TestDir::new(&format!("psxdirs-{tag}"));
        let put = |rel: &str, text: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("Gran Turismo 2 Plus/Gran Turismo 2 Plus.bin", "x");
        put("Gran Turismo 2 Plus/Gran Turismo 2 Plus.cue", "FILE \"Gran Turismo 2 Plus.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n");
        put("Xenogears/Xenogears.m3u", "Xenogears_PW_CD1.cue\nXenogears_PW_CD2.cue\n");
        for cd in ["CD1", "CD2"] {
            put(&format!("Xenogears/Xenogears_PW_{cd}.bin"), "x");
            put(&format!("Xenogears/Xenogears_PW_{cd}.cue"), &format!("FILE \"Xenogears_PW_{cd}.bin\" BINARY\n"));
        }
        // Not games: a hidden folder, an import folder, nothing launchable, and a folder two levels down.
        put(".thumbnails/Junk.cue", "");
        put("_saves-import/Old.cue", "");
        put("Manuals/readme.txt", "x");
        put("Deep/Deeper/Hidden Game.cue", "");
        // Two unrelated games in one folder keep their own names; a loose game next to the folders stays as it is.
        put("Pack/Alpha.cue", "FILE \"Alpha.bin\" BINARY\n");
        put("Pack/Alpha.bin", "x");
        put("Pack/Beta.chd", "x");
        put("Loose.chd", "x");
        dir
    }

    #[test]
    fn game_folders_one_level_down_are_games() {
        let dir = psx_folders("scan");
        let games = super::scan(&dir, &exts(&["bin", "cue", "chd", "iso", "m3u", "pbp"]));
        let listed: Vec<(String, String)> = games
            .iter()
            .map(|g| (g.name.clone(), g.path.strip_prefix(&dir).unwrap().to_str().unwrap().to_string()))
            .collect();
        let want = [
            ("Alpha", "Pack/Alpha.cue"),
            ("Beta", "Pack/Beta.chd"),
            ("Gran Turismo 2 Plus", "Gran Turismo 2 Plus/Gran Turismo 2 Plus.cue"),
            ("Loose", "Loose.chd"),
            ("Xenogears", "Xenogears/Xenogears.m3u"),
        ];
        assert_eq!(listed, want.map(|(n, p)| (n.to_string(), p.to_string())), "one entry per game: its m3u, or its only disc file, named after the folder");
        assert_eq!(super::count_games("psx", &dir, &exts(&["bin", "cue", "chd", "iso", "m3u", "pbp"])), 5, "Add games counts the same");
    }

    #[cfg(unix)]
    #[test]
    fn entry_types_keep_file_and_folder_symlinks_and_skip_dangling_links() {
        use std::os::unix::fs::symlink;
        let d = TestDir::new("scan-entry-types");
        let roms = d.join("roms");
        let target = d.join("target");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(target.join("Folder/deeper")).unwrap();
        for p in [roms.join("Plain.gbc"), roms.join(".hidden.gbc"), target.join("File.gbc"),
                  target.join("Folder/Game.gbc"), target.join("Folder/deeper/Not scanned.gbc")] {
            std::fs::write(p, b"x").unwrap();
        }
        symlink(target.join("File.gbc"), roms.join("Linked file.gbc")).unwrap();
        symlink(target.join("Folder"), roms.join("Linked folder")).unwrap();
        symlink(target.join("absent"), roms.join("Broken.gbc")).unwrap();
        symlink(target.join("Folder"), roms.join("_ignored")).unwrap();
        let games = super::scan(&roms, &exts(&["gbc"]));
        assert_eq!(games.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
                   ["Linked file", "Linked folder", "Plain"]);
        assert_eq!(super::scan_flat(&roms, &exts(&["gbc"])).len(), 2);
    }

    #[test]
    fn folder_named_games_of_dos_and_scummvm_are_left_to_hostsys() {
        let dir = TestDir::new("pcdirs");
        std::fs::create_dir_all(dir.join("pc/Doom")).unwrap();
        std::fs::write(dir.join("pc/Doom/doom.zip"), b"x").unwrap();
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>pc</name><path>{}</path><extension>.zip</extension></system></systemList>", dir.join("pc").display())).unwrap();
        let systems = super::load(&cfg).unwrap();
        let paths: Vec<_> = systems[0].games.iter().map(|g| g.path.clone()).collect();
        assert_eq!(paths, [dir.join("pc/Doom")], "the folder once, started by DOSBox Pure, not also its zip");
    }

    /// 25.11.2026: clean names, no stray numbers. Numbered collections' release numbers in front of the name (GBA, NDS,
    /// SNES), versions without a v and underscores leave the name; the file keeps its name (saves hang on it). No test
    /// had a numbered name: the old tests only knew No-Intro names and "0239 Title".
    #[test]
    fn scene_release_numbers_versions_and_underscores_leave_the_shown_name() {
        for (file, shown) in [
            ("0902 - MegaMan & Bass (U)(Venom)", "MegaMan & Bass"),
            ("1432 - Harvest Moon - Friends of Mineral Town (E)(GBA)", "Harvest Moon - Friends of Mineral Town"),
            ("1128 - Anno 1701 - Dawn of Discovery (E)(FireX)", "Anno 1701 - Dawn of Discovery"),
            ("0111 - Advance Wars - Dual Strike (E)(FCT)", "Advance Wars - Dual Strike"),
            ("1572-Super Street Fighter 2 - The New Challengers (E)", "Super Street Fighter 2 - The New Challengers"),
            ("3700-Super Star Wars - Return of the Jedi (E)", "Super Star Wars - Return of the Jedi"),
            ("0310 NBA Jam (U)", "NBA Jam"),
            ("1238-Eek! the Cat", "Eek! the Cat"),
            ("0463 - Legend of Zelda, The - The Minish Cap (E)", "The Legend of Zelda - The Minish Cap"),
            ("Pokemon Ash Gray 4.5.3", "Pokemon Ash Gray"),
            ("Metroid Spooky Mission 1.2.1", "Metroid Spooky Mission"),
            ("monomyth_v1_0", "monomyth"),
            ("super_mario_bros (Hack)", "super mario bros"),
            // Real titles with numbers stay as they are.
            ("1942 (Japan, USA)", "1942"),
            ("1943 - The Battle of Midway (USA)", "1943 - The Battle of Midway"),
            ("1944 - The Loop Master (USA 000620)", "1944 - The Loop Master"),
            ("2048 (World)", "2048"),
            ("2020 Super Baseball (USA)", "2020 Super Baseball"),
            ("2064 - Read Only Memories", "2064 - Read Only Memories"),
            ("007 - GoldenEye (USA)", "007 - GoldenEye"),
            ("007 - The World Is Not Enough (USA)", "007 - The World Is Not Enough"),
            ("1080 Snowboarding (Japan, USA) (En,Ja)", "1080 Snowboarding"),
            ("1080\u{b0} Snowboarding (USA)", "1080\u{b0} Snowboarding"),
            ("1001 Spikes", "1001 Spikes"),
            ("3D Tetris (USA)", "3D Tetris"),
            ("4 in 1 (Europe)", "4 in 1"),
            ("100 Bullets", "100 Bullets"),
            ("12345 Longer", "12345 Longer"),
            ("1990-1995 Collection", "1990-1995 Collection"),
            ("0902", "0902"),
            ("0902 - ", "0902 -"),
            ("radicalred 4.1", "radicalred 4.1"),
            ("Tekken 3", "Tekken 3"),
            ("SLES_556.74", "SLES_556.74"),
        ] {
            assert_eq!(display_name(file), shown, "{file}");
        }
        assert_eq!(super::name_extras("Pokemon Ash Gray 4.5.3 (Hack)"), ["4.5.3", "(Hack)"]);
        assert_eq!(super::shelf_name("1432 - Harvest Moon - Friends of Mineral Town (E)(GBA)"), "Harvest Moon - Friends of Mineral Town", "recents and history show the shelf's name");
    }

    /// A numbered scene file and a No-Intro file of one game in one folder: both show the bare title, told apart by their
    /// tags, so the shelf has no number and still no two rows a player can't tell apart.
    #[test]
    fn a_numbered_scene_file_beside_its_no_intro_twin_is_told_apart_by_its_tags() {
        let dir = TestDir::new("scene-twins");
        let nds = dir.join("roms/nds");
        std::fs::create_dir_all(&nds).unwrap();
        for file in ["0479 - New Super Mario Bros. (E)(Supremacy).nds", "New Super Mario Bros. (Europe).nds", "0201 - Mario Kart DS (E)(Spliff).nds"] {
            std::fs::write(nds.join(file), b"fixture").unwrap();
        }
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>nds</name><path>{}</path><extension>.nds</extension></system></systemList>", nds.display())).unwrap();
        let systems = super::load(&cfg).unwrap();
        let names: Vec<&str> = systems[0].games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Mario Kart DS", "New Super Mario Bros. (E) (Supremacy)", "New Super Mario Bros. (Europe)"]);
    }

    #[test]
    fn cleans_release_names() {
        assert_eq!(display_name("Tetris (World) (Rev 1)"), "Tetris");
        assert_eq!(display_name("Legend of Zelda, The - Link's Awakening DX (USA, Europe) (Rev 2)"), "The Legend of Zelda - Link's Awakening DX");
        assert_eq!(display_name("Super Metroid (Japan, USA) (En,Ja) [!]"), "Super Metroid");
        assert_eq!(display_name("uCity"), "uCity");
        assert_eq!(display_name("(Proto)"), "(Proto)");
        assert_eq!(display_name("Mario Kart - Double Dash!! (USA).nkit"), "Mario Kart - Double Dash!!");
    }

    /// First-run test 2026-10-24, finding #17: "Pipes.v1.02.zip" was shown as "Pipes.v1.02".
    #[test]
    fn versions_at_the_end_of_a_name_are_left_out_and_titles_that_only_look_like_one_stay() {
        for (file, shown) in [
            ("Pipes.v1.02", "Pipes"),
            ("Pipes_v1.2", "Pipes"),
            ("Pipes-v3", "Pipes"),
            ("Pipes v1.02", "Pipes"),
            ("Pipes V1.0 (World)", "Pipes"),
            ("Pipes v2", "Pipes"),
            ("Legend of Zelda, The v1.1", "The Legend of Zelda"),
            ("uCity v1.3 [!]", "uCity"),
            // Titles: no number after the V, a capital V and a whole number after a space, a version alone.
            ("Final Fantasy V", "Final Fantasy V"),
            ("Mega Man V (USA)", "Mega Man V"),
            ("Robo V2", "Robo V2"),
            ("Revolution X", "Revolution X"),
            ("Driv3r", "Driv3r"),
            ("Elite v", "Elite v"),
            ("v1.0", "v1.0"),
            ("Tetris v1.x", "Tetris v1.x"),
            ("Dev2", "Dev2"),
        ] {
            assert_eq!(display_name(file), shown, "{file}");
        }
        assert_eq!(super::split_version("Pipes.v1.02"), ("Pipes", Some("v1.02")));
        assert_eq!(super::name_extras("Pipes.v1.02 (World) [b1]"), ["v1.02", "(World)", "[b1]"]);
    }

    fn put(dir: &std::path::Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// First-run test 2026-10-24, finding #8: "Tobu Tobu Girl (World)" and "(Europe)" were two rows "Tobu Tobu Girl".
    #[test]
    fn games_of_the_same_name_get_back_what_tells_them_apart_and_the_rest_of_the_list_stays() {
        let dir = TestDir::new("twins");
        for f in [
            "Alpha.gb",
            "Tobu Tobu Girl (World).gb",
            "Tobu Tobu Girl (Europe).gb",
            "Tobu Tobu Girl 2.gb",
            "Pipes.v1.02.gb",
            "Pipes.v1.03.gb",
            "Game (USA).gb",
            "Game (USA) (Rev 1).gb",
            "Same (World).gb",
            "Same (World).zip",
            "Zeta.gb",
            // Two folders with several games each: the same file name twice, told apart by the folder.
            "Pack A/Tetris.gb",
            "Pack A/Other A.gb",
            "Pack B/Tetris.gb",
            "Pack B/Other B.gb",
        ] {
            put(&dir, &format!("gb/{f}"), "x");
        }
        let cfg = dir.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>gb</name><path>{}</path><extension>.gb .zip</extension></system></systemList>", dir.join("gb").display())).unwrap();
        let systems = super::load(&cfg).unwrap();
        let listed: Vec<(String, String)> =
            systems[0].games.iter().map(|g| (g.name.clone(), g.path.strip_prefix(dir.join("gb")).unwrap().to_str().unwrap().to_string())).collect();
        let want = [
            ("Alpha", "Alpha.gb"),
            ("Game", "Game (USA).gb"),
            ("Game (Rev 1)", "Game (USA) (Rev 1).gb"),
            ("Other A", "Pack A/Other A.gb"),
            ("Other B", "Pack B/Other B.gb"),
            ("Pipes v1.02", "Pipes.v1.02.gb"),
            ("Pipes v1.03", "Pipes.v1.03.gb"),
            ("Same (GB)", "Same (World).gb"),
            ("Same (ZIP)", "Same (World).zip"),
            ("Tetris (Pack A)", "Pack A/Tetris.gb"),
            ("Tetris (Pack B)", "Pack B/Tetris.gb"),
            ("Tobu Tobu Girl (Europe)", "Tobu Tobu Girl (Europe).gb"),
            ("Tobu Tobu Girl (World)", "Tobu Tobu Girl (World).gb"),
            ("Tobu Tobu Girl 2", "Tobu Tobu Girl 2.gb"),
            ("Zeta", "Zeta.gb"),
        ];
        assert_eq!(listed, want.map(|(n, p)| (n.to_string(), p.to_string())), "each double lengthened by what it alone has, in its place");
    }

    /// First-run test 2026-10-24, finding #11: a .cue whose .bin is missing was listed as a game and failed to start.
    #[test]
    fn a_cue_written_in_latin1_finds_its_file_with_an_umlaut() {
        let dir = TestDir::new("cue-latin1");
        std::fs::write(dir.join("Müller.cue"), b"FILE \"M\xfcller.bin\" BINARY\n  TRACK 01 MODE2/2352\n").unwrap();
        std::fs::write(dir.join("Müller.bin"), b"x").unwrap();
        let (n, broken) = super::look_at_folder("psx", &dir, &["cue".to_string(), "bin".to_string()]);
        assert_eq!((n, broken), (1, Vec::new()), "the sheet is the one game, nothing missing");
    }

    /// Journey fix 2: what the shelf leaves out is counted, so a copy that vanished without a word can be pointed at.
    #[test]
    fn unread_things_are_counted_for_the_rescan() {
        let roms = TestDir::new("unread-count");
        let psx = roms.join("psx");
        std::fs::create_dir_all(&psx).unwrap();
        std::fs::create_dir_all(roms.join("Old Stuff")).unwrap();
        std::fs::write(psx.join("Lost.cue"), "FILE \"Lost.bin\" BINARY\n  TRACK 01 MODE2/2352\n").unwrap();
        std::fs::write(roms.join("Old Stuff/Sonic.md"), b"x").unwrap();
        let sys = |id: &str, folder: &str, ext: &str| SysInfo { id: id.into(), name: id.into(), folder: folder.into(), path: roms.join(folder), extensions: vec![ext.into(), "cue".into()] };
        let catalog = vec![sys("psx", "psx", "bin"), sys("megadrive", "megadrive", "md")];
        assert_eq!(super::unread_count(&catalog), 2, "the cue without its bin and the folder no system reads");
        std::fs::write(psx.join("Lost.bin"), b"x").unwrap();
        assert_eq!(super::unread_count(&catalog), 1, "the disc is whole now");
    }

    /// Journey fix 2, rest: a file type another system takes, and a game too many folders deep, count as unread too.
    #[test]
    fn a_wrong_file_type_and_a_too_deep_game_are_counted_as_unread() {
        let roms = TestDir::new("unread-misfiled");
        let snes = roms.join("snes");
        std::fs::create_dir_all(snes.join("Collection/Hacks")).unwrap();
        std::fs::create_dir_all(snes.join("media")).unwrap();
        std::fs::create_dir_all(roms.join("gba")).unwrap();
        std::fs::write(snes.join("Fine.sfc"), b"x").unwrap();
        std::fs::write(snes.join("Notes.txt"), b"x").unwrap();
        std::fs::write(snes.join("Fine.srm"), b"x").unwrap();
        std::fs::write(snes.join("media/Fine.gba"), b"x").unwrap();
        let sys = |id: &str, ext: &str| SysInfo { id: id.into(), name: id.into(), folder: id.into(), path: roms.join(id), extensions: vec![ext.into()] };
        let catalog = vec![sys("snes", "sfc"), sys("gba", "gba")];
        assert_eq!(super::misfiled_count(&catalog), 0, "a game, notes, a save and a scraper's folder are nothing to report");
        std::fs::write(snes.join("Wrong.gba"), b"x").unwrap();
        assert_eq!(super::misfiled_count(&catalog), 1, "a GBA game in the SNES folder");
        std::fs::write(snes.join("Collection/Hacks/Deep.sfc"), b"x").unwrap();
        std::fs::write(snes.join("Collection/Hacks/Deeper.sfc"), b"x").unwrap();
        assert_eq!(super::misfiled_count(&catalog), 2, "plus the folder two levels down, once");
        std::fs::write(snes.join("Collection/Right.sfc"), b"x").unwrap();
        assert_eq!(super::misfiled_count(&catalog), 2, "one level down is read, so it is no trouble");
    }

    #[test]
    fn disc_tracks_named_by_sheets_are_not_counted_as_misfiled() {
        let roms = TestDir::new("disc-tracks-not-misfiled");
        let sys = |id: &str, ext: &[&str]| SysInfo {
            id: id.into(),
            name: id.into(),
            folder: id.into(),
            path: roms.join(id),
            extensions: ext.iter().map(|e| e.to_string()).collect(),
        };
        let catalog = vec![
            sys("psx", &["cue", "chd", "bin", "img"]),
            sys("pcenginecd", &["cue", "chd", "ccd", "m3u"]),
            sys("saturn", &["cue", "chd", "m3u", "iso"]),
            sys("segacd", &["cue", "chd", "m3u", "iso"]),
            sys("dreamcast", &["cdi", "gdi", "chd", "m3u", "cue"]),
        ];
        for s in &catalog {
            std::fs::create_dir_all(&s.path).unwrap();
        }
        // .cue + .bin across CD systems that do not list .bin themselves.
        for (dir, game) in [("pcenginecd", "Ys Book I"), ("saturn", "NiGHTS"), ("segacd", "Sonic CD")] {
            std::fs::write(roms.join(dir).join(format!("{game}.cue")), format!("FILE \"{game}.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n")).unwrap();
            std::fs::write(roms.join(dir).join(format!("{game}.bin")), b"disc").unwrap();
        }
        // CloneCD .ccd + .img + .sub in pcenginecd.
        std::fs::write(roms.join("pcenginecd/Rondo.ccd"), b"[CloneCD]\n").unwrap();
        std::fs::write(roms.join("pcenginecd/Rondo.img"), b"disc").unwrap();
        std::fs::write(roms.join("pcenginecd/Rondo.sub"), b"sub").unwrap();
        // Dreamcast .gdi + track01.bin.
        std::fs::write(roms.join("dreamcast/Crazy Taxi.gdi"), b"1\n1 0 4 2352 track01.bin 0\n").unwrap();
        std::fs::write(roms.join("dreamcast/track01.bin"), b"track").unwrap();

        assert_eq!(super::misfiled_count(&catalog), 0, "tracks referenced by cue, gdi or ccd sheets are part of their disc");

        // An unreferenced stray .bin in pcenginecd still counts as misfiled.
        std::fs::write(roms.join("pcenginecd/Stray.bin"), b"stray").unwrap();
        assert_eq!(super::misfiled_count(&catalog), 1, "an unreferenced .bin still counts as misfiled");
    }

    /// Beginner journeys 05.12.2026: a card with only a .rar, a copy that stopped, a typo in the file type or a game
    /// straight in roms showed "No games yet" and nothing else, as if the copy never happened. Each counts as unread now
    /// (Home then points at Game check, which names it); notes, saves and the card's own files don't.
    #[test]
    fn packed_unfinished_misspelled_and_loose_games_are_counted_as_unread() {
        let roms = TestDir::new("unread-beginner");
        let sys = |id: &str, ext: &[&str]| SysInfo { id: id.into(), name: id.into(), folder: id.into(), path: roms.join(id), extensions: ext.iter().map(|e| e.to_string()).collect() };
        // A system list that takes .gz for one system and nothing for another (a custom es_systems.cfg), and .bin.
        let catalog = vec![sys("gb", &["gb", "zip"]), sys("gba", &["gba"]), sys("psx", &["bin", "cue"]), sys("arcade", &["gz"]), sys("tools", &[])];
        let fine = ["gb/Fine.gb", "gb/Notes.txt", "gb/Fine.sav", "gb/Fine.srm", "gb/Fine.gb.sav", "es_systems.cfg", "readme.txt", "._Loose.gba",
            "gba/Fine.gba", "arcade/Game.gz", "tools/Copy.part", "tools/Other.gba", "gb/Fine.gb.png", "Pocket-UI-Update-99.0.0-rocknix.ZIP",
            "pocket-ui-update-99.0.0-rocknix.zip", "scph5501.bin"];
        for f in fine {
            let path = roms.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        assert_eq!(super::unread_count(&catalog), 0, "games, notes, saves, the card's own files, an update file and a BIOS are nothing to report");
        let unread: [(&str, usize); 7] = [("gb/Packed.rar", 1), ("gb/Half.gb.part", 1), ("gb/Typo.gbb", 1), ("Loose.gba", 1), ("gba/Sub/Packed.rar", 1),
            ("gb/Two types.gb.txt", 1), ("gb/No type", 32 << 10)];
        for (n, (f, size)) in unread.iter().enumerate() {
            let path = roms.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![b'x'; *size]).unwrap();
            assert_eq!(super::unread_count(&catalog), n + 1, "{f} counts as unread, as Game check names it");
        }
    }

    #[test]
    fn a_disc_whose_track_file_is_missing_is_left_out_and_reported() {
        let dir = disc_dir(
            "lost",
            &[
                ("Lost Bin (Europe).cue", "FILE \"Lost Bin (Europe).bin\" BINARY\n  TRACK 01 MODE2/2352\n"),
                ("Here.cue", "FILE \"Here.bin\" BINARY\n"),
                ("Here.bin", "x"),
                // Written on Windows: the case differs. Kept (and its bin is not a game of its own).
                ("Cased.cue", "FILE \"CASED.BIN\" BINARY\n"),
                ("cased.bin", "x"),
                // Says nothing, or names a file in a folder we don't look into: kept, nothing is known to be missing.
                ("Empty.cue", ""),
                ("Deep.cue", "FILE \"tracks/Deep.bin\" BINARY\n"),
                ("Two.gdi", "2\n1 0 4 2352 track01.bin 0\n2 756 0 2352 track02.raw 0\n"),
                ("track01.bin", "x"),
            ],
        );
        let types = exts(&["cue", "bin", "gdi", "raw"]);
        let games = super::scan(&dir, &types);
        assert_eq!(names(&games), ["Cased.cue", "Deep.cue", "Empty.cue", "Here.cue"], "the bins of the sheets are part of them; the broken sheets are gone");
        let (n, broken) = super::look_at_folder("psx", &dir, &types);
        assert_eq!(n, 4, "Add games counts what the shelf shows");
        let report: Vec<(String, String)> = broken.iter().map(|b| (b.sheet.file_name().unwrap().to_str().unwrap().to_string(), b.missing.clone())).collect();
        let mut report = report;
        report.sort();
        assert_eq!(report, [("Lost Bin (Europe).cue".to_string(), "Lost Bin (Europe).bin".to_string()), ("Two.gdi".to_string(), "track02.raw".to_string())]);
        // The track arrives (still copying): the game is there at the next look.
        std::fs::write(dir.join("Lost Bin (Europe).bin"), "x").unwrap();
        assert!(names(&super::scan(&dir, &types)).contains(&"Lost Bin (Europe).cue".to_string()));
    }

    #[test]
    fn a_playlist_with_no_disc_that_can_start_is_left_out_and_reported() {
        let dir = disc_dir(
            "m3u-lost",
            &[
                ("Gone.m3u", "Gone (Disc 1).cue\nGone (Disc 2).cue\n"),
                ("Broken.m3u", "Broken.cue\n"),
                ("Broken.cue", "FILE \"Broken.bin\" BINARY\n"),
                ("Fine.m3u", "Fine (Disc 1).cue\nFine (Disc 2).cue\n"),
                ("Fine (Disc 1).cue", "FILE \"Fine (Disc 1).bin\" BINARY\n"),
                ("Fine (Disc 1).bin", "x"),
            ],
        );
        let types = exts(&["m3u", "cue", "bin"]);
        assert_eq!(names(&super::scan(&dir, &types)), ["Fine.m3u"], "one disc is enough to start");
        let (n, broken) = super::look_at_folder("psx", &dir, &types);
        assert_eq!(n, 1);
        let mut report: Vec<String> = broken.iter().map(|b| b.sheet.file_name().unwrap().to_str().unwrap().to_string()).collect();
        report.sort();
        assert_eq!(report, ["Broken.cue", "Broken.m3u", "Gone.m3u"]);
    }

    /// First-run test 2026-10-24, finding #10: a "Sega Genesis" folder next to megadrive was ignored without a word. Since the
    /// other-layouts work such a folder is read as the system; what is left over is a name nothing knows.
    #[test]
    fn folders_of_no_system_are_found_with_the_folder_they_should_be() {
        let dir = TestDir::new("strays");
        let sys = |id: &str, name: &str, exts: &[&str]| SysInfo {
            id: id.into(),
            name: name.into(),
            folder: format!("roms/{id}"),
            path: dir.join(id),
            extensions: exts.iter().map(|e| e.to_string()).collect(),
        };
        let catalog = vec![
            sys("gba", "Game Boy Advance", &["gba", "zip"]),
            sys("megadrive", "Sega Mega Drive", &["md", "bin", "zip"]),
            sys("psx", "Sony PlayStation", &["cue", "chd"]),
            sys("snes", "Super Nintendo", &["sfc", "smc"]),
        ];
        put(&dir, "gba/Known.gba", "x");
        put(&dir, "Sega Genesis/Sonic.md", "x");
        put(&dir, "GBA/Upper.gba", "x");
        put(&dir, "PS1/Game/Game.cue", "x");
        put(&dir, "Super Nintendo/Mario.sfc", "x");
        put(&dir, "Atari Jaguar/game.zip", "x");
        // Not strays: ROCKNIX's own, hidden, "_", empty, nothing a system takes, games two levels down only.
        put(&dir, "bios/scph1001.bin", "x");
        put(&dir, "savestates/gba/Known.state", "x");
        put(&dir, "port-files/sprout/Game.gba", "x");
        put(&dir, ".Trash/Sonic.md", "x");
        put(&dir, "_import/Sonic.md", "x");
        std::fs::create_dir_all(dir.join("Empty")).unwrap();
        put(&dir, "Stuff/readme.txt", "x");
        put(&dir, "Deep/a/b/Game.gba", "x");
        let found: Vec<String> = super::stray_folders(&dir, &catalog).into_iter().map(|s| s.name).collect();
        // The folders that mean a system ("Sega Genesis", "GBA", "PS1") are read as it, so only a name nothing knows is left.
        assert_eq!(found, ["Atari Jaguar"]);
        let foreign: Vec<(String, String)> = super::foreign_folders(&dir, &catalog).into_iter().map(|(id, p)| (id, p.file_name().unwrap().to_string_lossy().into_owned())).collect();
        let want = [("gba", "GBA"), ("psx", "PS1"), ("megadrive", "Sega Genesis"), ("snes", "Super Nintendo")];
        assert_eq!(foreign, want.map(|(i, f)| (i.to_string(), f.to_string())));
        assert_eq!(super::roms_root(&catalog), Some(dir.to_path_buf()));
        assert!(super::stray_folders(&dir.join("missing"), &catalog).is_empty(), "no roms folder: nothing to report");
        // A name only matches a system this device has.
        assert!(super::system_for_folder("Dreamcast", &catalog).is_none());
    }

    /// NEC PC-98: a card from another handheld names its folder `PC-98`, `nec-pc98` or
    /// `PC9801`. On ROCKNIX (id `pc-9800`, folder `pc98`) and on dArkOS (id and folder `pc98`) such a folder is read as the
    /// PC-98 shelf, never left over as a stray.
    #[test]
    fn pc98_folders_of_other_cards_are_read_as_the_pc98() {
        for (id, folder) in [("pc-9800", "pc98"), ("pc98", "pc98")] {
            let dir = TestDir::new("pc98-folders");
            let catalog = vec![SysInfo {
                id: id.into(),
                name: "PC-9800".into(),
                folder: format!("roms/{folder}"),
                path: dir.join(folder),
                extensions: ["d88", "fdi", "hdi", "zip"].iter().map(|e| e.to_string()).collect(),
            }];
            put(&dir, "pc98/Own.hdi", "x");
            put(&dir, "nec-pc98/Disk.d88", "x");
            put(&dir, "PC9801/Disk.fdi", "x");
            put(&dir, "NEC PC-98 (PC98)/Disk.zip", "x");
            let foreign: Vec<(String, String)> = super::foreign_folders(&dir, &catalog).into_iter().map(|(i, p)| (i, p.file_name().unwrap().to_string_lossy().into_owned())).collect();
            let want = [(id, "NEC PC-98 (PC98)"), (id, "nec-pc98"), (id, "PC9801")];
            assert_eq!(foreign, want.map(|(i, f)| (i.to_string(), f.to_string())), "{id}");
            assert!(super::stray_folders(&dir, &catalog).is_empty(), "{id}: nothing left over");
        }
    }

    /// What a Mac and Windows leave on a drive they've had in them: on the shelf none of it may ever be a game.
    fn put_computer_litter(dir: &std::path::Path) {
        for f in [
            "gba/._Metroid.gba",
            "gba/.DS_Store",
            "gba/.Metroid.gba.swp",
            "gba/.Spotlight-V100/Store-V2/Stray.gba",
            "gba/.Trashes/501/Deleted.gba",
            "gba/.fseventsd/fseventsd-uuid",
            "gba/System Volume Information/Indexed.gba",
            "gba/$RECYCLE.BIN/S-1-5-21/$R123.gba",
            "._gba",
            "._Loose.gba",
            ".DS_Store",
            ".Spotlight-V100/Store-V2/Stray.gba",
            ".Trashes/501/Deleted.gba",
            ".fseventsd/fseventsd-uuid",
            "System Volume Information/IndexerVolumeGuid",
            "System Volume Information/Indexed.gba",
            "$RECYCLE.BIN/S-1-5-21/$R123.gba",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
    }

    #[test]
    fn a_macs_and_windows_litter_is_no_game_and_no_stray_folder() {
        let t = TestDir::new("litter");
        let dir = t.join("roms");
        put_computer_litter(&dir);
        std::fs::write(dir.join("gba/Metroid.gba"), "game").unwrap();
        let exts = vec!["gba".to_string()];
        let games: Vec<String> = super::scan(&dir.join("gba"), &exts).into_iter().map(|g| g.name).collect();
        assert_eq!(games, ["Metroid"]);
        let catalog = vec![SysInfo { id: "gba".into(), name: "Game Boy Advance".into(), folder: "roms/gba".into(), path: dir.join("gba"), extensions: exts }];
        let strays: Vec<String> = super::stray_folders(&dir, &catalog).into_iter().map(|s| s.name).collect();
        assert_eq!(strays, Vec::<String>::new());
    }

    /// Bezel sets copied into `roms/frames/` beside `bios` (`bezel::frame_dirs`) are PNGs, which PICO-8 takes too: the
    /// folder is never offered as a folder of games nothing reads.
    #[test]
    fn a_bezel_set_beside_bios_is_no_stray_folder() {
        let t = TestDir::new("frames-stray");
        let dir = t.join("roms");
        std::fs::create_dir_all(dir.join("pico-8")).unwrap();
        // A set's own folder holds its PNGs too, not only its systems/ folder.
        std::fs::create_dir_all(dir.join("frames/my-bezels")).unwrap();
        std::fs::write(dir.join("frames/my-bezels/gba-4_3.png"), "png").unwrap();
        std::fs::create_dir_all(dir.join("Downloads 2")).unwrap();
        std::fs::write(dir.join("Downloads 2/Celeste.png"), "cart").unwrap();
        let exts = vec!["p8".to_string(), "png".to_string()];
        let catalog = vec![SysInfo { id: "pico-8".into(), name: "PICO-8".into(), folder: "roms/pico-8".into(), path: dir.join("pico-8"), extensions: exts }];
        let strays: Vec<String> = super::stray_folders(&dir, &catalog).into_iter().map(|s| s.name).collect();
        assert_eq!(strays, ["Downloads 2"], "a folder of carts is still offered, the bezels are not");
    }

    /// ROCKNIX writes an empty Splore.png into pico-8 at every boot (its autostart `010-pico8`); start_pico8.sh turns
    /// that name into PICO-8's game browser, which needs the official program. Without it, it is no game.
    #[test]
    fn rocknixs_splore_is_no_game_until_pico8_is_installed() {
        let t = TestDir::new("splore");
        let roms = t.join("roms");
        let pico = roms.join("pico-8");
        std::fs::create_dir_all(&pico).unwrap();
        std::fs::write(pico.join("Splore.png"), b"").unwrap();
        let cfg = t.join("es_systems.cfg");
        std::fs::write(&cfg, format!("<systemList><system><name>pico-8</name><fullname>PICO-8</fullname><path>{}</path><extension>.p8 .png</extension><command>true</command></system></systemList>", pico.display())).unwrap();
        let exts = vec!["p8".to_string(), "png".to_string()];
        assert!(super::load(&cfg).unwrap().is_empty(), "a card with only Splore has no system, so the page says 'No games yet'");
        assert_eq!(super::count_games("pico-8", &pico, &exts), 0);
        assert_eq!(super::look_at_folder("pico-8", &pico, &exts).0, 0);
        // Real carts stay, and so does a game that is only called Splore.
        std::fs::write(pico.join("Celeste.p8.png"), b"cart").unwrap();
        std::fs::write(pico.join("Splore.p8"), b"cart").unwrap();
        let names = |v: Vec<crate::library::System>| v.into_iter().flat_map(|s| s.games).map(|g| g.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(super::load(&cfg).unwrap()), ["Celeste.p8.png", "Splore.p8"]);
        assert_eq!(super::count_games("pico-8", &pico, &exts), 2);
        // With the official PICO-8 in place, Splore is its game browser as before.
        std::fs::write(pico.join("pico8_64"), b"x").unwrap();
        assert_eq!(super::count_games("pico-8", &pico, &exts), 3);
        assert!(names(super::load(&cfg).unwrap()).contains(&"Splore.png".to_string()));
        assert_eq!(super::look_at_folder("pico-8", &pico, &exts).0, 3);
    }

    #[test]
    fn all_systems_caches_parsed_es_systems_and_invalidates_on_change() {
        let t = TestDir::new("all-systems-cache");
        let cfg = t.join("es_systems.cfg");
        let xml1 = "<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>/storage/roms/gba</path><extension>.gba</extension></system></systemList>";
        std::fs::write(&cfg, xml1).unwrap();
        let before = super::all_systems_parses();
        let a = super::all_systems(&cfg).unwrap();
        let after_first = super::all_systems_parses();
        let b = super::all_systems(&cfg).unwrap();
        let c = super::all_systems(&cfg).unwrap();
        let after_hits = super::all_systems_parses();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "gba");
        assert_eq!(a.len(), b.len());
        assert_eq!(b.len(), c.len());
        assert!(after_first > before, "first call must parse");
        assert_eq!(after_hits, after_first, "repeated calls on unchanged es_systems.cfg must hit cache");

        // Rewriting es_systems.cfg with a second system invalidates the cache.
        let xml2 = "<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>/storage/roms/gba</path><extension>.gba</extension></system><system><name>snes</name><fullname>Super Nintendo</fullname><path>/storage/roms/snes</path><extension>.sfc</extension></system></systemList>";
        std::fs::write(&cfg, xml2).unwrap();
        let d = super::all_systems(&cfg).unwrap();
        assert_eq!(d.len(), 2);
        assert!(super::all_systems_parses() > after_hits, "modified es_systems.cfg must re-parse");
    }

    #[test]
    fn baseos_es_systems_merges_rocknix_and_hyphen_folder_aliases_without_duplicates() {
        let t = TestDir::new("baseos-aliases");
        let roms = t.join("roms");
        let es = t.join("es_systems.cfg");
        let cfg = include_str!("../deploy/baseos/es_systems.cfg").replace("/storage/roms", &roms.to_string_lossy());
        std::fs::write(&es, cfg).unwrap();

        // Catalog must never contain duplicate system ids.
        let catalog = super::all_systems(&es).unwrap();
        let mut seen_ids = std::collections::HashSet::new();
        for info in &catalog {
            assert!(seen_ids.insert(info.id.clone()), "duplicate system id in BaseOS es_systems.cfg: {}", info.id);
        }

        // Minimal valid PNG header so PICO-8 Splore favourite validation accepts the cached cart.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);

        // Populate both ROCKNIX/community alias folders AND canonical hyphenated folders:
        // pico8 (+ Splore favourites + zipped cart) & pico-8, tic80 & tic-80, dos (unpacked folder + zip) & pc,
        // pc98 & pc-9800, genesis & megadrive.
        for d in [
            "pico8/bbs/carts",
            "pico-8",
            "tic80",
            "tic-80",
            "dos/Doom",
            "pc",
            "pc98",
            "pc-9800",
            "genesis",
            "megadrive",
        ] {
            std::fs::create_dir_all(roms.join(d)).unwrap();
        }
        std::fs::write(roms.join("pico8/Celeste.p8.png"), &png).unwrap();
        std::fs::write(roms.join("pico8/Packaged.zip"), b"zip").unwrap();
        std::fs::write(roms.join("pico8/bbs/carts/dank_tomb-0.p8.png"), &png).unwrap();
        std::fs::write(
            roms.join("pico8/favourites.txt"),
            "| | |0 | |bbs/carts/dank_tomb-0.p8.png |dank_tomb-0 |\n",
        )
        .unwrap();
        std::fs::write(roms.join("pico-8/PicoGolf.p8"), b"pico-8 cart").unwrap();
        std::fs::write(roms.join("tic80/Star.tic"), b"tic").unwrap();
        std::fs::write(roms.join("tic80/Archive.zip"), b"zip").unwrap();
        std::fs::write(roms.join("tic-80/Moon.tic"), b"tic").unwrap();
        std::fs::write(roms.join("dos/Doom/DOOM.EXE"), b"mz").unwrap();
        std::fs::write(roms.join("dos/Keen.zip"), b"zip").unwrap();
        std::fs::write(roms.join("pc/Prince.dosz"), b"zip").unwrap();
        std::fs::write(roms.join("pc98/Touhou.hdi"), b"hdi").unwrap();
        std::fs::write(roms.join("pc-9800/Policenauts.fdi"), b"fdi").unwrap();
        std::fs::write(roms.join("genesis/Sonic.md"), b"md").unwrap();
        std::fs::write(roms.join("megadrive/Streets.md"), b"md").unwrap();

        let loaded = super::load(&es).unwrap();
        assert_eq!(loaded.len(), 5, "exact 5 merged shelves with zero duplicates: {:?}", loaded.iter().map(|s| &s.name).collect::<Vec<_>>());

        let games_of = |id: &str| -> Vec<String> {
            let matches: Vec<_> = loaded.iter().filter(|s| s.name == id).collect();
            assert_eq!(matches.len(), 1, "system {id} must appear once");
            matches[0].games.iter().map(|g| g.name.clone()).collect()
        };
        assert_eq!(games_of("pico-8"), ["Celeste", "Dank Tomb", "Packaged", "PicoGolf"]);
        assert_eq!(games_of("tic-80"), ["Archive", "Moon", "Star"]);
        assert_eq!(games_of("pc"), ["Doom", "Keen", "Prince"]);
        assert_eq!(games_of("pc-9800"), ["Policenauts", "Touhou"]);
        assert_eq!(games_of("megadrive"), ["Sonic", "Streets"]);

        // None of the alias folders may be misclassified as stray folders.
        assert!(super::stray_folders(&roms, &catalog).is_empty());
    }

    #[cfg(feature = "brick")]
    #[test]
    fn baseos_library_synthesizes_splore_entry_read_only_when_installed() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_SPLORE_LIB";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = std::path::PathBuf::from(dir);
            let roms = dir.join("roms");
            let pico = roms.join("pico-8");
            let es = dir.join("es_systems.cfg");

            // With pico8_64 only (no pico8.dat): empty pico-8 folder is NOT shown.
            let before = super::load(&es).unwrap();
            assert!(before.is_empty(), "without pico8.dat, empty pico-8 must not synthesize Splore: {before:?}");

            // Add non-empty pico8.dat -> pico-8 system appears with read-only Splore entry, nothing written to disk!
            std::fs::write(pico.join("pico8.dat"), b"pico8data").unwrap();
            let after = super::load(&es).unwrap();
            assert_eq!(after.len(), 1, "{after:?}");
            assert_eq!(after[0].name, "pico-8");
            assert_eq!(after[0].games.len(), 1);
            assert_eq!(after[0].games[0].name, "Splore");
            assert_eq!(after[0].games[0].path, pico.join("Splore.png"));
            assert!(!pico.join("Splore.png").exists(), "Splore synthesis must stay strictly read-only on FAT32");
            assert_eq!(crate::library_cache::missing_game("Splore", &after[0].games[0].path), None);
            assert_eq!(crate::library_cache::empty_game("Splore", &after[0].games[0].path), None);
            return;
        }
        let dir = TestDir::new("baseos-splore-lib");
        let roms = dir.join("roms");
        let pico = roms.join("pico-8");
        std::fs::create_dir_all(&pico).unwrap();
        let valid_elf = crate::pico8_splore::tests::fake_aarch64_elf();
        std::fs::write(pico.join("pico8_64"), &valid_elf).unwrap();
        let launcher = dir.join("pico8-run");
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
        let es = dir.join("es_systems.cfg");
        let cfg = include_str!("../deploy/baseos/es_systems.cfg").replace("/storage/roms", &roms.to_string_lossy());
        std::fs::write(&es, cfg).unwrap();

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["library::tests::baseos_library_synthesizes_splore_entry_read_only_when_installed", "--exact"])
            .env(CHILD, &*dir)
            .env("POCKETUI_HOST", "baseos")
            .env("BRICK_PICO8_RUN", &launcher)
            .env_remove("POCKETUI_PICO8_BIN")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }
}

#[cfg(test)]
#[path = "region_pairs_tests.rs"]
mod region_pairs_tests;
