//! Which way a game starts on Android, decided in one place for the Mobile view and the handheld view.
//!
//! A game starts in one of four ways: in pocket-ui's own player with a core that is in the APK or already downloaded
//! (`Way::Own`), in the same player once its core has been downloaded (`Way::NeedsCore`), in another emulator app the
//! player chose for the system or for this game (`Way::App`), or, for a system the own player doesn't have (PS2, GameCube
//! and Wii, 3DS, Xbox), in the first installed app that takes it (`Way::App` again) or nowhere (`Way::NoApp`).
//!
//! The Mobile view (until 0.9) asked `chosen_app`; the handheld view asks `Phone::way`, shows the same ways on its
//! "Runs on" page (`runs_on_android`, `app_runs_on_android`) and stores the choices where Mobile does: `plays_with` (system →
//! package) and `plays_with_game` (game key → package, or `OWN`) in launcher.json. The two views never disagree about
//! what starts a game because neither has a second rule.
//!
//! Everything here is plain data, so every path has a test on Linux; what the phone has (its apps, the cores on disk, the
//! download channel) is read by the host and handed in as a `Phone`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};


/// What `plays_with_game` holds for a game that keeps pocket-ui's own player while its system plays in an app.

/// The systems our own player on Android plays without a release qualification yet: the one list behind the Mobile view's
/// "Experimental" (`play_cards::experimental`) and the handheld view's system names (`play_route_cfg::es_systems`). Nintendo
/// DS left it on 12.11.2026 (three games, 180 s each, zero underruns, Continue with sound: ANDROID-BIG-SYSTEMS.md).
pub fn experimental(system: &str) -> bool {
    matches!(system, "n64" | "psp" | "saturn" | "dreamcast" | "3ds" | "gamecube" | "wii")
}

pub const OWN: &str = "own";

/// An emulator app on the phone: its package and the name the phone shows for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneApp {
    pub package: String,
    pub label: String,
}

/// A core the download channel offers: its id, its name and its size in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreOffer {
    pub core: String,
    pub name: String,
    pub size: u64,
}

/// What the phone has, as the host last read it.
#[derive(Clone, Debug, Default)]
pub struct Phone {
    /// The apps that take a system, by emulator profile (`document_library::system`'s third value), only installed ones.
    pub apps: HashMap<String, Vec<PhoneApp>>,
    /// The cores that are on the phone now (`corePath` is not empty), bundled or downloaded.
    pub cores: HashSet<String>,
    /// What the download channel offers, and whether it is open (no address: "Not available here").
    pub offers: Vec<CoreOffer>,
    pub channel_open: bool,
    /// Settings → Game Boy core: Gambatte for Game Boy and Game Boy Color.
    pub gambatte: bool,
}

/// What a game starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// pocket-ui's own player with this core, which is on the phone.
    Own { core: String },
    /// pocket-ui's own player, but its core is not on the phone yet (a download core).
    NeedsCore { core: String },
    /// Another app starts it.
    App(PhoneApp),
    /// A system the own player doesn't have, and no installed app takes it.
    NoApp { profile: String },
}

fn lock_cores() -> &'static serde_json::Value {
    static CORES: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    CORES.get_or_init(|| serde_json::from_str(include_str!("../android/cores.lock.json")).unwrap_or_default())
}

fn is_download_core(entry: &serde_json::Value) -> bool {
    entry.get("delivery").and_then(|v| v.as_str()) == Some("download")
}

/// pocket-ui's APK-bundled core for a system (android/cores.lock.json, excluding optional channel downloads).
pub fn bundled_core(system: &str) -> Option<&'static str> {
    lock_cores()
        .get("cores")?
        .as_array()?
        .iter()
        .find(|c| !is_download_core(c) && c["systems"].as_array().is_some_and(|s| s.iter().any(|s| s.as_str() == Some(system))))?
        .get("id")?
        .as_str()
}

/// pocket-ui's optional channel-downloadable core for a system (e.g. `azahar` for 3DS, `dolphin` for GameCube/Wii).
pub fn optional_core(system: &str) -> Option<&'static str> {
    lock_cores()
        .get("cores")?
        .as_array()?
        .iter()
        .find(|c| is_download_core(c) && c["systems"].as_array().is_some_and(|s| s.iter().any(|s| s.as_str() == Some(system))))?
        .get("id")?
        .as_str()
}

/// The cores of our own player a system offers by name beside its default (DS's DSperate, PlayStation's SwanStation,
/// armGBA on the Game Boys when the APK has it, mGBA on Game Boy Advance where armGBA is its default, GBA DS on Game
/// Boy Advance, and optional download cores Azahar / Dolphin): the `own:<core>` values Plays with and Runs on step through.
pub fn named_choices(system: &str) -> Vec<String> {
    let mut v = Vec::new();
    if system == "nds" {
        v.push("own:dsperate".to_string());
    }
    if system == "psx" && in_lock("swanstation") {
        v.push(SWANSTATION_CHOICE.to_string());
    }
    if armgba_default(system) {
        v.push(MGBA_CHOICE.to_string());
    }
    if crate::armgba::is_system(system) && in_lock(crate::armgba::CORE) {
        v.push(crate::armgba::OWN_CHOICE.to_string());
    }
    if system == "gba" && in_lock(GBA_DS_CORE) {
        v.push(GBA_DS_CHOICE.to_string());
    }
    if system == "3ds" && in_lock("azahar") {
        v.push(AZAHAR_CHOICE.to_string());
    }
    if matches!(system, "gamecube" | "wii") && in_lock("dolphin") {
        v.push(DOLPHIN_CHOICE.to_string());
    }
    v
}

/// SwanStation by name for PlayStation, alongside PCSX ReARMed as the default.
pub const SWANSTATION_CHOICE: &str = "own:swanstation";
/// PCSX ReARMed by name for PlayStation (a game override when the console runs on SwanStation).
pub const PCSX_REARMED_CHOICE: &str = "own:pcsx_rearmed";
/// mGBA by name for Game Boy Advance, where armGBA is its default (`armgba_default`).
pub const MGBA_CHOICE: &str = "own:mgba";
/// GBA DS (`kyannon/gba-ds`) by name for Game Boy Advance: optional dual-screen GBA core, never the default.
pub const GBA_DS_CORE: &str = crate::armgba::GBA_DS_CORE;
pub const GBA_DS_CHOICE: &str = "own:gba_ds";
/// Azahar by name for Nintendo 3DS (optional channel download core alongside standalone Azahar app).
pub const AZAHAR_CHOICE: &str = "own:azahar";
/// Dolphin by name for GameCube and Wii (optional channel download core alongside standalone Dolphin app).
pub const DOLPHIN_CHOICE: &str = "own:dolphin";

/// armGBA is our player's Game Boy Advance default ("armGBA ok"; the same picture and saves as mGBA in
/// 40 games, about half its core time, device runs of 05.12.) where the APK carries it. mGBA stays the core of a game whose
/// moment it made (`selected_own_core_at`), and a choice by name.
pub fn armgba_default(system: &str) -> bool {
    system == "gba" && in_lock(crate::armgba::CORE)
}

/// The core is pinned in android/cores.lock.json (bundled in the APK or offered as an optional download).
pub fn in_lock(core: &str) -> bool {
    lock_cores()["cores"]
        .as_array()
        .is_some_and(|cores| cores.iter().any(|c| c["id"].as_str() == Some(core)))
}

/// The core our own player starts a system with: `bundled_core`, Gambatte for the Game Boys when Settings says so, armGBA
/// for Game Boy Advance (`armgba_default`).
pub fn own_core(system: &str, gambatte: bool) -> Option<&'static str> {
    if gambatte && matches!(system, "gb" | "gbc") {
        Some("gambatte")
    } else if armgba_default(system) {
        Some(crate::armgba::CORE)
    } else {
        bundled_core(system)
    }
}

