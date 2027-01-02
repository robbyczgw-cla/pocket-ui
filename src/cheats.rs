//! Cheats for pocket-core games, from libretro-database's `.cht` files (the ones RetroArch uses; ROCKNIX
//! ships them in `/usr/share/libretro-database/cht` and mounts them, with the user's additions in
//! `/storage/database`, at `/tmp/database/cht`).
//!
//! * `find` matches a game to its files by system folder and name: region and other tags in brackets
//!   are ignored, a region the game names has to agree with the file's.
//! * `CheatMenu` is the pause menu's Cheats page: a list with On/Off per cheat. What is on is stored per
//!   game in `<data>/cheats/<system>/<game>.json` the moment it changes, and pocket-core is told (`cheats`
//!   over its command FIFO) to read it again.
//! * Entries that give no code but a memory address and a value (RetroArch's newer cht format, `cheatN_address`)
//!   are not applied: `retro_cheat_set` only takes codes, and a memory write would need each core's memory map
//!   (`docs/HOST.md`, Cheats). They are counted, and the Cheats page says so.
//! * A player's own `.cht` for a game (`read_own`): beside the game, in a `cheats` folder there, or in the
//!   RetroArch layout `cheats/<system, core or database folder>/` of the folder above. Its cheats come first,
//!   marked "[Your file]", then the database's; what is on is remembered the same way. A file that can't be used
//!   (over 256 KiB, unreadable, nothing in it) is said on the page, never a crash and never a silent gap.
//! * `active_codes` is what pocket-core hands to the core with `retro_cheat_reset` / `retro_cheat_set`,
//!   at the start of a game and after every change. PPSSPP writes them into a file, so it has rules of its own
//!   (`libretro::Core::set_cheats`, `psp_core_listed`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::libretro::CheatsSet;

#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
use crate::control;
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
use crate::emu_menu::Row;
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub struct Row { pub name: String, pub value: String, pub desc: String }

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cheat {
    pub desc: String,
    /// As the core wants it: several codes joined by `+`.
    pub code: String,
}

/// Where the database may be, first match wins. `POCKET_CHEATS_DB` is for tests.
pub fn db_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(p) = std::env::var_os("POCKET_CHEATS_DB") {
        roots.push(PathBuf::from(p));
    }
    #[cfg(feature = "brick")]
    let card = crate::update::brick_card();
    #[cfg(not(feature = "brick"))]
    let card: Option<PathBuf> = None;
    roots.extend(platform_roots(card.as_deref()));
    roots
}

// Downloaded data survives app replacements; legacy cards and ROCKNIX keep their existing sources.
fn platform_roots(card: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(card) = card {
        // The card's database is one file (docs/TRIMUI-BRICK-STANDALONE.md); a folder of .cht files still works.
        roots.push(card.join("storage/pocket-ui/cheats/cht.pack"));
        roots.push(card.join("app/cores/cht.pack"));
        // The first update was installed by the old updater: its pack is still in app.previous.
        roots.push(card.join("app.previous/cores/cht.pack"));
        roots.push(card.join("app/database/cht"));
    }
    roots.push(PathBuf::from("/tmp/database/cht"));
    roots.push(PathBuf::from("/usr/share/libretro-database/cht"));
    roots
}

/// The database folder for a ROCKNIX system name (libretro-database names them by manufacturer and console).
pub fn folder(system: &str) -> Option<&'static str> {
    Some(match system {
        "gb" | "gbh" => "Nintendo - Game Boy",
        "gbc" | "gbch" => "Nintendo - Game Boy Color",
        "gba" | "gbah" | "gbav" => "Nintendo - Game Boy Advance",
        "nes" | "nesh" | "famicom" => "Nintendo - Nintendo Entertainment System",
        "fds" => "Nintendo - Family Computer Disk System",
        "snes" | "snesh" | "sfc" | "snesmsu1" => "Nintendo - Super Nintendo Entertainment System",
        "n64" => "Nintendo - Nintendo 64",
        "nds" => "Nintendo - Nintendo DS",
        "megadrive" | "megadrive-japan" | "genesis" | "genh" | "megadriveh" => "Sega - Mega Drive - Genesis",
        "mastersystem" | "sms" => "Sega - Master System - Mark III",
        "gamegear" | "ggh" => "Sega - Game Gear",
        "sega32x" => "Sega - 32X",
        "segacd" | "megacd" | "megacdjp" => "Sega - Mega-CD - Sega CD",
        "pcengine" | "tg16" => "NEC - PC Engine - TurboGrafx 16",
        "pcenginecd" | "tg16cd" => "NEC - PC Engine CD - TurboGrafx-CD",
        "supergrafx" => "NEC - PC Engine SuperGrafx",
        "atari2600" => "Atari - 2600",
        "atari7800" => "Atari - 7800",
        "atarilynx" => "Atari - Lynx",
        "psx" => "Sony - PlayStation",
        "psp" => "Sony - PlayStation Portable",
        "dreamcast" => "Sega - Dreamcast",
        "saturn" => "Sega - Saturn",
        "pc" => "DOS",
        "tic-80" => "TIC-80",
        "fbn" | "fbneo" | "neogeo" | "cps1" | "cps2" | "cps3" => "FBNeo - Arcade Games",
        _ => return None,
    })
}

// ---- parsing -------------------------------------------------------------------------------------------

/// `&eacute;` and friends: the database was written for HTML.
fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "eacute" => Some('é'),
            "egrave" => Some('è'),
            "aacute" => Some('á'),
            "agrave" => Some('à'),
            "iacute" => Some('í'),
            "oacute" => Some('ó'),
            "uacute" => Some('ú'),
            "ntilde" => Some('ñ'),
            "ouml" => Some('ö'),
            "uuml" => Some('ü'),
            "auml" => Some('ä'),
            "ccedil" => Some('ç'),
            n if n.starts_with('#') => n[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What one `.cht` file holds.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// Entries with a code, in file order.
    pub cheats: Vec<Cheat>,
    /// Entries pocket-core can't apply: no code, but a memory address and a value to write (`cheatN_address`,
    /// `cheatN_value`, `cheatN_cheat_type` above 0). Each as a text that tells equal ones in several files apart.
    pub unsupported: Vec<String>,
}

#[derive(Default)]
struct Raw {
    desc: String,
    code: String,
    address: String,
    value: String,
    kind: String,
}

/// The cheats of one `.cht` file (`cheat0_desc`, `cheat0_code`, `cheat0_enable` …), in file order, and the
/// entries that can't be applied. Entries with neither a code nor a memory write are left out: section titles and
/// empty placeholders, and the rumble triggers of the "(Rumbles)" files (`cheat_type` 0), which are no cheats.
pub fn parse_cht_full(text: &str) -> Parsed {
    let mut found: std::collections::BTreeMap<usize, Raw> = Default::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim().trim_matches('"').trim());
        let Some(rest) = key.strip_prefix("cheat") else { continue };
        let Some((n, field)) = rest.split_once('_') else { continue };
        let Ok(n) = n.parse::<usize>() else { continue };
        let entry = found.entry(n).or_default();
        match field {
            "desc" => entry.desc = unescape(value),
            "code" => entry.code = value.to_string(),
            "address" => entry.address = value.to_string(),
            "value" => entry.value = value.to_string(),
            "cheat_type" => entry.kind = value.to_string(),
            _ => {}
        }
    }
    let mut out = Parsed::default();
    for raw in found.into_values() {
        if !raw.code.is_empty() {
            out.cheats.push(Cheat {
                desc: if raw.desc.is_empty() { raw.code.clone() } else { raw.desc },
                code: raw.code,
            });
        } else if !raw.address.is_empty() && !raw.value.is_empty() && raw.kind.parse::<u32>().is_ok_and(|k| k > 0) {
            out.unsupported.push(format!("{}\u{1}{}\u{1}{}\u{1}{}", raw.desc, raw.address, raw.value, raw.kind));
        }
    }
    out
}

/// The cheats of one `.cht` file that have a code.
pub fn parse_cht(text: &str) -> Vec<Cheat> {
    parse_cht_full(text).cheats
}

/// A Saturn code as the `ADDRESS VALUE` pairs it is made of, or `None` when YabaSanshiro and Yabause can't carry it
/// out as a whole: a value left open (`????`), a mistyped address, another machine's notation, a code type other than
/// their two writes (`1` word, `3` byte), or a condition (`D`), which in those cores ends the whole list of cheats
/// while it doesn't hold. The database writes `16000000+00FF+16000002+0001` or `16000000000f+…`; a player's own file
/// may run a short value on its address (`36017CD907`). The cores take one pair per call (`CheatAddARCode`,
/// `"%08lX %04hX"`).
pub(crate) fn saturn_pairs(code: &str) -> Option<Vec<String>> {
    let hex = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = code.split(|c: char| c == '+' || c.is_whitespace()).filter(|t| !t.is_empty());
    let mut pairs = Vec::new();
    while let Some(part) = parts.next() {
        if !hex(part) {
            return None;
        }
        let (address, value) = match part.len() {
            9..=12 => part.split_at(8),
            8 => (part, parts.next().filter(|v| v.len() <= 4 && hex(v))?),
            _ => return None,
        };
        if !address.starts_with(['1', '3']) {
            return None;
        }
        pairs.push(format!("{address} {value}"));
    }
    (!pairs.is_empty()).then_some(pairs)
}

/// What one code of a cheat file is handed to the core called `core` as: one `retro_cheat_set` call for each entry
/// returned. The database joins several codes with '+', and not every core takes them like that.
pub(crate) fn core_codes(core: &str, code: &str) -> Vec<String> {
    let is = |name: &str| core.eq_ignore_ascii_case(name);
    let parts = || code.split('+').filter(|p| !p.is_empty());
    if is("yabasanshiro") || is("yabause") {
        // The list only offers whole codes.
        return saturn_pairs(code).unwrap_or_default();
    }
    if is("bsnes") || is("bsnes-hd beta") {
        // Their decoder takes one code per call, in lower case only, and writes `ADDRESS:VALUE` with '='.
        return parts().map(|p| p.to_ascii_lowercase().replace(':', "=")).collect();
    }
    // These copy each call into a 256-byte buffer without looking at its length.
    if (is("snes9x") || is("nestopia") || is("picodrive")) && code.len() >= 256 {
        let (fits, over): (Vec<_>, Vec<_>) = parts().partition(|p| p.len() < 256);
        if !over.is_empty() {
            eprintln!("cheats: {core} code exceeds its 255-byte limit");
        }
        return fits.into_iter().map(String::from).collect();
    }
    vec![code.to_string()]
}