/// Named built-in choices (DS's two cores, PlayStation's two cores, armGBA and GBA DS for the Game Boys, optional Azahar / Dolphin) share the same preference map as installed apps.
pub fn own_choice(value:&str)->bool {
    value==OWN || matches!(value,"own:dsperate"|"own:melondsds"|SWANSTATION_CHOICE|PCSX_REARMED_CHOICE|MGBA_CHOICE|GBA_DS_CHOICE|AZAHAR_CHOICE|DOLPHIN_CHOICE) || value==crate::armgba::OWN_CHOICE
}

/// The own core a named choice (`own:<core>`) picks for `system`, None for any other value or console.
pub fn named_own_core(system:&str,value:&str)->Option<&'static str> {
    match (system,value) {
        ("nds","own:dsperate")=>Some("dsperate"),
        ("nds","own:melondsds")=>Some("melondsds"),
        ("psx",SWANSTATION_CHOICE)=>Some("swanstation"),
        ("psx",PCSX_REARMED_CHOICE)=>Some("pcsx_rearmed"),
        ("3ds",AZAHAR_CHOICE)=>Some("azahar"),
        ("gamecube"|"wii",DOLPHIN_CHOICE)=>Some("dolphin"),
        (s,v) if v==crate::armgba::OWN_CHOICE && crate::armgba::is_system(s)=>Some(crate::armgba::CORE),
        (s,MGBA_CHOICE) if armgba_default(s)=>Some("mgba"),
        ("gba",GBA_DS_CHOICE) if in_lock(GBA_DS_CORE)=>Some(GBA_DS_CORE),
        _=>None,
    }
}

/// For systems whose built-in core is an optional download (`azahar`, `dolphin`): installed standalone apps stay
/// the default unless the player chooses `own:<core>`. When no standalone app is installed, our player becomes the
/// default once the optional core is already downloaded or offered on an open download channel.
pub fn app_first(system: &str, phone: &Phone) -> bool {
    let Some(opt) = optional_core(system) else {
        return false;
    };
    if !phone.apps_for(system).is_empty() {
        return true;
    }
    !phone.core_reachable(opt)
}

/// The core our own player starts a game with: the game's named choice, else its console's, else `own_core`. Without
/// the game's files: the console as a whole (`selected_own_core_at` for one game).
pub fn selected_own_core(system:&str,gambatte:bool,game:Option<&str>,console:Option<&str>)->Option<&'static str> {
    selected_own_core_at(system,gambatte,game,console,None)
}

/// `selected_own_core` for one game whose moments start at `shared` (`frozen_phone::base`, mGBA's folder): where nobody
/// chose a core and armGBA is the default, a game whose Continue (else slot) mGBA made keeps mGBA
/// (`armgba::shared_folder_owns`), so the shelf's Continue is the moment the start loads.
pub fn selected_own_core_at(system:&str,gambatte:bool,game:Option<&str>,console:Option<&str>,shared:Option<&std::path::Path>)->Option<&'static str> {
    own_core_here(system,gambatte,game,console,shared,true)
}

/// `selected_own_core_at` on a phone that may lack armGBA (`armgba_here`: its library is there): the default never names
/// a core the phone hasn't, it stays mGBA as before (never a download). A choice by name stays the choice.
pub fn own_core_here(system:&str,gambatte:bool,game:Option<&str>,console:Option<&str>,shared:Option<&std::path::Path>,armgba_here:bool)->Option<&'static str> {
    let chosen=game.filter(|c|own_choice(c)).or(console);
    if let Some(core)=chosen.and_then(|c|named_own_core(system,c)) {
        return Some(core);
    }
    let usual=own_core(system,gambatte);
    if usual==Some(crate::armgba::CORE) && armgba_default(system)
        && (!armgba_here || shared.is_some_and(crate::armgba::shared_folder_owns)) {
        return bundled_core(system);
    }
    usual
}

/// The emulator profile of a system, as `installedApps` asks for it ("psp", "dolphin", "n64", "retroarch:gearsystem").
/// `system` is the library's id (the Mobile view's) or ROCKNIX's name.
pub fn profile_of(system: &str) -> Option<&'static str> {
    crate::document_library::system(system).map(|s| s.2)
}

/// The Mobile view's id of a system, from ROCKNIX's name: the key `plays_with` is stored under.
pub fn system_key(system: &str) -> &'static str {
    crate::document_library::system(system).map_or("", |s| s.0)
}

/// The key a system's choice is kept under in `plays_with`: `system_key`. One Dolphin
/// profile plays GameCube and Wii, but our player's Dolphin is proven per system: a GameCube choice of it must never
/// start Wii games untested (`system_choice`).
pub fn choice_key(system: &str) -> &'static str {
    system_key(system)
}

/// A system's choice in `plays_with`. Wii without a choice of its own follows GameCube's choice of an app (one Dolphin
/// app plays both, and that was the shared choice before 0.11), never GameCube's choice of our own player.
pub fn system_choice<'a>(plays_with: &'a BTreeMap<String, String>, system: &str) -> Option<&'a str> {
    let own = plays_with.get(choice_key(system)).map(String::as_str);
    if own.is_some() || choice_key(system) != "wii" {
        return own;
    }
    plays_with.get("gamecube").map(String::as_str).filter(|v| !own_choice(v))
}

/// The profiles of the given systems that have a way besides our player, comma separated: the question for
/// `installedApps`.
pub fn profiles_asked<'a>(systems: impl IntoIterator<Item = &'a str>) -> String {
    let mut profiles: Vec<&str> = systems.into_iter().filter_map(profile_of).collect();
    profiles.sort_unstable();
    profiles.dedup();
    profiles.join(",")
}

/// The app a game starts in when one is chosen and still on the phone, else None (the own player, or, without an own
/// player, the caller's first app). The game's own choice first, then its system's. `own`: the system has a player of
/// ours, so `OWN` means something.
///
/// An app that is gone from the phone is no choice: the system's way applies, and the choice holds again when the app
/// comes back (it is never removed from the file).
pub fn chosen_app<'a>(own: bool, game: Option<&str>, system: Option<&str>, apps: &'a [PhoneApp]) -> Option<&'a PhoneApp> {
    if let Some(chosen) = game {
        if own_choice(chosen) {
            if own {
                return None;
            }
        } else if let Some(app) = apps.iter().find(|a| a.package == chosen) {
            return Some(app);
        }
    }
    let chosen = system?;
    apps.iter().find(|a| a.package == chosen)
}

impl Phone {
    /// The apps on the phone that take this system.
    pub fn apps_for(&self, system: &str) -> &[PhoneApp] {
        profile_of(system).and_then(|p| self.apps.get(p)).map_or(&[], Vec::as_slice)
    }

    pub fn offer(&self, core: &str) -> Option<&CoreOffer> {
        self.offers.iter().find(|o| o.core == core)
    }

    /// Our player can have this core here: it is on the phone (bundled, downloaded before, a test build's) or the open
    /// download channel offers it. An optional core that is neither is no way to offer (`unreachable_choice`).
    pub fn core_reachable(&self, core: &str) -> bool {
        self.cores.contains(core) || (self.channel_open && self.offer(core).is_some())
    }

    /// A start that waits for a core this version can't get (`Way::NeedsCore` of a core nobody offers): a saved
    /// `own:azahar` / `own:dolphin` from a build that had it. The caller explains the way back under Runs on.
    pub fn unreachable_choice(&self, way: &Way) -> bool {
        matches!(way, Way::NeedsCore { core } if !self.core_reachable(core))
    }

    /// What a game of `system` starts in, given its own choice and its system's (`plays_with_game`, `plays_with`).
    pub fn way(&self, system: &str, game: Option<&str>, system_choice: Option<&str>) -> Way {
        self.way_at(system, game, system_choice, None)
    }