/// What a page offers from the whole list of a game's cheats: the cheats the core can carry out, each with its name in
/// the switch store, and how many different codes it can't. The names are counted over the whole list, before anything
/// is left out, so that a stored switch stays on its cheat.
fn offered(system: &str, all: Vec<Cheat>) -> (Vec<Cheat>, Vec<String>, usize) {
    let names = keys(&all);
    let saturn = folder(system) == Some(SATURN);
    let mut left = BTreeSet::new();
    let (cheats, names) = all
        .into_iter()
        .zip(names)
        .filter(|(c, _)| {
            let fits = !saturn || saturn_pairs(&c.code).is_some();
            if !fits {
                left.insert(c.code.to_ascii_lowercase());
            }
            fits
        })
        .unzip();
    (cheats, names, left.len())
}

const SATURN: &str = "Sega - Saturn";

// ---- matching a game to its files --------------------------------------------------------------------

/// The groups in round or square brackets of a name, lower case, without the brackets.
fn tags(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                if depth == 1 {
                    cur.clear();
                    continue;
                }
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.push(cur.to_lowercase());
                    continue;
                }
            }
            _ => {}
        }
        if depth > 0 {
            cur.push(c);
        }
    }
    out
}

/// The name without brackets, lower case, letters and digits only; "&" counts as "and" and a leading
/// "The" is dropped, so "Legend of X, The" and "The Legend of X" are one name.
fn base(name: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let mut s = plain.to_lowercase().replace('&', " and ");
    if let Some(i) = s.rfind(", the").filter(|i| !s[i + 5..].starts_with(|c: char| c.is_alphanumeric())) {
        // "Name, The - Subtitle" and "Name, The"
        s.replace_range(i..i + 5, "");
        s.insert_str(0, "the ");
    }
    let s: String = s.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let mut words: Vec<&str> = s.split_whitespace().collect();
    if words.first() == Some(&"the") {
        words.remove(0);
    }
    words.concat()
}

/// Region words of a tag list: "usa, europe" and "(u)" both mean what they say.
fn regions(tags: &[String]) -> BTreeSet<&'static str> {
    const NAMES: [(&str, &str); 14] = [
        ("usa", "usa"),
        ("u", "usa"),
        ("europe", "europe"),
        ("e", "europe"),
        ("japan", "japan"),
        ("j", "japan"),
        ("world", "world"),
        ("germany", "germany"),
        ("france", "france"),
        ("spain", "spain"),
        ("italy", "italy"),
        ("australia", "australia"),
        ("korea", "korea"),
        ("brazil", "brazil"),
    ];
    let mut out = BTreeSet::new();
    for t in tags {
        for word in t.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
            if let Some((_, r)) = NAMES.iter().find(|(n, _)| *n == word) {
                out.insert(*r);
            }
        }
    }
    out
}

/// What a file adds to its name besides regions ("Game Genie", "Action Replay", an author): shown when two
/// files offer the same cheat name.
fn kind(tags: &[String]) -> Option<String> {
    tags.iter()
        .find(|t| {
            regions(std::slice::from_ref(t)).is_empty()
                && t.chars().any(char::is_alphabetic)
                && !["rev", "v1", "sgb", "beta", "proto"].iter().any(|p| t.starts_with(p))
        })
        .map(|t| {
            t.split_whitespace()
                .map(|w| {
                    let mut c = w.chars();
                    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
}

/// Where one `.cht` file's text is: a file of a database folder, or an entry of the Brick card's `cht.pack`.
enum Source {
    File(PathBuf),
    Packed(crate::cheat_pack::Entry),
}

impl Source {
    fn read(&self) -> Option<Vec<u8>> {
        match self {
            Source::File(p) => std::fs::read(p).ok(),
            Source::Packed(e) => crate::cheat_pack::read(e),
        }
    }
}

/// The `.cht` files of `folder` under `root` (a database folder, or a pack file): their names without ".cht".
fn candidates(root: &Path, folder: &str) -> Vec<(String, Source)> {
    let cht = |name: &str| {
        let p = Path::new(name);
        p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cht")).then(|| p.file_stem()?.to_str().map(String::from)).flatten()
    };
    if root.is_file() {
        let Some(entries) = crate::cheat_pack::list(root, folder) else { return Vec::new() };
        return entries.into_iter().filter_map(|e| Some((cht(&e.name)?, Source::Packed(e)))).collect();
    }
    let Ok(dir) = std::fs::read_dir(root.join(folder)) else { return Vec::new() };
    dir.flatten().filter_map(|e| Some((cht(e.file_name().to_str()?)?, Source::File(e.path())))).collect()
}

/// The cheats for `rom` in the database under `roots` (database folders or pack files). Several files can match (a
/// Game Genie and an Action Replay list, regions); their cheats are put together, identical codes once, in the order of
/// the files (the plain name first).
pub fn find(system: &str, rom: &Path, roots: &[PathBuf]) -> Vec<Cheat> {
    find_all(system, rom, roots).0
}

/// `find`, and how many different entries of those files can't be applied (`Parsed::unsupported`).
pub fn find_all(system: &str, rom: &Path, roots: &[PathBuf]) -> (Vec<Cheat>, usize) {
    let c = collect(system, rom, roots);
    (c.cheats, c.unsupported)
}

/// Everything a game's Cheats page is made of.
pub struct Collected {
    /// The player's own file's cheats (labelled `[Your file]`), then the database's.
    pub cheats: Vec<Cheat>,
    /// How many of the first `cheats` are the player's.
    pub own: usize,
    /// Each cheat's name in the switch store, in the order of `cheats`.
    pub keys: Vec<String>,
    pub unsupported: usize,
    /// Why the player's own file for this game is not on the list; None when there is none or it is used.
    pub problem: Option<Unusable>,
}

pub fn collect(system: &str, rom: &Path, roots: &[PathBuf]) -> Collected {
    let (all, unsupported, problem) = collect_entries(system, rom, roots);
    let (cheats, keys, left) = offered(system, all);
    let own = cheats.iter().filter(|c| c.desc.ends_with(OWN_LABEL)).count();
    Collected { cheats, keys, own, unsupported: unsupported.len() + left, problem }
}

/// The whole list of a game's cheats, whatever the core can do with them (the player's own first, then the database's),
/// its entries without a code (`Parsed::unsupported`), and why the player's own file is not used.
fn collect_entries(system: &str, rom: &Path, roots: &[PathBuf]) -> (Vec<Cheat>, BTreeSet<String>, Option<Unusable>) {
    let (mut cheats, mut unsupported, mut problem) = (Vec::new(), BTreeSet::new(), None);
    match read_own(system, rom) {
        Some(Own::Parsed(p)) => {
            cheats = p.cheats.into_iter().map(|c| Cheat { desc: format!("{} {OWN_LABEL}", c.desc), code: c.code }).collect();
            unsupported.extend(p.unsupported);
        }
        Some(Own::Unusable(u)) => problem = Some(u),
        None => {}
    }
    let db = database(system, rom, roots);
    for c in db.0 {
        if !cheats.iter().any(|x| x.code.eq_ignore_ascii_case(&c.code)) {
            cheats.push(c);
        }
    }
    unsupported.extend(db.1);
    (cheats, unsupported, problem)
}

/// The most text a start hands Android's player as a game's cheats (`launch_text`): it travels with the start's settings
/// through Android's Binder, whose transactions must stay well under 1 MB. As much as a player's own file may hold.
pub const LAUNCH_MAX: usize = OWN_MAX as usize;

/// A game's Cheats list as Linux's Options › Cheats has it (`collect`: the player's own file first, marked "[Your file]",
/// then the database's, each code once), written as one `.cht` text for Android's player, which reads it back with
/// `parse_cht_full` (`CheatMenu::from_text`): the same cheats, names and order, and the entries it can't apply, so its
/// page counts them as Linux's does. At most `max` bytes: whole entries only, the first ones kept. "" when there is nothing.
pub fn launch_text(system: &str, rom: &Path, roots: &[PathBuf], max: usize) -> String {
    // The whole list, the codes the core can't carry out among them: `from_text` leaves them out as `collect` does.
    let (cheats, unsupported, _) = collect_entries(system, rom, roots);
    let mut entries: Vec<Vec<(&str, String)>> = cheats.iter().map(|c| vec![("desc", c.desc.clone()), ("code", c.code.clone())]).collect();
    entries.extend(unsupported.iter().filter_map(|u| {
        let mut f = u.split('\u{1}');
        let (desc, address, value, kind) = (f.next()?, f.next()?, f.next()?, f.next()?);
        Some(vec![("desc", desc.to_string()), ("address", address.to_string()), ("value", value.to_string()), ("cheat_type", kind.to_string())])
    }));
    // A value on one line, its quotes and ampersands as the database writes them (`unescape` reads them back).
    let field = |v: &str| v.chars().filter(|c| !c.is_control()).collect::<String>().replace('&', "&amp;").replace('"', "&quot;");
    let mut body = String::new();
    let mut n = 0;
    for entry in entries {
        let text: String = entry.iter().map(|(k, v)| format!("cheat{n}_{k} = \"{}\"\n", field(v))).collect();
        // Room for the count line in front (`cheats = N`).
        if body.len() + text.len() + 24 > max {
            break;
        }
        body.push_str(&text);
        n += 1;
    }
    if n == 0 { String::new() } else { format!("cheats = {n}\n{body}") }
}

/// The cheats of the database under `roots` for `rom`, and its entries that can't be applied.
fn database(system: &str, rom: &Path, roots: &[PathBuf]) -> (Vec<Cheat>, BTreeSet<String>) {
    let Some(folder) = folder(system) else { return (Vec::new(), BTreeSet::new()) };
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let want = base(stem);
    if want.is_empty() {
        return (Vec::new(), BTreeSet::new());
    }
    let rom_regions = regions(&tags(stem));
    for root in roots {
        // (file name without ".cht", where its text is, its tags)
        let mut hits: Vec<(String, Source, Vec<String>)> = candidates(root, folder)
            .into_iter()
            .filter_map(|(name, src)| (base(&name) == want).then(|| {
                let t = tags(&name);
                (name, src, t)
            }))
            .collect();
        if hits.is_empty() {
            continue;
        }
        // A game that names its region only takes files for that region (or for none).
        if !rom_regions.is_empty() {
            let fits = |t: &Vec<String>| {
                let r = regions(t);
                r.is_empty() || !r.is_disjoint(&rom_regions)
            };
            if hits.iter().any(|(_, _, t)| fits(t)) {
                hits.retain(|(_, _, t)| fits(t));
            }
        }
        // Fewest tags first: the plain name, then the variants.
        hits.sort_by(|a, b| a.2.len().cmp(&b.2.len()).then_with(|| a.0.cmp(&b.0)));
        let mut all: Vec<Cheat> = Vec::new();
        let mut unsupported: BTreeSet<String> = BTreeSet::new();
        for (_, src, t) in hits {
            let Some(bytes) = src.read() else { continue };
            let label = kind(&t);
            let parsed = parse_cht_full(&String::from_utf8_lossy(&bytes));
            unsupported.extend(parsed.unsupported);
            for mut c in parsed.cheats {
                if all.iter().any(|x| x.code.eq_ignore_ascii_case(&c.code)) {
                    continue;
                }
                if all.iter().any(|x| x.desc == c.desc) {
                    if let Some(l) = &label {
                        c.desc = format!("{} [{l}]", c.desc);
                    }
                }
                all.push(c);
            }
        }
        return (all, unsupported);
    }
    (Vec::new(), BTreeSet::new())
}

// ---- the player's own file ------------------------------------------------------------------------------

/// The most a player's own cheat file may hold (the same as the Android view's sidecar).
pub const OWN_MAX: u64 = 262_144;
/// What marks a cheat of the player's own file in the list.
const OWN_LABEL: &str = "[Your file]";

/// Why a game's own `.cht` is not on the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unusable {
    /// More than `OWN_MAX` bytes: not a cheat list.
    TooBig,
    /// It is there but could not be read.
    Unreadable,
    /// Read, but no cheat line in it (a text of something else, a file cut short).
    Empty,
}

pub enum Own {
    Parsed(Parsed),
    Unusable(Unusable),
}

/// The name as letters and digits only, lower case: "Nintendo - Game Boy Advance" and "nintendo game boy advance" agree.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The folder `name` inside `dir`, any case.
fn child_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_dir() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(name)) && e.path().is_dir()).map(|e| e.path())
}

#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
fn core_name(system: &str) -> Option<&'static str> {
    crate::hostsys::find(system).map(|h| h.core).or_else(|| crate::hostsys::HANDHELD_CORES.iter().find(|(s, _)| *s == system).map(|(_, c)| *c))
}
#[cfg(all(target_os = "android", not(feature = "handheld")))]
fn core_name(_system: &str) -> Option<&'static str> {
    None
}

/// Where a player may keep `.cht` files for the games of this folder, best first: beside the game, in a `cheats` folder
/// there, and RetroArch's layout one folder up: `cheats/<system, core or database folder>/` (RetroArch names it by core,
/// "mGBA", the database by console, "Nintendo - Game Boy Advance"; the ROM folder's name works too).
fn own_dirs(system: &str, rom: &Path) -> Vec<PathBuf> {
    let Some(dir) = rom.parent() else { return Vec::new() };
    let mut out = vec![dir.to_path_buf()];
    out.extend(child_dir(dir, "cheats"));
    if let Some(shared) = dir.parent().and_then(|up| child_dir(up, "cheats")) {
        let mut wants = vec![plain(system), plain(folder(system).unwrap_or_default())];
        wants.extend(dir.file_name().and_then(|n| n.to_str()).map(plain));
        wants.extend(core_name(system).map(plain));
        wants.retain(|w| !w.is_empty());
        if let Ok(entries) = std::fs::read_dir(&shared) {
            let mut subs: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| e.path().is_dir() && e.file_name().to_str().is_some_and(|n| wants.contains(&plain(n))))
                .map(|e| e.path())
                .collect();
            subs.sort();
            out.extend(subs);
        }
    }
    out
}

/// The `.cht` with the game's name in `dir` (extension and name in any case; the exact spelling first).
fn own_in(dir: &Path, stem: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cht"))
                && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(stem))
                && p.is_file()
        })
        .collect();
    found.sort_by_key(|p| (p.file_stem().and_then(|s| s.to_str()) != Some(stem), p.clone()));
    found.into_iter().next()
}

/// The player's own cheat file for `rom` (the first place that has one).
pub fn own_file(system: &str, rom: &Path) -> Option<PathBuf> {
    let stem = rom.file_stem()?.to_str()?;
    own_dirs(system, rom).iter().find_map(|d| own_in(d, stem))
}

/// What the player's own `.cht` for `rom` gives: its cheats, why it can't be used, or None when there is none.
/// Reads at most `OWN_MAX` bytes; never fails loudly.
pub fn read_own(system: &str, rom: &Path) -> Option<Own> {
    let path = own_file(system, rom)?;
    Some(match std::fs::metadata(&path) {
        Ok(m) if m.len() > OWN_MAX => Own::Unusable(Unusable::TooBig),
        Ok(_) => match std::fs::read(&path) {
            Ok(bytes) if bytes.len() as u64 > OWN_MAX => Own::Unusable(Unusable::TooBig),
            Ok(bytes) => {
                let parsed = parse_cht_full(&String::from_utf8_lossy(&bytes));
                if parsed.cheats.is_empty() && parsed.unsupported.is_empty() { Own::Unusable(Unusable::Empty) } else { Own::Parsed(parsed) }
            }
            Err(_) => Own::Unusable(Unusable::Unreadable),
        },
        Err(_) => Own::Unusable(Unusable::Unreadable),
    })
}

/// The page's line for a file of the player's that is not on the list. Plain words: what, why, what happens instead.
fn unusable_row(why: Unusable) -> Row {
    let (name, desc) = match why {
        Unusable::TooBig => ("Your cheat file is too big", "Cheat files cap at 256 KB. Yours is larger, so it was skipped."),
        Unusable::Unreadable => ("Your cheat file can't be read", "Found a .cht file for this game but couldn't read it, so it was skipped."),
        Unusable::Empty => ("Your cheat file has no cheats in it", "Found a .cht file, but it has no valid cheats (cheat0_desc and cheat0_code), so it was skipped."),
    };
    Row { name: name.into(), value: String::new(), desc: desc.into() }
}

// ---- what is on, per game ----------------------------------------------------------------------------

fn store_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
    let system = crate::region_pairs::own_system(system, rom);
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    data_dir.join("cheats").join(system).join(format!("{stem}.json"))
}

/// A name for each cheat that is unique within the list (a second "Infinite Lives" becomes "Infinite Lives #2").
fn keys(cheats: &[Cheat]) -> Vec<String> {
    let mut seen: std::collections::HashMap<&str, usize> = Default::default();
    cheats
        .iter()
        .map(|c| {
            let n = seen.entry(c.desc.as_str()).or_insert(0);
            *n += 1;
            if *n == 1 {
                c.desc.clone()
            } else {
                format!("{} #{n}", c.desc)
            }
        })
        .collect()
}

fn load_on(data_dir: &Path, system: &str, rom: &Path) -> BTreeSet<String> {
    crate::fsutil::read_json_or_backup::<serde_json::Value>(&store_path(data_dir, system, rom))
        .and_then(|v| v["on"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()))
        .unwrap_or_default()
}

fn save_on(path: &Path, on: &BTreeSet<String>) -> bool {
    if on.is_empty() {
        // Nothing on: no file, as if the game never had cheats.
        return crate::fsutil::remove_json(path);
    }
    crate::fsutil::write_json(path, &serde_json::json!({ "on": on })).is_ok()
}

/// The codes pocket-core gives the core: the cheats this game has switched on, in database order.
pub fn active_codes(data_dir: &Path, system: &str, rom: &Path) -> Vec<String> {
    active_codes_in(data_dir, system, rom, &db_roots())
}

pub fn active_codes_in(data_dir: &Path, system: &str, rom: &Path, roots: &[PathBuf]) -> Vec<String> {
    let on = load_on(data_dir, system, rom);
    if on.is_empty() {
        return Vec::new();
    }
    let Collected { cheats, keys, .. } = collect(system, rom, roots);
    keys.into_iter()
        .zip(cheats)
        .filter(|(k, _)| on.contains(k))
        .map(|(_, c)| c.code)
        .collect()
}

/// What giving a core the game's cheats came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    /// How many the game has switched on.
    pub wanted: usize,
    pub outcome: CheatsSet,
}

impl Applied {
    /// How many count as on. Unclear ones do: they may be working, so nothing may call the game free of cheats.
    pub fn on(&self) -> usize {
        match self.outcome {
            CheatsSet::On => self.wanted,
            CheatsSet::Unclear => self.wanted.max(1),
            // None wanted: they are on until the core can be told.
            CheatsSet::Waits => usize::from(self.wanted == 0),
            CheatsSet::Off | CheatsSet::Locked | CheatsSet::Incomplete => 0,
        }
    }

    /// The line over the game after a change in the pause menu.
    pub fn line(&self) -> String {
        match (self.outcome, self.wanted) {
            (CheatsSet::Unclear, 0) => STILL_ON.into(),
            (CheatsSet::Unclear, _) => NOT_ALL.into(),
            (_, 0) => "Cheats off".into(),
            (CheatsSet::Locked, _) => LOCKED.into(),
            (CheatsSet::Incomplete, _) => NONE_TAKEN.into(),
            (CheatsSet::Waits, _) => crate::save_trouble::STILL_STARTING.into(),
            (_, 1) => "1 cheat on".into(),
            (_, n) => format!("{n} cheats on"),
        }
    }

    /// The same at a game's start, only when its cheats aren't as chosen.
    pub fn trouble(&self) -> Option<String> {
        (self.wanted > 0 && matches!(self.outcome, CheatsSet::Locked | CheatsSet::Incomplete | CheatsSet::Unclear)).then(|| self.line())
    }
}

/// The core isn't on the list of those that leave the player's cheat file alone (`psp_core_listed`).
pub const LOCKED: &str = "Cheats aren't available with this PSP core";
/// The core took only some of the codes, and all are off again.
pub const NONE_TAKEN: &str = "The game didn't take these cheats, so they stay off";
/// `CheatsSet::Unclear` with codes wanted.
pub const NOT_ALL: &str = "Not every cheat could be applied";
/// `CheatsSet::Unclear` with none wanted: only a new start of the game is free of them.
pub const STILL_ON: &str = "Cheats go off when the game starts again";
/// The player's own PSP cheat file isn't read while codes chosen here are on.
pub const OWN_FILE_RESTS: &str = "Your own PSP cheat file rests until the next start";