    /// `way` for one game whose moments start at `shared` (`selected_own_core_at`: a game mGBA made a moment for keeps it
    /// where armGBA is the default).
    pub fn way_at(&self, system: &str, game: Option<&str>, system_choice: Option<&str>, shared: Option<&std::path::Path>) -> Way {
        let apps = self.apps_for(system);
        let own = own_core_here(system, self.gambatte, game, system_choice, shared, self.cores.contains(crate::armgba::CORE));
        let opt = optional_core(system);
        let valid_own = |v: &str| v == OWN || named_own_core(system, v).is_some();
        let explicit_own = game.is_some_and(valid_own)
            || (game.is_none_or(|g| !apps.iter().any(|a| a.package == g)) && system_choice.is_some_and(valid_own));
        let has_own = own.is_some() || opt.is_some();
        if let Some(app) = chosen_app(has_own, game, system_choice, apps) {
            return Way::App(app.clone());
        }
        let resolved_own = own.or_else(|| opt.filter(|_| explicit_own || !app_first(system, self)));
        match resolved_own {
            Some(core) if self.cores.contains(core) => Way::Own { core: core.to_string() },
            Some(core) => Way::NeedsCore { core: core.to_string() },
            None => match apps.first() {
                Some(app) => Way::App(app.clone()),
                None => Way::NoApp { profile: profile_of(system).unwrap_or_default().to_string() },
            },
        }
    }

    /// The console's usual core of our player on this phone (`own_core`), mGBA where armGBA is the default but the phone
    /// lacks it (an APK without it): the default never asks for a download of a core the APK should carry.
    pub fn own_core(&self, system: &str) -> Option<&'static str> {
        self.default_core_at(system, None)
    }

    /// `own_core` for one game whose moments start at `shared` (`own_core_here` with no choice): what its Runs on page
    /// calls the default, the core a start without a choice takes.
    pub fn default_core_at(&self, system: &str, shared: Option<&std::path::Path>) -> Option<&'static str> {
        own_core_here(system, self.gambatte, None, None, shared, self.cores.contains(crate::armgba::CORE))
    }

    /// The phone as a test or a snapshot describes it: `{"apps": {"psp": [{"p": "org.ppsspp.ppsspp", "l": "PPSSPP"}]},
    /// "cores": ["mgba"], "offers": [{"core": "ppsspp", "name": "PSP", "size": 18600000}], "channel_open": true}`.
    pub fn from_json(json: &str) -> Phone {
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let mut phone = Phone { channel_open: v["channel_open"].as_bool().unwrap_or(false), gambatte: v["gambatte"].as_bool().unwrap_or(false), ..Phone::default() };
        phone.set_installed_apps(&v["apps"].to_string());
        phone.cores = v["cores"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
        phone.offers = v["offers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| Some(CoreOffer { core: o["core"].as_str()?.to_string(), name: o["name"].as_str().unwrap_or_default().to_string(), size: o["size"].as_u64().unwrap_or(0) }))
            .collect();
        phone
    }

    /// `installedApps`'s answer: `{"psp": [{"p": package, "l": name}]}` (a profile with no app is left out).
    pub fn set_installed_apps(&mut self, json: &str) {
        let read: HashMap<String, Vec<serde_json::Value>> = serde_json::from_str(json).unwrap_or_default();
        self.apps = read
            .into_iter()
            .map(|(profile, apps)| {
                let apps = apps
                    .iter()
                    .filter_map(|a| Some(PhoneApp { package: a["p"].as_str()?.to_string(), label: short(a["l"].as_str().unwrap_or_default(), a["p"].as_str()?) }))
                    .collect();
                (profile, apps)
            })
            .collect();
    }
}

/// Friendly label for known Android emulator packages when Android provides no app label (or the raw package name).
pub fn known_package_label(package: &str) -> Option<&'static str> {
    Some(match package {
        "me.magnum.melondualds" | "me.magnum.melondualds.nightly" | "me.magnum.melondualds.playstore" => "WatermelonDS",
        "io.github.gopher64.gopher64" => "Gopher64",
        "com.joeysretro.joey64" => "Joey64",
        "org.mupen64plusae.v3.fzurita.pro" => "M64Plus FZ Pro",
        "org.mupen64plusae.v3.fzurita" | "org.mupen64plusae.v3.alpha" => "M64Plus FZ",
        "com.retroarch" | "com.retroarch.aarch64" | "com.retroarch.ra32" => "RetroArch",
        _ => return None,
    })
}