/// Gives the core the cheats this game has switched on (none: takes back what it was given).
pub fn apply(core: &crate::libretro::Core, data_dir: &Path, system: &str, rom: &Path) -> Applied {
    let codes = active_codes(data_dir, system, rom);
    Applied { wanted: codes.len(), outcome: core.set_cheats(&codes) }
}

/// The PPSSPP libraries that may be given codes: SHA-256, version, origin, and the way they reach their cheat file. `vfs`: a
/// recorded run showed that every access goes through our file interface (`vfs::guard_ppsspp`). A version number proves nothing.
const PSP_CORES: &str = include_str!("../assets/data/psp-cheat-cores.tsv");

pub fn psp_core_listed(sha256: &str) -> bool {
    PSP_CORES.lines().filter(|l| !l.starts_with('#')).any(|line| matches!(line.split('\t').collect::<Vec<_>>()[..], [sha, _, _, "vfs"] if sha == sha256))
}

/// pocket-core's word to pocket-ui that its codes can't be taken back (`CheatsSet::Unclear`): its process group.
fn unclear_file() -> PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { std::env::temp_dir().join("pocket-core.cheats") } else { "/tmp/pocket-core.cheats".into() }
}

/// pocket-core: that this holds for the game in its process group `pgid`; `None`: for no game.
pub fn say_unclear(pgid: Option<i32>) {
    let file = unclear_file();
    let Some(pgid) = pgid else {
        let _ = std::fs::remove_file(file);
        return;
    };
    if let Err(e) = crate::fsutil::replace_file(&file, format!("{pgid}\n").as_bytes()) {
        eprintln!("cheats: {}: {e}", file.display());
    }
}

/// pocket-ui: whether game `pgid` holds codes that only a new start is free of.
pub fn unclear_in(pgid: i32) -> bool {
    std::fs::read_to_string(unclear_file()).is_ok_and(|t| t.trim().parse() == Ok(pgid))
}

/// The cores Android's player has a Cheats page for, by the name they report.
pub fn android_player_core(name: &str) -> bool {
    crate::armgba::is_name(name) || matches!(name, "mGBA" | "GBA DS" | "Gambatte" | "Nestopia" | "bsnes" | "YabaSanshiro")
}

// ---- the pause menu's page -----------------------------------------------------------------------------

/// The page's line for entries it can't apply. Plain words: what, why it is not on the list, that nothing is lost.
/// `codes_too`: some may be codes with a part left open, so the line doesn't say they set memory instead.
fn unsupported_row(n: usize, codes_too: bool) -> Row {
    if codes_too {
        let (name, desc) = if n == 1 {
            ("1 cheat uses a format pocket-core can't apply yet".into(), "It is in the cheat file, but pocket-core can't use it yet.")
        } else {
            (format!("{n} cheats use a format pocket-core can't apply yet"), "They are in the cheat file, but pocket-core can't use them yet.")
        };
        return Row { name, value: String::new(), desc: desc.into() };
    }
    if n == 1 {
        Row {
            name: "1 cheat uses a format pocket-core can't apply yet".into(),
            value: String::new(),
            desc: "It sets a value in memory instead of giving a code. It is in the cheat file, but pocket-core can't use it yet.".into(),
        }
    } else {
        Row {
            name: format!("{n} cheats use a format pocket-core can't apply yet"),
            value: String::new(),
            desc: "They set a value in memory instead of giving a code. They are in the cheat file, but pocket-core can't use them yet.".into(),
        }
    }
}

pub struct CheatMenu {
    cheats: Vec<Cheat>,
    /// Entries of the game's files that can't be applied (`Parsed::unsupported`, and Saturn codes that aren't whole):
    /// said on the page, never applied.
    unsupported: usize,
    /// A Saturn game: what can't be applied may be codes too (`unsupported_row`).
    codes_too: bool,
    /// Why the player's own `.cht` for this game is not used: said in the page's first line.
    problem: Option<Unusable>,
    keys: Vec<String>,
    on: BTreeSet<String>,
    store: PathBuf,
    notify: bool,
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    download: Option<crate::cheat_download::Page>,
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    request: Option<crate::cheat_download::Request>,
}

impl CheatMenu {
    /// Existing databases work offline. A card without one offers the optional download.
    pub fn load(data_dir: &Path, system: &str, rom: &Path) -> Option<CheatMenu> {
        let roots = db_roots();
        #[cfg(feature = "brick")]
        if let Some(card) = crate::update::brick_card() {
            return Some(Self::pending(crate::cheat_download::Request {
                descriptor: card.join("app/database/cheats-download.json"),
                destination: card.join("storage/pocket-ui/cheats/cht.pack"), roots,
                data: data_dir.to_path_buf(), system: system.into(), rom: rom.to_path_buf(),
            }));
        }
        Self::load_in(data_dir, system, rom, &roots, true)
    }

    #[cfg(feature = "brick")]
    fn pending(request: crate::cheat_download::Request) -> Self {
        let mut menu = Self::empty();
        menu.download = Some(crate::cheat_download::Page::new(request.clone()));
        menu.request = Some(request);
        menu
    }

    /// Workers and fixtures only: inspecting database files never belongs to menu navigation.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn optional(request: crate::cheat_download::Request) -> Self {
        let mut menu = Self::load_in(&request.data, &request.system, &request.rom, &request.roots, true).unwrap_or_else(Self::empty);
        // The worker checks installed databases before any network access, including unmatched games.
        // Without a database the cheats found are the player's own file's: the download is still offered, below them.
        if folder(&request.system).is_some() && !crate::cheat_download::installed(&request.roots) {
            menu.download = Some(crate::cheat_download::Page::new(request.clone()));
        }
        menu.request = Some(request);
        menu
    }

    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn download_snapshot(state: &str) -> Self {
        let mut menu = Self::empty();
        menu.download = Some(crate::cheat_download::Page::snapshot(state));
        menu
    }

    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn open(&mut self) {
        // Extras may have installed, updated or removed data since this pause menu was built.
        if let Some(request) = self.request.clone() {
            let mut page = crate::cheat_download::Page::new(request);
            page.check();
            self.download = Some(page);
        }
    }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn close(&mut self) { if let Some(download) = &mut self.download { download.stop(); } }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub(crate) fn download_size(&mut self, size: u64) {
        if let Some(download) = &mut self.download { download.set_size(size); }
    }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn downloading(&self) -> bool { self.download.as_ref().is_some_and(|d| d.busy()) }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn download_page(&self) -> bool { self.alone() }

    /// Whether row `sel` is the download (A starts it; Left and Right don't).
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn on_download_row(&self, sel: usize) -> bool { self.alone() || self.get_at() == Some(sel) }

    /// The page is the download row alone: nothing of this game to list yet.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    fn alone(&self) -> bool {
        self.download.is_some() && self.cheats.is_empty() && self.unsupported == 0 && self.problem.is_none()
    }
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    fn alone(&self) -> bool { false }

    /// The row of the download below the game's cheats (the player's own file, no database yet): None when it is
    /// the page's only row, when there is no download, or while it is only checking what is installed.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    fn get_at(&self) -> Option<usize> {
        let d = self.download.as_ref().filter(|d| !self.alone() && d.status().0 != "checking")?;
        let _ = d;
        Some(self.rows_before_download())
    }
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    fn get_at(&self) -> Option<usize> { None }

    fn rows_before_download(&self) -> usize {
        self.lead() + self.cheats.len() + usize::from(!self.cheats.is_empty()) + usize::from(self.unsupported > 0)
    }
    /// Called only while the worker is active; no file or network work on the UI thread.
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn poll_download(&mut self) {
        if let Some(menu) = self.download.as_mut().and_then(|d| d.poll()) { *self = menu; }
    }

    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    pub fn download_status(&self) -> (&'static str, u64, u64) {
        self.download.as_ref().map_or((if self.cheats.is_empty() && self.unsupported == 0 { "empty" } else { "ready" }, 0, 0), |d| d.status())
    }

    /// Keep the page discoverable on a card even when this game has no database entry.
    pub fn empty() -> Self {
        Self { cheats: Vec::new(), unsupported: 0, codes_too: false, problem: None, keys: Vec::new(), on: BTreeSet::new(), store: PathBuf::new(), notify: false,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            download: None,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            request: None }
    }

    pub fn load_in(data_dir: &Path, system: &str, rom: &Path, roots: &[PathBuf], notify: bool) -> Option<CheatMenu> {
        let Collected { cheats, keys, unsupported, problem, .. } = collect(system, rom, roots);
        if cheats.is_empty() && unsupported == 0 && problem.is_none() {
            return None;
        }
        // What the store remembers, minus cheats the database no longer has.
        let on = load_on(data_dir, system, rom).into_iter().filter(|k| keys.contains(k)).collect();
        Some(CheatMenu {
            cheats,
            unsupported,
            codes_too: folder(system) == Some(SATURN),
            problem,
            keys,
            on,
            store: store_path(data_dir, system, rom),
            notify,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            download: None,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            request: None,
        })
    }

    /// The list a start handed the player, or a same-game sidecar supplied by a document provider. The caller supplies
    /// the game's system and a private game/core identity.
    pub fn from_text(system: &str, store: PathBuf, text: &str) -> Option<Self> {
        let parsed = parse_cht_full(text);
        let (cheats, keys, left) = offered(system, parsed.cheats);
        let unsupported = parsed.unsupported.len() + left;
        if cheats.is_empty() && unsupported == 0 { return None; }
        let saved = crate::fsutil::read_json_or_backup::<serde_json::Value>(&store);
        let on = saved.and_then(|v| serde_json::from_value::<BTreeSet<String>>(v["on"].clone()).ok()).unwrap_or_default().into_iter().filter(|k| keys.contains(k)).collect();
        Some(Self { cheats, unsupported, codes_too: folder(system) == Some(SATURN), problem: None, keys, on, store, notify: false,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            download: None,
            #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
            request: None })
    }

    /// Codes in database order, from the switches whose persistence succeeded.
    pub fn codes(&self) -> Vec<String> {
        self.cheats.iter().zip(&self.keys).filter(|(_, k)| self.on.contains(*k)).map(|(c, _)| c.code.clone()).collect()
    }

    /// A failed write leaves both the visible switch and the running core unchanged.
    pub fn try_press(&mut self, sel: usize) -> Result<bool, &'static str> {
        if !self.actionable(sel) { return Ok(false); }
        let sel = sel - self.lead();
        let before = self.on.clone();
        if sel == self.cheats.len() { self.on.clear(); }
        else if !self.on.remove(&self.keys[sel]) { self.on.insert(self.keys[sel].clone()); }
        if self.on == before { return Ok(false); }
        if !save_on(&self.store, &self.on) {
            self.on = before;
            return Err("Could not save the cheat setting");
        }
        Ok(true)
    }

    /// The cheats, then "All off" (when there are cheats), then the line about those that can't be applied.
    pub fn count(&self) -> usize {
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if self.alone() { return 1; }
        (self.rows_before_download() + usize::from(self.get_at().is_some())).max(1)
    }

    /// How many entries of the game's files pocket-core can't apply (the last line of the page says so).
    pub fn unsupported(&self) -> usize {
        self.unsupported
    }

    /// The line about the player's own file that could not be used comes first; the rows after it shift by one.
    fn lead(&self) -> usize {
        usize::from(self.problem.is_some())
    }

    /// Whether this row offers a switch rather than an explanation only.
    pub fn actionable(&self, sel: usize) -> bool {
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if let Some(download) = &self.download {
            if self.alone() || self.get_at() == Some(sel) { return !download.busy(); }
        }
        sel.checked_sub(self.lead()).is_some_and(|i| !self.cheats.is_empty() && i <= self.cheats.len())
    }

    pub fn enabled(&self) -> usize {
        self.on.len()
    }

    pub fn rows(&self) -> Vec<Row> {
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if let Some(download) = self.download.as_ref().filter(|_| self.alone()) { return vec![download.row()]; }
        if self.cheats.is_empty() && self.unsupported == 0 && self.problem.is_none() {
            return vec![Row {
                name: "No cheats found for this game".into(),
                value: String::new(),
                desc: "No matching codes in the cheat database. Play on as normal.".into(),
            }];
        }
        let mut rows: Vec<Row> = self.problem.map(unusable_row).into_iter().collect();
        rows.extend(self
            .cheats
            .iter()
            .zip(&self.keys)
            .map(|(c, k)| {
                let code = if c.code.len() > 60 {
                    format!("{}…", &c.code[..c.code.char_indices().nth(60).map_or(c.code.len(), |(i, _)| i)])
                } else {
                    c.code.clone()
                };
                Row {
                    name: c.desc.clone(),
                    value: if self.on.contains(k) { "On" } else { "Off" }.into(),
                    desc: format!("Code {code}\nA turns it on or off. What is on is remembered for this game."),
                }
            }));
        if !self.cheats.is_empty() {
            rows.push(Row {
                name: "All off".into(),
                value: String::new(),
                desc: format!("{} on. Switches every cheat of this game off.", self.on.len()),
            });
        }
        if self.unsupported > 0 {
            rows.push(unsupported_row(self.unsupported, self.codes_too));
        }
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if let Some(download) = self.download.as_ref().filter(|_| self.get_at().is_some()) {
            rows.push(download.row());
        }
        rows
    }

    /// A on a line (or Left/Right): flips a cheat, or switches all off on the last line. Stores the
    /// change and tells pocket-core. False when nothing changed.
    pub fn press(&mut self, sel: usize) -> bool {
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if self.download.is_some() && self.on_download_row(sel) {
            if sel == self.get_at().unwrap_or(0) {
                if let Some(download) = &mut self.download { download.start(); }
            }
            return false;
        }
        let Some(sel) = sel.checked_sub(self.lead()) else { return false };
        if sel < self.cheats.len() {
            let k = self.keys[sel].clone();
            if !self.on.remove(&k) {
                self.on.insert(k);
            }
        } else if sel > self.cheats.len() || self.cheats.is_empty() || self.on.is_empty() {
            // The line about cheats pocket-core can't apply, or All off with nothing on: nothing to change.
            return false;
        } else {
            self.on.clear();
        }
        save_on(&self.store, &self.on);
        #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
        if self.notify { control::pocket_core("cheats"); }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn scratch(tag: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("cheats-{tag}"))
    }

    fn db(dir: &Path, folder: &str, files: &[(&str, &str)]) {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        for (name, body) in files {
            std::fs::write(dir.join(folder).join(name), body).unwrap();
        }
    }

    const SAMPLE: &str = "cheats = 3\n\ncheat0_desc = \"Infinite Lives\"\ncheat0_code = \"7E1F8A03+7E039203\"\ncheat0_enable = false\n\n\
cheat1_desc = \"Pok&eacute;mon &amp; Friends\"\ncheat1_code = \"01FF57D8\"\ncheat1_enable = false\n\ncheat2_desc = \"Empty\"\ncheat2_code = \"\"\ncheat2_enable = false\n";

    #[test]
    fn a_cht_file_is_parsed_with_entities_and_without_empty_codes() {
        let c = parse_cht(SAMPLE);
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0],
            Cheat {
                desc: "Infinite Lives".into(),
                code: "7E1F8A03+7E039203".into()
            }
        );
        assert_eq!(c[1].desc, "Pokémon & Friends");
        assert!(parse_cht("junk\ncheat_x = 1\n").is_empty());
    }

    #[test]
    fn names_match_without_brackets_case_or_punctuation() {
        assert_eq!(base("Contra III - The Alien Wars (USA)"), base("contra iii - the alien wars"));
        assert_eq!(
            base("Legend of Zelda, The - A Link to the Past (USA)"),
            base("The Legend of Zelda - A Link to the Past")
        );
        assert_ne!(base("Mega Man Zero"), base("Mega Man Zero 2"));
        assert_eq!(base("Mega Man & Bass"), base("Mega Man and Bass"));
        assert_eq!(tags("Foo (USA, Europe) [!] (Rev 1)"), ["usa, europe", "!", "rev 1"]);
        assert_eq!(regions(&tags("Foo (U)(Venom)")).into_iter().collect::<Vec<_>>(), ["usa"]);
    }

    #[test]
    fn region_and_variants_are_chosen_and_merged() {
        let dir = scratch("find");
        db(
            &dir,
            "Nintendo - Super Nintendo Entertainment System",
            &[
                ("Game (USA).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"AAAA\"\n"),
                ("Game (Europe).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"EEEE\"\n"),
                (
                    "Game (USA) (Game Genie).cht",
                    "cheat0_desc = \"Lives\"\ncheat0_code = \"GGGG-GGGG\"\ncheat1_desc = \"Same\"\ncheat1_code = \"aaaa\"\n",
                ),
                ("Other Game (USA).cht", "cheat0_desc = \"x\"\ncheat0_code = \"X\"\n"),
            ],
        );
        let roots = [dir.to_path_buf()];
        let usa = find("snes", Path::new("/roms/snes/Game (USA).sfc"), &roots);
        assert_eq!(
            usa.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(),
            ["AAAA", "GGGG-GGGG"],
            "plain file first, same code (any case) once, no Europe"
        );
        assert_eq!(usa[1].desc, "Lives [Game Genie]", "two files, one name: the second says where it is from");
        let eu = find("snes", Path::new("/roms/snes/Game (E).smc"), &roots);
        assert_eq!(eu.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(), ["EEEE"]);
        let none = find("snes", Path::new("/roms/snes/Game.smc"), &roots);
        assert_eq!(none.len(), 3, "no region named: all of them");
        assert!(find("snes", Path::new("/roms/snes/Nope.smc"), &roots).is_empty());
        assert!(find("n64x", Path::new("/roms/x/Game (USA).sfc"), &roots).is_empty(), "unknown system");
    }

    #[test]
    fn the_menu_remembers_per_game_and_hands_over_the_codes_in_order() {
        let (dbdir, data) = (scratch("db"), scratch("data"));
        db(
            &dbdir,
            "Nintendo - Game Boy",
            &[(
                "Tetris (World).cht",
                "cheat0_desc = \"A\"\ncheat0_code = \"01\"\ncheat1_desc = \"B\"\ncheat1_code = \"02\"\ncheat2_desc = \"B\"\ncheat2_code = \"03\"\n",
            )],
        );
        let roots = [dbdir.to_path_buf()];
        let rom = Path::new("/roms/gb/Tetris (World).gb");
        let mut m = CheatMenu::load_in(&data, "gb", rom, &roots, false).expect("cheats exist");
        assert_eq!(m.count(), 4);
        assert_eq!(m.rows().iter().map(|r| r.value.as_str()).collect::<Vec<_>>(), ["Off", "Off", "Off", ""]);
        assert!(!m.press(3), "All off with nothing on changes nothing");
        assert!(m.press(2) && m.press(0));
        assert_eq!(m.rows()[2].value, "On");
        // A second menu (the next visit, or pocket-core) sees the same.
        assert_eq!(
            active_codes_in(&data, "gb", rom, &roots),
            ["01", "03"],
            "the duplicate name has its own key (B #2)"
        );
        let m2 = CheatMenu::load_in(&data, "gb", rom, &roots, false).unwrap();
        assert_eq!(m2.enabled(), 2);
        // Another game of the same console isn't affected.
        assert!(active_codes_in(&data, "gb", Path::new("/roms/gb/Other.gb"), &roots).is_empty());
        assert!(m.press(2), "switch one off again");
        assert_eq!(active_codes_in(&data, "gb", rom, &roots), ["01"]);
        assert!(m.press(3), "All off");
        assert!(active_codes_in(&data, "gb", rom, &roots).is_empty());
        assert!(!store_path(&data, "gb", rom).exists(), "nothing on: no file left");
    }

    #[test]
    fn a_game_without_cheats_has_no_page() {
        let (dbdir, data) = (scratch("db2"), scratch("data2"));
        assert!(CheatMenu::load_in(&data, "gb", Path::new("/roms/gb/X.gb"), &[dbdir.to_path_buf()], false).is_none());
    }

    #[test]
    fn brick_card_database_is_found_without_a_rocknix_database() {
        let (card, data) = (scratch("brick-card"), scratch("brick-data"));
        let root = card.join("app/database/cht");
        db(&root, "Nintendo - Game Boy", &[("Tetris (World).cht", SAMPLE)]);
        let roots = platform_roots(Some(&card));
        let rom = Path::new("/roms/gb/Tetris (World).gb");
        let mut menu = CheatMenu::load_in(&data, "gb", rom, &roots, false).expect("card includes cheats");
        assert_eq!(menu.rows()[0].name, "Infinite Lives");
        assert!(menu.press(0));
        assert_eq!(active_codes_in(&data, "gb", rom, &roots), ["7E1F8A03+7E039203"]);
    }

    #[test]
    fn missing_game_in_a_populated_brick_database_never_gets_another_games_cheats() {
        let (card, data) = (scratch("brick-missing"), scratch("brick-missing-data"));
        db(&card.join("app/database/cht"), "Nintendo - Game Boy", &[("Tetris (World).cht", SAMPLE)]);
        let roots = platform_roots(Some(&card));
        let rom = Path::new("/roms/gb/Homebrew with no cheats.gb");
        assert!(CheatMenu::load_in(&data, "gb", rom, &roots, false).is_none());
        assert!(active_codes_in(&data, "gb", rom, &roots).is_empty());
        let mut empty = CheatMenu::empty();
        assert_eq!(empty.count(), 1);
        assert_eq!(empty.rows()[0].name, "No cheats found for this game");
        assert!(empty.rows()[0].desc.contains("Play on as normal"));
        assert!(!empty.actionable(0));
        assert!(!empty.press(0));
        assert_eq!(empty.enabled(), 0);
    }

    /// The same files as a folder tree and as one pack file.
    /// Android's start text (`launch_text`) reads back as the very list `collect` gives Linux's page, in order, and stays
    /// within its bound by leaving out whole entries at the end, never a cut line.
    #[test]
    fn the_launch_text_is_the_linux_list_and_stays_bounded() {
        let t = scratch("launch-text");
        let rom = t.join("roms/snes/Game (USA).sfc");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        let many: String = (0..400).map(|i| format!("cheat{i}_desc = \"Cheat {i} &quot;x&quot;\"\ncheat{i}_code = \"7E{i:06X}\"\n")).collect();
        let (_, pack) = tree_and_pack(&t, &[("Nintendo - Super Nintendo Entertainment System", &[("Game (USA).cht", many.as_str())])]);
        let roots = [pack];
        let full = launch_text("snes", &rom, &roots, LAUNCH_MAX);
        assert!(full.starts_with("cheats = 400\n"), "{}", &full[..40]);
        assert_eq!(parse_cht(&full), collect("snes", &rom, &roots).cheats, "the same names, codes and order as Linux's page");
        let small = launch_text("snes", &rom, &roots, 2000);
        assert!(small.len() <= 2000, "{}", small.len());
        let kept = parse_cht(&small);
        assert!(!kept.is_empty() && kept.len() < 400);
        assert_eq!(kept[..], collect("snes", &rom, &roots).cheats[..kept.len()], "the first whole entries");
        assert!(small.starts_with(&format!("cheats = {}\n", kept.len())) && small.ends_with("\"\n"));
        assert_eq!(launch_text("snes", &rom, &roots, 10), "", "no room for one entry: nothing");
        assert_eq!(launch_text("snes", &t.join("roms/snes/None.sfc"), &roots, LAUNCH_MAX), "");
    }

    fn tree_and_pack(base: &Path, files: &[(&str, &[(&str, &str)])]) -> (PathBuf, PathBuf) {
        for (folder, list) in files {
            db(&base.join("tree"), folder, list);
        }
        let packed: Vec<(&str, Vec<(String, Vec<u8>)>)> = files
            .iter()
            .map(|(f, l)| (*f, l.iter().map(|(n, b)| (n.to_string(), b.as_bytes().to_vec())).collect()))
            .collect();
        std::fs::write(base.join("cht.pack"), crate::cheat_pack::build(&packed)).unwrap();
        (base.join("tree"), base.join("cht.pack"))
    }

    #[test]
    fn a_pack_gives_the_same_cheats_as_the_folders_it_was_made_from() {
        let t = scratch("pack-parity");
        let snes = "Nintendo - Super Nintendo Entertainment System";
        let files: &[(&str, &[(&str, &str)])] = &[
            (snes, &[
                ("Game (USA).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"AAAA\"\n"),
                ("Game (Europe).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"EEEE\"\n"),
                ("Game (USA) (Game Genie).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"GGGG\"\ncheat1_desc = \"Time\"\ncheat1_code = \"TTTT\"\n"),
                ("Other Game (USA).cht", "cheat0_desc = \"x\"\ncheat0_code = \"X\"\n"),
                ("Micro Mages.cht", "cheat0_desc = \"Coins\"\ncheat0_address = \"4298\"\ncheat0_value = \"6\"\ncheat0_cheat_type = \"1\"\n"),
            ]),
            ("Nintendo - Game Boy", &[("Tetris (World).cht", SAMPLE)]),
        ];
        let (tree, pack) = tree_and_pack(&t, files);
        for (system, rom) in [
            ("snes", "/r/Game (USA).sfc"),
            ("snes", "/r/Game (E).smc"),
            ("snes", "/r/Game.smc"),
            ("snes", "/r/Micro Mages.sfc"),
            ("snes", "/r/Nope.sfc"),
            ("gb", "/r/Tetris (World).gb"),
            ("gb", "/r/Tetris.gb"),
            ("n64x", "/r/Game (USA).sfc"),
        ] {
            let rom = Path::new(rom);
            assert_eq!(
                find_all(system, rom, &[pack.clone()]),
                find_all(system, rom, &[tree.clone()]),
                "{system} {}",
                rom.display()
            );
        }
        assert_eq!(find("snes", Path::new("/r/Game (USA).sfc"), &[pack]).len(), 3, "USA lives, Game Genie lives, time");
    }

    #[test]
    fn brick_card_pack_is_found_and_missing_games_still_get_the_empty_page() {
        let (card, data) = (scratch("brick-pack"), scratch("brick-pack-data"));
        std::fs::create_dir_all(card.join("app/cores")).unwrap();
        let packed = vec![("Nintendo - Game Boy", vec![("Tetris (World).cht".to_string(), SAMPLE.as_bytes().to_vec())])];
        std::fs::write(card.join("app/cores/cht.pack"), crate::cheat_pack::build(&packed)).unwrap();
        let roots = platform_roots(Some(&card));
        let rom = Path::new("/roms/gb/Tetris (World).gb");
        let mut menu = CheatMenu::load_in(&data, "gb", rom, &roots, false).expect("the card's pack has cheats");
        assert_eq!(menu.rows()[0].name, "Infinite Lives");
        assert!(menu.press(0));
        assert_eq!(active_codes_in(&data, "gb", rom, &roots), ["7E1F8A03+7E039203"]);
        // A game the pack does not know: no cheats from another game, and the page the card shows says so.
        let homebrew = Path::new("/roms/gb/Homebrew with no cheats.gb");
        assert!(CheatMenu::load_in(&data, "gb", homebrew, &roots, false).is_none());
        // A damaged pack is the same as no cheats: no crash, no wrong codes.
        std::fs::write(card.join("app/cores/cht.pack"), b"cut off").unwrap();
        assert!(CheatMenu::load_in(&data, "gb", rom, &roots, false).is_none());
    }

    /// Release check on real data: `POCKET_CHEATS_PARITY=<tree>:<pack>` (the unpacked database/cht and the cht.pack made
    /// from it by brick-cheats-data.py): every file of the tree finds exactly the same cheats through the pack.
    #[test]
    #[ignore = "release check: needs the real database, see docs/TRIMUI-BRICK-STANDALONE.md"]
    fn real_database_pack_matches_its_folders_for_every_entry() {
        let spec = std::env::var("POCKET_CHEATS_PARITY").expect("POCKET_CHEATS_PARITY=<tree>:<pack>");
        let (tree, pack) = spec.split_once(':').expect("<tree>:<pack>");
        let (tree, pack) = (PathBuf::from(tree), PathBuf::from(pack));
        let systems = ["atari2600", "atari7800", "atarilynx", "pc", "fbn", "pcengine", "pcenginecd", "supergrafx", "fds", "gb", "gbc", "gba",
            "n64", "nds", "nes", "snes", "sega32x", "dreamcast", "gamegear", "mastersystem", "megadrive", "segacd", "saturn", "psx", "psp", "tic-80"];
        let (mut files, mut with_cheats) = (0usize, 0usize);
        for system in systems {
            let folder = folder(system).unwrap_or_else(|| panic!("no folder for {system}"));
            let Ok(dir) = std::fs::read_dir(tree.join(folder)) else { continue };
            for e in dir.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(stem) = name.strip_suffix(".cht") else { continue };
                files += 1;
                let rom = PathBuf::from(format!("/roms/{system}/{stem}.rom"));
                let (a, b) = (find_all(system, &rom, &[tree.clone()]), find_all(system, &rom, &[pack.clone()]));
                assert_eq!(a, b, "{system}: {stem}");
                with_cheats += usize::from(!a.0.is_empty());
            }
        }
        eprintln!("{files} files compared, {with_cheats} with cheats");
        assert!(files > 20_000, "the real database has 23,174 files; found {files}");
    }

    #[test]
    fn long_codes_are_shortened_in_the_description() {
        let (dbdir, data) = (scratch("db3"), scratch("data3"));
        let code = "01FF57D8+".repeat(30);
        db(
            &dbdir,
            "Nintendo - Game Boy",
            &[("G.cht", &format!("cheat0_desc = \"Big\"\ncheat0_code = \"{code}\"\n"))],
        );
        let m = CheatMenu::load_in(&data, "gb", Path::new("/r/G.gb"), &[dbdir.to_path_buf()], false).unwrap();
        assert!(m.rows()[0].desc.lines().next().unwrap().ends_with('…'));
    }
    /// RetroArch's newer format: a memory write (cheat_type 1 sets a value), no code.
    const MEMORY: &str = "cheats = 4\n\
cheat0_desc = \"Infinite lives\"\ncheat0_code = \"\"\ncheat0_address = \"114\"\ncheat0_value = \"9\"\ncheat0_cheat_type = \"1\"\ncheat0_handler = \"1\"\ncheat0_enable = \"false\"\n\
cheat1_desc = \"Infinite energy\"\ncheat1_address = \"115\"\ncheat1_value = \"255\"\ncheat1_cheat_type = \"1\"\ncheat1_handler = \"1\"\n\
cheat2_desc = \"Level skip\"\ncheat2_code = \"7E1F8A03\"\ncheat2_address = \"9\"\ncheat2_value = \"1\"\ncheat2_cheat_type = \"1\"\n\
cheat3_desc = \"Section title\"\ncheat3_code = \"\"\n";

    /// A "(Rumbles)" file: addresses and values, but cheat_type 0 and rumble settings. Not cheats at all.
    const RUMBLE: &str = "cheats = 1\ncheat0_address = \"2602\"\ncheat0_address_bit_position = \"0\"\ncheat0_cheat_type = \"0\"\ncheat0_code = \"\"\n\
cheat0_desc = \"Rumble on energy loss\"\ncheat0_handler = \"1\"\ncheat0_rumble_type = \"0\"\ncheat0_value = \"1\"\n";

    #[test]
    fn entries_without_a_code_are_counted_not_lost_and_not_mistaken_for_cheats() {
        let p = parse_cht_full(MEMORY);
        assert_eq!(p.cheats.iter().map(|c| c.desc.as_str()).collect::<Vec<_>>(), ["Level skip"], "a code wins over an address");
        assert_eq!(p.unsupported.len(), 2, "the two memory writes; the title with nothing in it is no cheat");
        assert_eq!(parse_cht(MEMORY), p.cheats, "parse_cht is the codes as before");
        let r = parse_cht_full(RUMBLE);
        assert!(r.cheats.is_empty() && r.unsupported.is_empty(), "a rumble trigger is not a cheat that failed");
        assert_eq!(parse_cht_full(SAMPLE).unsupported.len(), 0, "code-based files are as they were");
        assert_eq!(parse_cht_full(SAMPLE).cheats.len(), 2);
        assert_eq!(parse_cht_full("cheat0_address = \"1\"\ncheat0_cheat_type = \"2\"\n").unsupported.len(), 0, "no value: not a write");
    }

    #[test]
    fn the_page_lists_codes_and_says_how_many_entries_it_cannot_apply() {
        let (dbdir, data) = (scratch("db4"), scratch("data4"));
        db(
            &dbdir,
            "Nintendo - Nintendo Entertainment System",
            &[
                ("Micro Mages.cht", MEMORY),
                ("Micro Mages (Game Genie).cht", "cheat0_desc = \"Lives\"\ncheat0_code = \"SXIOPO\"\n"),
                ("Micro Mages (Rumbles).cht", RUMBLE),
                // The same two writes again in a variant file: counted once.
                ("Micro Mages (Beta).cht", MEMORY),
            ],
        );
        let rom = Path::new("/roms/nes/Micro Mages.nes");
        let mut m = CheatMenu::load_in(&data, "nes", rom, std::slice::from_ref(&dbdir.to_path_buf()), false).expect("a page");
        assert_eq!(m.unsupported(), 2);
        let rows = m.rows();
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Level skip", "Lives", "All off", "2 cheats use a format pocket-core can't apply yet"]
        );
        assert_eq!(m.count(), rows.len(), "the note can be selected, so its description can be read");
        assert!(!m.press(3), "pressing the note changes nothing");
        assert!(m.press(0) && m.press(2), "a code cheat on, then All off");
        assert_eq!(active_codes_in(&data, "nes", rom, std::slice::from_ref(&dbdir.to_path_buf())), Vec::<String>::new());
        // Codes only: the page is as before, with no note.
        db(&dbdir, "Nintendo - Game Boy", &[("Plain.cht", "cheat0_desc = \"A\"\ncheat0_code = \"01\"\n")]);
        let plain = CheatMenu::load_in(&data, "gb", Path::new("/r/Plain.gb"), std::slice::from_ref(&dbdir.to_path_buf()), false).unwrap();
        assert_eq!((plain.unsupported(), plain.rows().len()), (0, 2));
    }

    #[test]
    fn a_saturn_code_with_a_part_left_open_is_counted_not_offered() {
        let (dbdir, data) = (scratch("db-saturn"), scratch("data-saturn"));
        const FILE: &str = "cheat0_desc = \"Infinite Money\"\ncheat0_code = \"1605C942+270F+1605C944+270F\"\n\
            cheat1_desc = \"Pick a level\"\ncheat1_code = \"1605C950+00??\"\n\
            cheat2_desc = \"Cut short\"\ncheat2_code = \"160CE42+0001\"\n\
            cheat3_desc = \"Run together\"\ncheat3_code = \"160be50a000a+160be4f600fa\"\n\
            cheat4_desc = \"Other types\"\ncheat4_code = \"F6000914+C305+B6002800+0000\"\n\
            cheat5_desc = \"Half of it\"\ncheat5_code = \"1605C944+0001+F6000914+C305\"\n\
            cheat6_desc = \"With a condition\"\ncheat6_code = \"D60D19FC+00A6+160D19FC+0053\"\n\
            cheat7_desc = \"Short value\"\ncheat7_code = \"36017CD907\"\n";
        db(&dbdir, "Sega - Saturn", &[("Game.cht", FILE)]);
        db(&dbdir, "Nintendo - Game Boy", &[("Game.cht", FILE)]);
        let roots = &[dbdir.to_path_buf()][..];
        let rom = Path::new("/roms/saturn/Game.chd");
        let m = CheatMenu::load_in(&data, "saturn", rom, roots, false).expect("a page");
        let rows = m.rows();
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Infinite Money", "Run together", "Short value", "All off", "5 cheats use a format pocket-core can't apply yet"]
        );
        assert_eq!(rows.last().unwrap().desc, "They are in the cheat file, but pocket-core can't use them yet.");
        // Android's player reads the list back from the text the start hands it: the same page.
        let handed = CheatMenu::from_text("saturn", dbdir.join("on.json"), &launch_text("saturn", rom, roots, LAUNCH_MAX)).expect("a page");
        assert_eq!(handed.rows().iter().map(|r| (r.name.clone(), r.desc.clone())).collect::<Vec<_>>(), rows.iter().map(|r| (r.name.clone(), r.desc.clone())).collect::<Vec<_>>());
        // Another system's list is as the file has it.
        let other = CheatMenu::load_in(&data, "gb", Path::new("/r/Game.gb"), roots, false).unwrap();
        assert_eq!((other.unsupported(), other.rows().len()), (0, 9));
    }

    #[test]
    fn a_switch_stored_before_saturn_codes_were_left_out_stays_on_its_cheat() {
        let (dir, data) = (scratch("saturn-own"), scratch("data-saturn-own"));
        let rom = dir.join("roms/saturn/Game.chd");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"disc").unwrap();
        std::fs::write(rom.with_extension("cht"), "cheat0_desc = \"Level\"\ncheat0_code = \"1605C950+00??\"\n\
            cheat1_desc = \"Level\"\ncheat1_code = \"1605C950+0002\"\ncheat2_desc = \"Level\"\ncheat2_code = \"1605C950+0003\"\n").unwrap();
        // The second "Level", as the version that offered all three stored it.
        let store = data.join("cheats/saturn/Game.json");
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, r#"{"on":["Level [Your file] #2"]}"#).unwrap();
        assert_eq!(active_codes_in(&data, "saturn", &rom, &[]), ["1605C950+0002"]);
        // Android's player names them the same way, from the text the start hands it.
        let menu = CheatMenu::from_text("saturn", store, &launch_text("saturn", &rom, &[], LAUNCH_MAX)).expect("a page");
        assert_eq!((menu.codes(), menu.unsupported()), (vec!["1605C950+0002".to_string()], 1));
    }

    #[test]
    fn a_game_whose_cheats_are_all_memory_writes_still_gets_a_page_that_says_so() {
        let (dbdir, data) = (scratch("db5"), scratch("data5"));
        db(
            &dbdir,
            "Atari - Lynx",
            &[("Ms. Pac-Man.cht", "cheat0_desc = \"Infinite Lives\"\ncheat0_address = \"4298\"\ncheat0_value = \"6\"\ncheat0_cheat_type = \"1\"\n")],
        );
        let rom = Path::new("/roms/atarilynx/Ms. Pac-Man.lnx");
        let mut m = CheatMenu::load_in(&data, "atarilynx", rom, std::slice::from_ref(&dbdir.to_path_buf()), false).expect("not a silently missing page");
        let rows = m.rows();
        assert_eq!(rows.len(), 1, "no All off without cheats");
        assert_eq!(rows[0].name, "1 cheat uses a format pocket-core can't apply yet");
        assert!(rows[0].desc.contains("can't use it yet"));
        assert_eq!((m.count(), m.enabled()), (1, 0));
        assert!(!m.press(0), "nothing to switch");
        assert!(active_codes_in(&data, "atarilynx", rom, std::slice::from_ref(&dbdir.to_path_buf())).is_empty());
        assert!(!store_path(&data, "atarilynx", rom).exists());
    }

    // ---- the player's own file (GitHub issue #4) ---------------------------------------------------------

    const MINE: &str = "cheat0_desc = \"Mine: Infinite Lives\"\ncheat0_code = \"MINE0001\"\ncheat1_desc = \"Mine: Full Energy\"\ncheat1_code = \"MINE0002\"\n\
cheat2_desc = \"Mine: Coins\"\ncheat2_address = \"100\"\ncheat2_value = \"9\"\ncheat2_cheat_type = \"1\"\n";
    const THEIRS: &str = "cheat0_desc = \"Infinite Lives\"\ncheat0_code = \"DB000001\"\ncheat1_desc = \"Same as mine\"\ncheat1_code = \"mine0001\"\n";

    /// A roms folder with one GBA game and a database with cheats for it.
    struct Card {
        root: crate::testutil::TestDir,
        db: PathBuf,
        data: PathBuf,
        rom: PathBuf,
    }

    fn card(tag: &str) -> Card {
        let root = scratch(tag);
        let rom = root.join("roms/gba/Game (USA).gba");
        std::fs::create_dir_all(root.join("roms/gba")).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        db(&root.join("db"), "Nintendo - Game Boy Advance", &[("Game (USA).cht", THEIRS)]);
        Card { db: root.join("db"), data: root.join("data"), rom, root }
    }

    impl Card {
        fn menu(&self) -> Option<CheatMenu> {
            CheatMenu::load_in(&self.data, "gba", &self.rom, std::slice::from_ref(&self.db), false)
        }
        fn put(&self, rel: &str, body: impl AsRef<[u8]>) {
            let p = self.root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        fn names(&self) -> Vec<String> {
            self.menu().unwrap().rows().into_iter().map(|r| r.name).collect()
        }
    }

    #[test]
    fn a_cht_beside_the_game_is_listed_first_as_your_file_then_the_database_ones() {
        let c = card("own-beside");
        assert_eq!(c.names(), ["Infinite Lives", "Same as mine", "All off"], "before: the database alone");
        c.put("roms/gba/Game (USA).cht", MINE);
        let m = c.menu().unwrap();
        let rows = m.rows();
        assert_eq!(
            rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Mine: Infinite Lives [Your file]", "Mine: Full Energy [Your file]", "Infinite Lives", "All off", "1 cheat uses a format pocket-core can't apply yet"],
            "own first, marked; the database's cheat with the same code as one of mine once; the memory write is counted"
        );
        assert_eq!(m.count(), rows.len());
        assert_eq!(m.unsupported(), 1);
        assert!(rows[0].desc.contains("MINE0001"));
    }

    #[test]
    fn the_name_and_the_extension_of_the_file_may_be_in_any_case() {
        for name in ["GAME (USA).CHT", "game (usa).cht", "Game (USA).Cht"] {
            let c = card("own-case");
            c.put(&format!("roms/gba/{name}"), MINE);
            assert_eq!(c.names()[0], "Mine: Infinite Lives [Your file]", "{name}");
            assert_eq!(own_file("gba", &c.rom).unwrap().file_name().unwrap().to_str().unwrap(), name);
        }
        // The exact spelling wins over another case.
        let c = card("own-case-two");
        c.put("roms/gba/GAME (USA).cht", "cheat0_desc = \"Other\"\ncheat0_code = \"OTHER001\"\n");
        c.put("roms/gba/Game (USA).cht", MINE);
        assert_eq!(c.names()[0], "Mine: Infinite Lives [Your file]");
    }

    #[test]
    fn a_cheats_folder_is_looked_in_too_the_retroarch_way() {
        // Another game's file, and another system's folder, are not this game's.
        let c = card("own-folders");
        c.put("roms/gba/Other Game.cht", MINE);
        c.put("roms/cheats/snes/Game (USA).cht", MINE);
        c.put("roms/cheats/gba/Game (USA).txt", MINE);
        assert_eq!(c.names()[0], "Infinite Lives");
        for rel in [
            "roms/gba/cheats/Game (USA).cht",
            "roms/gba/Cheats/Game (USA).cht",
            "roms/cheats/gba/Game (USA).cht",
            "roms/Cheats/GBA/Game (USA).cht",
            "roms/cheats/mGBA/Game (USA).cht",
            "roms/cheats/Nintendo - Game Boy Advance/Game (USA).cht",
        ] {
            let c = card("own-folders-one");
            c.put(rel, MINE);
            assert_eq!(c.names()[0], "Mine: Infinite Lives [Your file]", "{rel}");
        }
        // Beside the game wins over a cheats folder.
        let c = card("own-folders-order");
        c.put("roms/cheats/gba/Game (USA).cht", "cheat0_desc = \"Far\"\ncheat0_code = \"FAR00001\"\n");
        c.put("roms/gba/Game (USA).cht", MINE);
        assert_eq!(c.names()[0], "Mine: Infinite Lives [Your file]");
    }

    #[test]
    fn a_game_without_a_database_entry_or_system_folder_still_has_its_own_file() {
        let c = card("own-nodb");
        let rom = c.root.join("roms/scummvm/Monkey.svm");
        std::fs::create_dir_all(c.root.join("roms/scummvm")).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        assert!(CheatMenu::load_in(&c.data, "scummvm", &rom, std::slice::from_ref(&c.db), false).is_none(), "nothing: no page");
        c.put("roms/scummvm/Monkey.cht", MINE);
        let m = CheatMenu::load_in(&c.data, "scummvm", &rom, std::slice::from_ref(&c.db), false).expect("a page for the player's file");
        assert_eq!(m.rows().len(), 4, "two cheats, All off, the memory-write line");
    }

    #[test]
    fn the_on_off_memory_is_the_same_as_for_the_database() {
        let c = card("own-memory");
        c.put("roms/gba/Game (USA).cht", MINE);
        let mut m = c.menu().unwrap();
        assert!(m.press(1), "my second cheat on");
        assert!(m.press(2), "the database's on");
        assert_eq!(m.rows()[1].value, "On");
        let roots = std::slice::from_ref(&c.db);
        assert_eq!(active_codes_in(&c.data, "gba", &c.rom, roots), ["MINE0002", "DB000001"], "what pocket-core hands to the core: mine first");
        assert_eq!(c.menu().unwrap().enabled(), 2, "remembered for the game");
        // The file goes: its On drops out of the page and the core gets only the database's.
        std::fs::remove_file(c.root.join("roms/gba/Game (USA).cht")).unwrap();
        assert_eq!(active_codes_in(&c.data, "gba", &c.rom, roots), ["DB000001"]);
        assert_eq!(c.menu().unwrap().enabled(), 1);
        // Back again: its names are the same, so is the memory (the database's own On is untouched).
        c.put("roms/gba/Game (USA).cht", MINE);
        assert_eq!(active_codes_in(&c.data, "gba", &c.rom, roots), ["MINE0002", "DB000001"]);
    }

    #[test]
    fn a_file_of_exactly_256_kib_is_read_one_byte_more_is_explained() {
        let c = card("own-size");
        let mut body = MINE.as_bytes().to_vec();
        body.resize(OWN_MAX as usize, b'\n');
        c.put("roms/gba/Game (USA).cht", &body);
        assert_eq!(c.names()[0], "Mine: Infinite Lives [Your file]");
        body.push(b'\n');
        c.put("roms/gba/Game (USA).cht", &body);
        let mut m = c.menu().unwrap();
        let rows = m.rows();
        assert_eq!(rows[0].name, "Your cheat file is too big");
        assert!(rows[0].desc.contains("256 KB"));
        assert_eq!(rows.len(), m.count());
        assert_eq!(rows.len(), 4, "the explanation, then the database's cheats and All off as before");
        assert!(!m.actionable(0) && m.actionable(1) && m.actionable(3) && !m.actionable(4));
        assert!(!m.press(0), "the explanation switches nothing");
        assert!(m.press(1), "the first row after it is the first cheat");
        assert_eq!(active_codes_in(&c.data, "gba", &c.rom, std::slice::from_ref(&c.db)), ["DB000001"]);
        assert!(m.press(3) && m.enabled() == 0, "All off is still All off");
    }

    #[test]
    fn a_broken_file_is_explained_on_the_page_never_a_crash_or_a_silent_gap() {
        let junk: Vec<(&str, Vec<u8>, Unusable)> = vec![
            ("empty", Vec::new(), Unusable::Empty),
            ("text", b"This is my shopping list.\nEggs\n".to_vec(), Unusable::Empty),
            ("binary", (0..=255u8).cycle().take(5000).collect(), Unusable::Empty),
            ("cut", b"cheat0_desc = \"Half a li".to_vec(), Unusable::Empty),
            ("no number", b"cheat_desc = \"x\"\ncheat_code = \"y\"\ncheatx_code = \"z\"\n".to_vec(), Unusable::Empty),
            ("rumble only", b"cheat0_desc = \"Rumble\"\ncheat0_address = \"1\"\ncheat0_value = \"2\"\ncheat0_cheat_type = \"0\"\n".to_vec(), Unusable::Empty),
            ("huge number", b"cheat99999999999999999999_desc = \"x\"\n".to_vec(), Unusable::Empty),
        ];
        for (what, body, why) in junk {
            let c = card("own-broken");
            c.put("roms/gba/Game (USA).cht", &body);
            let mut m = c.menu().unwrap_or_else(|| panic!("{what}: the page is there"));
            assert_eq!(m.rows().len(), m.count(), "{what}");
            assert_eq!(m.rows()[0].name, "Your cheat file has no cheats in it", "{what}");
            assert_eq!(read_own("gba", &c.rom).map(|o| matches!(o, Own::Unusable(u) if u == why)), Some(true), "{what}");
            assert_eq!(m.rows()[1].name, "Infinite Lives", "{what}: the database's cheats follow");
            assert!(m.press(1), "{what}");
            assert!(!m.press(99) && !m.press(0));
        }
        // A folder that is called like a cheat file, and a file in the way of the cheats folder: no file, no crash.
        let c = card("own-broken-dir");
        std::fs::create_dir_all(c.root.join("roms/gba/Game (USA).cht")).unwrap();
        c.put("roms/gba/cheats", "a file, not a folder");
        assert_eq!(c.names()[0], "Infinite Lives");
        // A link that leads nowhere is no file; a file the program may not open is explained.
        let c = card("own-broken-link");
        std::os::unix::fs::symlink("/nonexistent/x.cht", c.root.join("roms/gba/Game (USA).cht")).unwrap();
        assert_eq!(c.names()[0], "Infinite Lives", "a dangling link is no file");
        let c = card("own-broken-mode");
        c.put("roms/gba/Game (USA).cht", MINE);
        let file = c.root.join("roms/gba/Game (USA).cht");
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_err() {
            assert_eq!(c.names()[0], "Your cheat file can't be read");
            assert_eq!(c.names()[1], "Infinite Lives");
        }
        // Only the player's broken file and no database: the explanation alone, still a page.
        let c = card("own-broken-alone");
        let rom = c.root.join("roms/scummvm/x.svm");
        c.put("roms/scummvm/x.cht", "nothing");
        let m = CheatMenu::load_in(&c.data, "scummvm", &rom, &[], false).unwrap();
        assert_eq!((m.count(), m.rows()[0].name.as_str()), (1, "Your cheat file has no cheats in it"));
        assert!(!m.actionable(0));
    }

    #[test]
    fn own_file_with_invalid_utf8_and_odd_names_does_not_break_the_list() {
        let c = card("own-utf8");
        let mut body = b"cheat0_desc = \"Caf\xe9 Lives\"\ncheat0_code = \"CAFE0001\"\n".to_vec();
        body.extend_from_slice(b"\xff\xfe\x00 junk\n");
        c.put("roms/gba/Game (USA).cht", &body);
        let names = c.names();
        assert!(names[0].ends_with("Lives [Your file]"), "{names:?}");
        // A duplicate name inside the file keeps its own switch.
        c.put("roms/gba/Game (USA).cht", "cheat0_desc = \"A\"\ncheat0_code = \"A1\"\ncheat1_desc = \"A\"\ncheat1_code = \"A2\"\n");
        let mut m = c.menu().unwrap();
        assert!(m.press(1));
        assert_eq!(active_codes_in(&c.data, "gba", &c.rom, std::slice::from_ref(&c.db)), ["A2"]);
    }
}