/// The name of an app in a row: the phone's label without a "(...)" tail, in words that fit beside a system's name on a
/// narrow screen (the friendly name or package when the phone gave none).
pub fn short(label: &str, package: &str) -> String {
    let label = label.split('(').next().unwrap_or_default().trim();
    let mut out = String::new();
    for word in label.split_whitespace() {
        if !out.is_empty() && out.chars().count() + 1 + word.chars().count() > 16 {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() || out == package {
        known_package_label(package).unwrap_or(package).into()
    } else {
        out
    }
}

/// The emulator profiles of every system the library knows: the question for `installedApps`.
pub fn all_profiles() -> String {
    profiles_asked(crate::document_library::SYSTEM_IDS)
}

/// A game's key as the Mobile view has it (`Game::key`, the storage provider's `authority:id`), made from the file's real
/// path, so a choice made for a game in one view holds in the other. A path outside `/storage` (a test's folder) is used
/// as it is.
pub fn game_key(path: &std::path::Path) -> Option<String> {
    let path = path.to_str()?;
    let id = if let Some(rest) = path.strip_prefix("/storage/emulated/0/") {
        format!("primary:{rest}")
    } else if let Some((volume, inner)) = path.strip_prefix("/storage/").and_then(|r| r.split_once('/')) {
        format!("{volume}:{inner}")
    } else {
        path.to_string()
    };
    Some(format!("com.android.externalstorage.documents:{id}"))
}

// ---- what the host knows now ----------------------------------------------------------------------------------------

static PHONE: RwLock<Option<Arc<Phone>>> = RwLock::new(None);

/// The host read the phone (at start, after a scan, back in front, after a download).
pub fn set_phone(phone: Phone) {
    *PHONE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(phone));
}

/// What the host last read; None where there is no phone (every Linux handheld).
pub fn phone() -> Option<Arc<Phone>> {
    PHONE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

static PREFS: RwLock<Option<Arc<Prefs>>> = RwLock::new(None);

/// The choices as launcher.json held them when the host last read it (at start, after a save).
pub fn prefs() -> Arc<Prefs> {
    PREFS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

pub fn set_prefs(prefs: Prefs) {
    *PREFS.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(prefs));
}

// ---- the choices in launcher.json -------------------------------------------------------------------------------------

/// `plays_with` and `plays_with_game` of launcher.json, the two keys both views read and write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefs {
    pub plays_with: BTreeMap<String, String>,
    pub plays_with_game: BTreeMap<String, String>,
}

fn string_map(v: &serde_json::Value) -> BTreeMap<String, String> {
    v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

/// The choices of a launcher.json text; a missing, broken or oddly shaped value means no choice (the rest of the file is
/// the Mobile view's and stays as it is).
pub fn prefs_from_json(json: &str) -> Prefs {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    Prefs { plays_with: string_map(&v["plays_with"]), plays_with_game: string_map(&v["plays_with_game"]) }
}

/// `settings.gameboy_gambatte` of the same file.
pub fn gambatte_from_json(json: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json).ok().and_then(|v| v["gameboy_gambatte"].as_bool()).unwrap_or(false)
}

/// The launcher.json text with these choices and everything else as it was. An empty map leaves no key behind.
pub fn json_with_prefs(old: &str, prefs: &Prefs) -> String {
    let mut v: serde_json::Value = serde_json::from_str(old).ok().filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    for (key, map) in [("plays_with", &prefs.plays_with), ("plays_with_game", &prefs.plays_with_game)] {
        if map.is_empty() {
            v.as_object_mut().map(|o| o.remove(key));
        } else {
            v[key] = serde_json::json!(map);
        }
    }
    v.to_string()
}

#[cfg(test)]
mod tests {
    /// 01.12.2026: armGBA is a core of the Game Boys on Android too; a game's own choice wins over its console's,
    /// and an app chosen for the game still wins over armGBA for the console. 05.12.2026 ("armGBA ok"): it is the
    /// Game Boy Advance default, mGBA a choice by name; Game Boy and Game Boy Color keep their usual core.
    #[test]
    fn armgba_is_the_gba_default_and_a_named_choice_of_the_game_boys() {
        use super::*;
        assert!(in_lock("armgba"), "the APK carries armGBA (android/cores.lock.json)");
        for system in ["gba", "gb", "gbc"] {
            let usual = own_core(system, false).unwrap();
            let gba = system == "gba";
            assert_eq!(usual == "armgba", gba, "{system}: armGBA is the default for Game Boy Advance only");
            assert_eq!(bundled_core(system), Some("mgba"), "{system}: mGBA stays the APK's core of the console");
            assert_eq!(named_choices(system), if gba { vec!["own:mgba", "own:armgba", "own:gba_ds"] } else { vec!["own:armgba"] }, "{system}");
            let phone = Phone { cores: ["mgba".to_string(), "armgba".into(), "gambatte".into()].into(), ..Default::default() };
            assert_eq!(phone.way(system, None, None), Way::Own { core: usual.into() }, "{system}");
            assert_eq!(phone.way(system, None, Some("own:armgba")), Way::Own { core: "armgba".into() }, "{system}");
            assert_eq!(phone.way(system, Some("own:armgba"), None), Way::Own { core: "armgba".into() }, "{system}");
            assert_eq!(phone.way(system, Some(OWN), Some("own:armgba")), Way::Own { core: usual.into() }, "{system}: the game keeps the usual core");
            let apps = vec![PhoneApp { package: "test.gb.app".into(), label: "Installed app".into() }];
            assert!(chosen_app(true, Some("own:armgba"), Some("test.gb.app"), &apps).is_none(), "{system}");
        }
        // mGBA by name on Game Boy Advance, for the console or one game; not a named choice where it is the default.
        let phone = Phone { cores: ["mgba".to_string(), "armgba".into()].into(), ..Default::default() };
        assert_eq!(phone.way("gba", None, Some("own:mgba")), Way::Own { core: "mgba".into() });
        assert_eq!(phone.way("gba", Some("own:mgba"), Some("own:armgba")), Way::Own { core: "mgba".into() });
        assert_eq!(named_own_core("gb", "own:mgba"), None);
        // A phone without armGBA (an APK without it): mGBA as before, never a download of armGBA.
        let old = Phone { cores: ["mgba".to_string()].into(), ..Default::default() };
        assert_eq!(old.way("gba", None, None), Way::Own { core: "mgba".into() });
        assert_eq!(old.own_core("gba"), Some("mgba"));
        assert_eq!(old.way("gba", None, Some("own:armgba")), Way::NeedsCore { core: "armgba".into() }, "a choice by name stays the choice");
        // With Settings → Game Boy core on Gambatte, armGBA is still the choice where it is chosen.
        let phone = Phone { cores: ["gambatte".into(), "armgba".into()].into(), gambatte: true, ..Default::default() };
        assert_eq!(phone.way("gb", None, None), Way::Own { core: "gambatte".into() });
        assert_eq!(phone.way("gb", None, Some("own:armgba")), Way::Own { core: "armgba".into() });
        // Other consoles never take it, nor DS's choices the Game Boys'.
        for system in ["nds", "snes", "psp"] {
            assert_eq!(named_own_core(system, "own:armgba"), None, "{system}");
            assert!(!named_choices(system).contains(&"own:armgba".to_string()), "{system}");
        }
        assert_eq!(named_own_core("gba", "own:dsperate"), None);
    }

    #[test]
    fn gba_ds_is_an_optional_gba_choice_and_never_replaces_the_default() {
        use super::*;
        assert!(in_lock(GBA_DS_CORE), "the APK carries GBA DS (android/cores.lock.json)");
        assert_eq!(bundled_core("gba"), Some("mgba"), "mGBA stays the APK's base GBA core");
        assert_eq!(own_core("gba", false), Some("armgba"), "GBA default stays unchanged");
        assert!(named_choices("gba").contains(&GBA_DS_CHOICE.to_string()));
        assert!(own_choice(GBA_DS_CHOICE));
        assert_eq!(named_own_core("gba", GBA_DS_CHOICE), Some(GBA_DS_CORE));
        let phone = Phone { cores: ["mgba".to_string(), "armgba".into(), GBA_DS_CORE.into()].into(), ..Default::default() };
        assert_eq!(phone.way("gba", None, None), Way::Own { core: "armgba".into() });
        assert_eq!(phone.way("gba", None, Some(GBA_DS_CHOICE)), Way::Own { core: GBA_DS_CORE.into() });
        assert_eq!(phone.way("gba", Some(GBA_DS_CHOICE), None), Way::Own { core: GBA_DS_CORE.into() });
        assert_eq!(phone.way("gba", Some("own:mgba"), Some(GBA_DS_CHOICE)), Way::Own { core: "mgba".into() });
        assert_eq!(phone.way("gba", Some(OWN), Some(GBA_DS_CHOICE)), Way::Own { core: "armgba".into() });
        let apps = vec![PhoneApp { package: "test.gba.app".into(), label: "Installed app".into() }];
        assert!(chosen_app(true, Some(GBA_DS_CHOICE), Some("test.gba.app"), &apps).is_none());
        let without = Phone { cores: ["mgba".to_string(), "armgba".into()].into(), ..Default::default() };
        assert_eq!(without.way("gba", None, Some(GBA_DS_CHOICE)), Way::NeedsCore { core: GBA_DS_CORE.into() });
        for system in ["gb", "gbc", "nds", "snes", "psp"] {
            assert_eq!(named_own_core(system, GBA_DS_CHOICE), None, "{system}");
            assert!(!named_choices(system).contains(&GBA_DS_CHOICE.to_string()), "{system}");
        }
    }

    /// 05.12.2026: with armGBA the default, a game whose Continue (else slot) mGBA made keeps mGBA, so the shelf's
    /// Continue is the moment the start loads; a choice by name wins over that, and a new game starts on armGBA.
    #[test]
    fn a_game_with_an_mgba_moment_keeps_mgba_where_armgba_is_the_default() {
        use super::*;
        let d = crate::testutil::TestDir::new("play-route-owner");
        let shared = d.join("states/00c0ffee12345678/Emerald");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        let phone = Phone { cores: ["mgba".to_string(), "armgba".into()].into(), ..Default::default() };
        assert_eq!(phone.way_at("gba", None, None, Some(&shared)), Way::Own { core: "armgba".into() }, "nothing saved");
        crate::state_file::lay_out(&crate::slots::auto_path(&shared), b"an mGBA moment").unwrap();
        assert_eq!(phone.way_at("gba", None, None, Some(&shared)), Way::Own { core: "mgba".into() }, "mGBA's Continue");
        assert_eq!(selected_own_core_at("gba", false, None, None, Some(&shared)), Some("mgba"));
        assert_eq!(phone.way_at("gba", Some(OWN), None, Some(&shared)), Way::Own { core: "mgba".into() }, "our player, no core named");
        assert_eq!(phone.way_at("gba", None, Some("own:armgba"), Some(&shared)), Way::Own { core: "armgba".into() }, "a choice by name wins");
        assert_eq!(phone.way("gba", None, None), Way::Own { core: "armgba".into() }, "the console as a whole: armGBA");
        // armGBA's own newer Continue: armGBA again.
        let own = crate::armgba::state_base(&shared, crate::armgba::CORE);
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        crate::state_file::lay_out(&crate::slots::auto_path(&own), b"an armGBA moment").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(crate::slots::auto_path(&own)).unwrap().set_modified(later).unwrap();
        assert_eq!(phone.way_at("gba", None, None, Some(&shared)), Way::Own { core: "armgba".into() });
        // Game Boy is no part of it: mGBA's moments there change nothing.
        assert_eq!(selected_own_core_at("gb", false, None, None, Some(&shared)), Some("mgba"));
    }

    #[test]
    fn watermelonds_is_recognised_for_nds_with_friendly_label_and_keeps_built_in_core_as_default() {
        use super::*;
        assert_eq!(profile_of("nds"), Some("nds"));
        assert!(all_profiles().split(',').any(|p| p == "nds"));
        for pkg in ["me.magnum.melondualds", "me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore"] {
            assert_eq!(short("", pkg), "WatermelonDS", "{pkg}: empty label falls back to friendly name");
            assert_eq!(short(pkg, pkg), "WatermelonDS", "{pkg}: raw package label falls back to friendly name");
            assert_eq!(short("WatermelonDS (Nightly)", pkg), "WatermelonDS", "{pkg}");
            assert_eq!(crate::consoles::emulator_name(pkg), "WatermelonDS", "{pkg}");
            assert_eq!(crate::emu_choice::emulator_label(pkg), "WatermelonDS", "{pkg}");
            let mut phone = Phone::from_json(&format!(
                r#"{{"apps": {{"nds": [{{"p": "{pkg}", "l": "WatermelonDS"}}]}}, "cores": ["melondsds", "dsperate"]}}"#
            ));
            assert_eq!(phone.apps_for("nds"), &[PhoneApp { package: pkg.into(), label: "WatermelonDS".into() }]);
            // Built-in melonDS DS stays default; DSperate stays selectable; WatermelonDS wins when chosen.
            assert_eq!(phone.way("nds", None, None), Way::Own { core: "melondsds".into() }, "{pkg}");
            assert_eq!(phone.way("nds", None, Some("own:dsperate")), Way::Own { core: "dsperate".into() }, "{pkg}");
            assert_eq!(phone.way("nds", None, Some(pkg)), Way::App(PhoneApp { package: pkg.into(), label: "WatermelonDS".into() }), "{pkg}");
            assert_eq!(phone.way("nds", Some(pkg), None), Way::App(PhoneApp { package: pkg.into(), label: "WatermelonDS".into() }), "{pkg}");
            assert_eq!(phone.way("nds", Some(OWN), Some(pkg)), Way::Own { core: "melondsds".into() }, "{pkg}");
            assert_eq!(phone.way("nds", Some("own:dsperate"), Some(pkg)), Way::Own { core: "dsperate".into() }, "{pkg}");
            // Even when Android gives an empty label in JSON, set_installed_apps produces "WatermelonDS".
            phone.set_installed_apps(&format!(r#"{{"nds": [{{"p": "{pkg}", "l": ""}}]}}"#));
            assert_eq!(phone.apps_for("nds")[0].label, "WatermelonDS", "{pkg}");
        }
    }

    #[test]
    fn n64_external_launchers_are_recognised_with_friendly_labels_and_keep_built_in_core_as_default() {
        use super::*;
        assert_eq!(profile_of("n64"), Some("n64"));
        assert!(all_profiles().split(',').any(|p| p == "n64"));
        assert!(!all_profiles().split(',').any(|p| p == "retroarch:mupen64plus_next"));
        let launchers = [
            ("io.github.gopher64.gopher64", "Gopher64", "Gopher64 (Android)"),
            ("com.joeysretro.joey64", "Joey64", "Joey64 (Android)"),
            ("org.mupen64plusae.v3.fzurita.pro", "M64Plus FZ Pro", "M64Plus FZ Pro Emulator"),
            ("org.mupen64plusae.v3.fzurita", "M64Plus FZ", "M64Plus FZ Emulator"),
            ("org.mupen64plusae.v3.alpha", "M64Plus FZ", "M64Plus FZ (Alpha)"),
            ("com.retroarch.aarch64", "RetroArch", "RetroArch (AArch64)"),
        ];
        for (pkg, expected, noisy_label) in launchers {
            assert_eq!(short("", pkg), expected, "{pkg}: empty label falls back to friendly name");
            assert_eq!(short(pkg, pkg), expected, "{pkg}: raw package label falls back to friendly name");
            assert_eq!(short(noisy_label, pkg), expected, "{pkg}: noisy label trims cleanly");
            assert_eq!(crate::consoles::emulator_name(pkg), expected, "{pkg}");
            assert_eq!(crate::emu_choice::emulator_label(pkg), expected, "{pkg}");
            let mut phone = Phone::from_json(&format!(
                r#"{{"apps": {{"n64": [{{"p": "{pkg}", "l": "{expected}"}}]}}, "cores": ["mupen64plus_next"]}}"#
            ));
            assert_eq!(phone.apps_for("n64"), &[PhoneApp { package: pkg.into(), label: expected.into() }]);
            // Built-in Mupen64Plus-Next stays default; chosen N64 launcher wins per console or game; OWN restores built-in.
            assert_eq!(phone.way("n64", None, None), Way::Own { core: "mupen64plus_next".into() }, "{pkg}");
            assert_eq!(phone.way("n64", None, Some(pkg)), Way::App(PhoneApp { package: pkg.into(), label: expected.into() }), "{pkg}");
            assert_eq!(phone.way("n64", Some(pkg), None), Way::App(PhoneApp { package: pkg.into(), label: expected.into() }), "{pkg}");
            assert_eq!(phone.way("n64", Some(OWN), Some(pkg)), Way::Own { core: "mupen64plus_next".into() }, "{pkg}");
            // Even when Android gives an empty label in JSON, set_installed_apps resolves the friendly name.
            phone.set_installed_apps(&format!(r#"{{"n64": [{{"p": "{pkg}", "l": ""}}]}}"#));
            assert_eq!(phone.apps_for("n64")[0].label, expected, "{pkg}");
        }
    }

    #[test]
    fn swanstation_is_an_optional_psx_core_beside_pcsx_rearmed_default() {
        use super::*;
        assert!(in_lock("swanstation"), "android/cores.lock.json pins SwanStation");
        assert_eq!(bundled_core("psx"), Some("pcsx_rearmed"), "PCSX ReARMed remains the default PS1 core");
        assert_eq!(own_core("psx", false), Some("pcsx_rearmed"));
        assert_eq!(named_choices("psx"), vec![SWANSTATION_CHOICE]);
        assert!(own_choice(SWANSTATION_CHOICE) && own_choice(PCSX_REARMED_CHOICE));
        assert_eq!(named_own_core("psx", SWANSTATION_CHOICE), Some("swanstation"));
        assert_eq!(named_own_core("psx", PCSX_REARMED_CHOICE), Some("pcsx_rearmed"));
        for other in ["gba", "nds", "psp", "n64"] {
            assert_eq!(named_own_core(other, SWANSTATION_CHOICE), None, "{other}");
            assert_eq!(named_own_core(other, PCSX_REARMED_CHOICE), None, "{other}");
            assert!(!named_choices(other).contains(&SWANSTATION_CHOICE.to_string()), "{other}");
        }
        let phone = Phone {
            cores: ["pcsx_rearmed".into(), "swanstation".into()].into(),
            apps: [("psx".into(), vec![PhoneApp { package: "com.github.stenzek.duckstation".into(), label: "DuckStation".into() }])].into(),
            ..Default::default()
        };
        assert_eq!(phone.way("psx", None, None), Way::Own { core: "pcsx_rearmed".into() });
        assert_eq!(phone.way("psx", None, Some(SWANSTATION_CHOICE)), Way::Own { core: "swanstation".into() });
        assert_eq!(phone.way("psx", Some(SWANSTATION_CHOICE), None), Way::Own { core: "swanstation".into() });
        assert_eq!(phone.way("psx", Some(PCSX_REARMED_CHOICE), Some(SWANSTATION_CHOICE)), Way::Own { core: "pcsx_rearmed".into() });
        assert_eq!(phone.way("psx", Some(OWN), Some(SWANSTATION_CHOICE)), Way::Own { core: "pcsx_rearmed".into() });
        assert_eq!(phone.way("psx", Some(SWANSTATION_CHOICE), Some("com.github.stenzek.duckstation")), Way::Own { core: "swanstation".into() });
        // A phone without SwanStation keeps PCSX ReARMed as default and asks for SwanStation only when chosen by name.
        let lean = Phone { cores: ["pcsx_rearmed".into()].into(), ..Default::default() };
        assert_eq!(lean.way("psx", None, None), Way::Own { core: "pcsx_rearmed".into() });
        assert_eq!(lean.way("psx", None, Some(SWANSTATION_CHOICE)), Way::NeedsCore { core: "swanstation".into() });
        // PICO-8 and DOS cores are also pinned in the Android lock.
        assert_eq!(bundled_core("pico-8"), Some("fake08"));
        assert_eq!(bundled_core("pc"), Some("dosbox_pure"));
    }

    #[test]
    fn ds_choices_are_shared_by_both_android_views_and_keep_melonds_as_default() {
        use super::*;
        let phone=Phone {cores:["dsperate".into(),"melondsds".into()].into(),..Default::default()};
        assert_eq!(phone.way("nds",None,None),Way::Own {core:"melondsds".into()});
        assert_eq!(phone.way("nds",None,Some("own:dsperate")),Way::Own {core:"dsperate".into()});
        assert_eq!(phone.way("nds",Some("own:melondsds"),Some("own:dsperate")),Way::Own {core:"melondsds".into()});
        assert_eq!(phone.way("nds",Some(OWN),Some("own:dsperate")),Way::Own {core:"melondsds".into()});
        let apps=vec![PhoneApp {package:"test.ds.app".into(),label:"Installed DS app".into()}];
        assert!(chosen_app(true,Some("own:dsperate"),Some("test.ds.app"),&apps).is_none());
    }

    #[test]
    fn optional_azahar_and_dolphin_cores_preserve_standalone_apps_and_support_own_choices() {
        use super::*;
        assert!(in_lock("azahar") && in_lock("dolphin"));
        assert_eq!(optional_core("3ds"), Some("azahar"));
        assert_eq!(optional_core("gamecube"), Some("dolphin"));
        assert_eq!(optional_core("wii"), Some("dolphin"));
        assert_eq!(bundled_core("3ds"), None);
        assert_eq!(bundled_core("gamecube"), None);
        assert_eq!(bundled_core("wii"), None);
        assert_eq!(named_choices("3ds"), vec![AZAHAR_CHOICE]);
        assert_eq!(named_choices("gamecube"), vec![DOLPHIN_CHOICE]);
        assert_eq!(named_choices("wii"), vec![DOLPHIN_CHOICE]);
        assert!(own_choice(AZAHAR_CHOICE) && own_choice(DOLPHIN_CHOICE));
        assert_eq!(named_own_core("3ds", AZAHAR_CHOICE), Some("azahar"));
        assert_eq!(named_own_core("gamecube", DOLPHIN_CHOICE), Some("dolphin"));
        assert_eq!(named_own_core("wii", DOLPHIN_CHOICE), Some("dolphin"));
        assert_eq!(named_own_core("3ds", DOLPHIN_CHOICE), None);
        assert_eq!(named_own_core("gamecube", AZAHAR_CHOICE), None);

        // Standalone apps installed, optional cores NOT downloaded: standalone apps stay default,
        // while explicit own:azahar / own:dolphin requests a core download (NeedsCore).
        let phone = Phone::from_json(
            r#"{"apps": {
                    "3ds": [{"p": "org.azahar_emu.azahar", "l": "Azahar"}],
                    "dolphin": [{"p": "org.dolphinemu.dolphinemu", "l": "Dolphin Emulator"}]
                },
                "cores": ["mgba"],
                "offers": [
                    {"core": "azahar", "name": "Nintendo 3DS", "size": 12000000},
                    {"core": "dolphin", "name": "GameCube / Wii", "size": 10000000}
                ],
                "channel_open": true}"#,
        );
        assert!(app_first("3ds", &phone) && app_first("gamecube", &phone) && app_first("wii", &phone));
        assert_eq!(phone.way("3ds", None, None), Way::App(app("org.azahar_emu.azahar", "Azahar")));
        assert_eq!(phone.way("gamecube", None, None), Way::App(app("org.dolphinemu.dolphinemu", "Dolphin Emulator")));
        assert_eq!(phone.way("wii", None, None), Way::App(app("org.dolphinemu.dolphinemu", "Dolphin Emulator")));
        assert_eq!(phone.way("3ds", None, Some(AZAHAR_CHOICE)), Way::NeedsCore { core: "azahar".into() });
        assert_eq!(phone.way("gamecube", None, Some(DOLPHIN_CHOICE)), Way::NeedsCore { core: "dolphin".into() });
        assert_eq!(phone.way("wii", Some(DOLPHIN_CHOICE), None), Way::NeedsCore { core: "dolphin".into() });

        // Once downloaded, explicit own:azahar / own:dolphin launches in our player, while standalone apps stay selectable per console or per game.
        let mut downloaded = phone.clone();
        downloaded.cores.insert("azahar".into());
        downloaded.cores.insert("dolphin".into());
        assert_eq!(downloaded.way("3ds", None, Some(AZAHAR_CHOICE)), Way::Own { core: "azahar".into() });
        assert_eq!(downloaded.way("3ds", Some("org.azahar_emu.azahar"), Some(AZAHAR_CHOICE)), Way::App(app("org.azahar_emu.azahar", "Azahar")));
        assert_eq!(downloaded.way("gamecube", None, Some(DOLPHIN_CHOICE)), Way::Own { core: "dolphin".into() });
        assert_eq!(downloaded.way("wii", None, Some(DOLPHIN_CHOICE)), Way::Own { core: "dolphin".into() });
        assert_eq!(downloaded.way("wii", Some("org.dolphinemu.dolphinemu"), Some(DOLPHIN_CHOICE)), Way::App(app("org.dolphinemu.dolphinemu", "Dolphin Emulator")));
        // Per-game own override beats standalone console choice.
        assert_eq!(downloaded.way("3ds", Some(AZAHAR_CHOICE), Some("org.azahar_emu.azahar")), Way::Own { core: "azahar".into() });
        assert_eq!(downloaded.way("gamecube", Some(DOLPHIN_CHOICE), Some("org.dolphinemu.dolphinemu")), Way::Own { core: "dolphin".into() });

        // Without standalone apps installed: downloaded optional core plays directly; open channel offers download; closed channel reports NoApp.
        let no_apps_downloaded = Phone { cores: ["azahar".into(), "dolphin".into()].into(), ..Default::default() };
        assert!(!app_first("3ds", &no_apps_downloaded) && !app_first("gamecube", &no_apps_downloaded));
        assert_eq!(no_apps_downloaded.way("3ds", None, None), Way::Own { core: "azahar".into() });
        assert_eq!(no_apps_downloaded.way("gamecube", None, None), Way::Own { core: "dolphin".into() });
        assert_eq!(no_apps_downloaded.way("wii", None, None), Way::Own { core: "dolphin".into() });

        let no_apps_open = Phone::from_json(
            r#"{"apps": {}, "cores": ["mgba"],
                "offers": [{"core": "azahar", "name": "Nintendo 3DS", "size": 12000000}, {"core": "dolphin", "name": "GameCube / Wii", "size": 10000000}],
                "channel_open": true}"#,
        );
        assert_eq!(no_apps_open.way("3ds", None, None), Way::NeedsCore { core: "azahar".into() });
        assert_eq!(no_apps_open.way("gamecube", None, None), Way::NeedsCore { core: "dolphin".into() });

        // 0.11: no download address. A saved own choice waits for a core nobody offers: that is said, not a download.
        let closed = Phone::from_json(r#"{"apps": {"3ds": [{"p": "org.azahar_emu.azahar", "l": "Azahar"}]}, "cores": ["mgba"], "offers": [], "channel_open": false}"#);
        assert!(!closed.core_reachable("azahar") && closed.core_reachable("mgba"));
        let saved = closed.way("3ds", None, Some(AZAHAR_CHOICE));
        assert_eq!(saved, Way::NeedsCore { core: "azahar".into() });
        assert!(closed.unreachable_choice(&saved));
        assert!(!no_apps_open.unreachable_choice(&no_apps_open.way("3ds", None, None)), "an offered core is a real download");
        assert_eq!(closed.way("3ds", None, None), Way::App(app("org.azahar_emu.azahar", "Azahar")));
        // An open channel without this core in its catalog is no offer either.
        let open_without = Phone { channel_open: true, ..Phone::default() };
        assert!(!open_without.core_reachable("dolphin") && app_first("wii", &open_without));

        let bare = Phone::default();
        assert_eq!(bare.way("3ds", None, None), Way::NoApp { profile: "3ds".into() });
        assert_eq!(bare.way("gamecube", None, None), Way::NoApp { profile: "dolphin".into() });
        assert_eq!(bare.way("wii", None, None), Way::NoApp { profile: "dolphin".into() });
    }
    use super::*;

    fn app(package: &str, label: &str) -> PhoneApp {
        PhoneApp { package: package.into(), label: label.into() }
    }

    /// A phone like an Odin: the APK's cores, PSP not downloaded, PPSSPP and Dolphin installed.
    fn odin() -> Phone {
        Phone::from_json(
            r#"{"apps": {"psp": [{"p": "org.ppsspp.ppsspp", "l": "PPSSPP"}], "dolphin": [{"p": "org.dolphinemu.dolphinemu", "l": "Dolphin Emulator"}],
                "ps2": [{"p": "com.armsx2", "l": "ARMSX2"}, {"p": "xyz.aethersx2.android", "l": "AetherSX2"}]},
                "cores": ["mgba", "bsnes", "nestopia", "pcsx_rearmed"], "offers": [{"core": "ppsspp", "name": "PSP", "size": 18600000}],
                "channel_open": true}"#,
        )
    }

    #[test]
    fn a_bundled_core_starts_in_our_player_whatever_apps_the_phone_has() {
        let phone = odin();
        assert_eq!(phone.way("gba", None, None), Way::Own { core: "mgba".into() });
        assert_eq!(phone.way("psx", None, None), Way::Own { core: "pcsx_rearmed".into() });
    }

    #[test]
    fn a_download_core_that_is_not_on_the_phone_is_a_download_not_a_dead_end() {
        let phone = odin();
        assert_eq!(phone.way("n64", None, None), Way::NeedsCore { core: "mupen64plus_next".into() });
        assert_eq!(phone.way("psp", None, None), Way::NeedsCore { core: "ppsspp".into() });
        // The same system once the core is downloaded.
        let mut phone = phone;
        phone.cores.insert("ppsspp".into());
        assert_eq!(phone.way("psp", None, None), Way::Own { core: "ppsspp".into() });
    }

    #[test]
    fn a_chosen_app_that_is_installed_wins_over_our_core_even_before_it_is_downloaded() {
        let phone = odin();
        assert_eq!(phone.way("psp", None, Some("org.ppsspp.ppsspp")), Way::App(app("org.ppsspp.ppsspp", "PPSSPP")));
        // The choice of a system without an own core: the first app is the way, a chosen other one beats it.
        assert_eq!(phone.way("ps2", None, None), Way::App(app("com.armsx2", "ARMSX2")));
        assert_eq!(phone.way("ps2", None, Some("xyz.aethersx2.android")), Way::App(app("xyz.aethersx2.android", "AetherSX2")));
    }

    #[test]
    fn a_choice_of_an_app_that_is_gone_means_the_system_goes_back_to_its_own_way() {
        let phone = odin();
        assert_eq!(phone.way("psp", None, Some("org.ppsspp.ppssppgold")), Way::NeedsCore { core: "ppsspp".into() });
        assert_eq!(phone.way("gba", None, Some("com.retroarch.aarch64")), Way::Own { core: "mgba".into() });
        assert_eq!(phone.way("ps2", None, Some("gone.app")), Way::App(app("com.armsx2", "ARMSX2")));
    }

    #[test]
    fn a_game_choice_comes_before_its_system_and_own_is_a_choice_where_we_have_a_player() {
        let phone = odin();
        let sys = Some("org.ppsspp.ppsspp");
        assert_eq!(phone.way("psp", Some(OWN), sys), Way::NeedsCore { core: "ppsspp".into() });
        assert_eq!(phone.way("psp", Some("org.ppsspp.ppsspp"), None), Way::App(app("org.ppsspp.ppsspp", "PPSSPP")));
        // OWN for a system without a player of ours falls through to the system's way.
        assert_eq!(phone.way("ps2", Some(OWN), Some("xyz.aethersx2.android")), Way::App(app("xyz.aethersx2.android", "AetherSX2")));
        // A game's app that is gone: its system's choice applies.
        assert_eq!(phone.way("psp", Some("gone.app"), sys), Way::App(app("org.ppsspp.ppsspp", "PPSSPP")));
    }

    #[test]
    fn a_system_nobody_plays_says_so() {
        let phone = Phone::default();
        assert_eq!(phone.way("ps2", None, None), Way::NoApp { profile: "ps2".into() });
        assert_eq!(phone.way("wii", None, None), Way::NoApp { profile: "dolphin".into() });
    }

    #[test]
    fn game_boy_core_follows_the_setting() {
        let mut phone = Phone::from_json(r#"{"cores": ["mgba", "gambatte"]}"#);
        assert_eq!(phone.way("gb", None, None), Way::Own { core: "mgba".into() });
        phone.gambatte = true;
        assert_eq!(phone.way("gb", None, None), Way::Own { core: "gambatte".into() });
        assert_eq!(phone.way("gba", None, None), Way::Own { core: "mgba".into() });
    }

    #[test]
    fn mobile_and_handheld_ask_the_same_function() {
        let apps = vec![app("a", "A"), app("b", "B")];
        assert_eq!(chosen_app(true, None, Some("b"), &apps), Some(&apps[1]));
        assert_eq!(chosen_app(true, Some("a"), Some("b"), &apps), Some(&apps[0]));
        assert_eq!(chosen_app(true, Some(OWN), Some("b"), &apps), None);
        assert_eq!(chosen_app(false, Some(OWN), Some("b"), &apps), Some(&apps[1]));
        assert_eq!(chosen_app(true, None, None, &apps), None);
        assert_eq!(chosen_app(true, None, Some("c"), &apps), None);
        assert_eq!(chosen_app(true, None, Some("a"), &[]), None);
    }

    #[test]
    fn the_bundled_cores_are_the_apks_lock_file() {
        assert_eq!(bundled_core("gba"), Some("mgba"));
        assert_eq!(bundled_core("psp"), Some("ppsspp"));
        assert_eq!(bundled_core("nds"), Some("melondsds"));
        for none in ["ps2", "gamecube", "wii", "3ds", "xbox", "switch", ""] {
            assert_eq!(bundled_core(none), None, "{none}");
        }
    }

    #[test]
    fn systems_have_the_phones_names_in_either_spelling() {
        assert_eq!(profile_of("wii"), Some("dolphin"));
        assert_eq!(system_key("wii"), "wii");
        assert_eq!((choice_key("wii"), choice_key("gamecube"), choice_key("gc")), ("wii", "gamecube", "gamecube"));
        assert_eq!(system_key("gba"), "gba");
        assert_eq!(profiles_asked(["psp", "gba", "wii", "psp", "nonsense"]), "dolphin,psp,retroarch:mgba");
    }

    /// 0.11: Wii and GameCube shared one choice (`plays_with["gamecube"]`), so choosing our player's Dolphin
    /// for GameCube (proven there) also started every Wii game in it untested. Wii keeps its own choice now and only
    /// follows GameCube's choice of an app; an existing shared app choice keeps working for both.
    #[test]
    fn a_gamecube_choice_of_our_dolphin_never_starts_wii_games_and_a_shared_app_choice_still_does() {
        let dolphin_app = r#"{"apps": {"dolphin": [{"p": "org.dolphinemu.dolphinemu", "l": "Dolphin"}]}, "cores": ["dolphin"]}"#;
        let phone = Phone::from_json(dolphin_app);
        let mut prefs = Prefs::default();
        prefs.plays_with.insert("gamecube".into(), DOLPHIN_CHOICE.into());
        assert_eq!(system_choice(&prefs.plays_with, "gamecube"), Some(DOLPHIN_CHOICE));
        assert_eq!(system_choice(&prefs.plays_with, "wii"), None, "GameCube's own core is no Wii choice");
        assert_eq!(phone.way("gamecube", None, system_choice(&prefs.plays_with, "gamecube")), Way::Own { core: "dolphin".into() });
        assert_eq!(phone.way("wii", None, system_choice(&prefs.plays_with, "wii")), Way::App(app("org.dolphinemu.dolphinemu", "Dolphin")));
        // A choice made before 0.11 (the app, under GameCube's key) is found for Wii too.
        prefs.plays_with.insert("gamecube".into(), "org.dolphinemu.dolphinemu".into());
        assert_eq!(system_choice(&prefs.plays_with, "wii"), Some("org.dolphinemu.dolphinemu"));
        // Wii's own choice wins and is stored under its own key by the page.
        let mut edits = Prefs::default();
        crate::play_route_cfg::apply_edits(&mut edits, &[("wii.emulator".into(), Some("pocket-core".into())), ("wii.core".into(), Some("dolphin".into()))], &[]);
        assert_eq!(edits.plays_with.get("wii").map(String::as_str), Some(DOLPHIN_CHOICE));
        assert!(!edits.plays_with.contains_key("gamecube"), "a Wii save never changes GameCube");
        prefs.plays_with.extend(edits.plays_with);
        assert_eq!(system_choice(&prefs.plays_with, "wii"), Some(DOLPHIN_CHOICE));
        assert_eq!(system_choice(&prefs.plays_with, "gamecube"), Some("org.dolphinemu.dolphinemu"));
        let cfg = crate::play_route_cfg::cfg_from_prefs(&prefs, &["gamecube", "wii"], &[]);
        assert_eq!(cfg.get("wii.core"), Some("dolphin"));
        assert_eq!(cfg.get("gamecube.emulator"), Some("org.dolphinemu.dolphinemu"));
    }

    #[test]
    fn the_choices_live_in_launcher_json_next_to_everything_mobile_keeps_there() {
        let old = r#"{"theme": "Big", "plays_with": {"psp": "org.ppsspp.ppsspp"}, "plays_with_game": {"00000000000000aa": "own"}, "light": true}"#;
        let mut prefs = prefs_from_json(old);
        assert_eq!(prefs.plays_with.get("psp").map(String::as_str), Some("org.ppsspp.ppsspp"));
        assert_eq!(prefs.plays_with_game.get("00000000000000aa").map(String::as_str), Some(OWN));
        prefs.plays_with.insert("gamecube".into(), "org.dolphinemu.dolphinemu".into());
        let back: serde_json::Value = serde_json::from_str(&json_with_prefs(old, &prefs)).unwrap();
        assert_eq!(back["theme"], "Big");
        assert_eq!(back["light"], true);
        assert_eq!(back["plays_with"]["gamecube"], "org.dolphinemu.dolphinemu");
        // Nothing chosen leaves no key, as a Mobile file that never chose.
        let empty: serde_json::Value = serde_json::from_str(&json_with_prefs(old, &Prefs::default())).unwrap();
        assert!(empty.get("plays_with").is_none() && empty.get("plays_with_game").is_none() && empty["theme"] == "Big");
        // A missing or broken file, an odd value: no choice, no crash, and a file the other view can read.
        assert_eq!(prefs_from_json(""), Prefs::default());
        assert_eq!(prefs_from_json("{not json"), Prefs::default());
        assert_eq!(prefs_from_json(r#"{"plays_with": 5, "plays_with_game": ["x"]}"#), Prefs::default());
        let fresh: serde_json::Value = serde_json::from_str(&json_with_prefs("{broken", &prefs)).unwrap();
        assert_eq!(fresh["plays_with"]["gamecube"], "org.dolphinemu.dolphinemu");
    }

    #[test]
    fn a_game_has_the_key_mobile_gives_the_same_file() {
        let key = |p: &str| game_key(std::path::Path::new(p));
        assert_eq!(key("/storage/emulated/0/ROMs/psp/Alpha.iso").as_deref(), Some("com.android.externalstorage.documents:primary:ROMs/psp/Alpha.iso"));
        assert_eq!(key("/storage/ABCD-1234/ROMs/psp/Alpha.iso").as_deref(), Some("com.android.externalstorage.documents:ABCD-1234:ROMs/psp/Alpha.iso"));
        assert!(key("/tmp/card/roms/psp/Alpha.iso").is_some());
    }

    #[test]
    fn the_host_hands_in_what_it_read() {
        // One process-wide reading, replaced whole (the tests run side by side: only this one touches it).
        set_phone(odin());
        let phone = phone().expect("read");
        assert!(phone.channel_open);
        assert_eq!(phone.offer("ppsspp").map(|o| o.size), Some(18_600_000));
        assert_eq!(short("Dolphin Emulator (Android)", "x"), "Dolphin Emulator");
        assert_eq!(short("", "org.x"), "org.x");
        assert_eq!(short("A very long emulator application name", "x"), "A very long");
    }

    #[test]
    fn android_built_in_cores_route_sega32x_pcenginecd_and_fds_directly() {
        use super::*;
        assert!(in_lock("picodrive"), "picodrive must be pinned in android/cores.lock.json");
        assert_eq!(bundled_core("sega32x"), Some("picodrive"));
        assert_eq!(bundled_core("segacd"), Some("picodrive"));
        assert_eq!(bundled_core("pcenginecd"), Some("mednafen_pce_fast"));
        assert_eq!(bundled_core("fds"), Some("nestopia"));
        assert_eq!(own_core("sega32x", false), Some("picodrive"));
        assert_eq!(own_core("segacd", false), Some("picodrive"));
        assert_eq!(own_core("pcenginecd", false), Some("mednafen_pce_fast"));
        assert_eq!(own_core("fds", false), Some("nestopia"));

        let phone = Phone {
            cores: ["picodrive".into(), "mednafen_pce_fast".into(), "nestopia".into()].into(),
            ..Default::default()
        };
        assert_eq!(phone.way("sega32x", None, None), Way::Own { core: "picodrive".into() });
        assert_eq!(phone.way("segacd", None, None), Way::Own { core: "picodrive".into() });
        assert_eq!(phone.way("pcenginecd", None, None), Way::Own { core: "mednafen_pce_fast".into() });
        assert_eq!(phone.way("fds", None, None), Way::Own { core: "nestopia".into() });

        let bare = Phone::default();
        assert_eq!(bare.way("sega32x", None, None), Way::NeedsCore { core: "picodrive".into() });
        assert_eq!(bare.way("segacd", None, None), Way::NeedsCore { core: "picodrive".into() });
        assert_eq!(bare.way("pcenginecd", None, None), Way::NeedsCore { core: "mednafen_pce_fast".into() });
        assert_eq!(bare.way("fds", None, None), Way::NeedsCore { core: "nestopia".into() });
    }
}
