//! Shared file-name and disc-sheet rules; no storage enumeration or host services.

/// A sheet's text: UTF-8, else Latin-1, as Windows tools write a cue with umlauts ("Müller.bin"): the lossy reading would
/// report its file as missing.
pub(crate) fn sheet_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect())
}

pub(crate) fn sheet_references(kind: &str, text: &str) -> Vec<String> {
    let lines = text.lines().map(|l| l.trim().trim_start_matches('\u{feff}')).filter(|l| !l.is_empty());
    match kind {
        "m3u" => lines.filter(|l| !l.starts_with('#')).map(str::to_string).collect(),
        "cue" => lines
            .filter(|l| l.len() > 5 && l.is_char_boundary(5) && l[..5].eq_ignore_ascii_case("FILE "))
            .filter_map(|l| {
                let rest = l[5..].trim();
                match rest.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next().map(str::to_string),
                    // Unquoted: everything but the format word at the end ("FILE track01.bin BINARY").
                    None => rest.rsplit_once(char::is_whitespace).map(|(file, _)| file.trim().to_string()),
                }
            })
            .collect(),
        // "1 0 4 2352 track01.bin 0": the first line is the track count; the name may be quoted and hold spaces.
        "gdi" => lines
            .skip(1)
            .filter_map(|l| {
                let mut rest = l;
                for _ in 0..4 {
                    rest = rest.split_once(char::is_whitespace)?.1.trim_start();
                }
                match rest.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next().map(str::to_string),
                    None => rest.split_whitespace().next().map(str::to_string),
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Title as people say it: release tags like "(World) (Rev 1)" and "[!]" dropped, and a trailing
/// article moved to the front ("Legend of Zelda, The - Link's Awakening" → "The Legend of Zelda - …").
pub fn display_name(stem: &str) -> String {
    let stem = strip_inner_ext(stem);
    // "Legend of Zelda,The-Oracle of Ages": the article after a comma with no space, and a dash with none either.
    let glued = fix_glued_article(stem);
    let stem = glued.as_str();
    let mut out = String::new();
    let mut depth = 0;
    for ch in stem.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let name = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = split_version(strip_release_number(&name)).0.to_string();
    // A disc named by its serial ("SLES_556.73.Something"): the serial in front goes, the title stays (`disc_serial`).
    let name = crate::disc_serial::clean_stem(&name);
    // "super_mario_bros": underscores for spaces in a name that has none. A serial-only disc ("SLES_556.74") keeps them.
    let name = if name.contains('_') && !name.contains([' ', '.']) { name.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ") } else { name };
    let (head, tail) = match name.split_once(" - ") {
        Some((h, t)) => (h.to_string(), format!(" - {t}")),
        None => (name.clone(), String::new()),
    };
    for article in ["The", "A", "An", "Die", "Der", "Das"] {
        if let Some(base) = head.strip_suffix(&format!(", {article}")) {
            return format!("{article} {base}{tail}");
        }
    }
    if name.is_empty() { stem.to_string() } else { name }
}

/// The release number old scene sets put in front of a name, taken off: "0902 - MegaMan & Bass", "1432 - Harvest Moon -
/// Friends of Mineral Town" and the SNES set's "1572-Super Street Fighter 2" and "0310 NBA Jam" are the bare titles.
/// Only exactly four digits count, and only when they can't be part of the title: the number starts with a 0, or it is
/// no year (1900–2099), so "1943 - The Battle of Midway", "1942", "2048", "007 - GoldenEye", "1080 Snowboarding" and
/// "100 Bullets" stay. A number before a plain space counts only with its leading 0 ("2020 Super Baseball" stays).
fn strip_release_number(name: &str) -> &str {
    let Some(number) = name.get(..4).filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { return name };
    let rest = &name[4..];
    let leading_zero = number.starts_with('0');
    let year = (1900..=2099).contains(&number.parse::<u32>().unwrap_or(0));
    let title = if let Some(t) = rest.strip_prefix(" - ") {
        Some(t).filter(|_| leading_zero || !year)
    } else if let Some(t) = rest.strip_prefix('-') {
        // Glued ("1572-Super"): the title must start right there, not with another number or a space ("1990-1995").
        Some(t).filter(|t| t.starts_with(char::is_alphabetic) && (leading_zero || !year))
    } else if let Some(t) = rest.strip_prefix(' ') {
        Some(t).filter(|t| leading_zero && t.starts_with(char::is_alphabetic))
    } else {
        None
    };
    match title.map(str::trim_start) {
        Some(t) if t.chars().any(char::is_alphanumeric) => t,
        _ => name,
    }
}

/// Whether a file name starts with a release number [`display_name`] leaves out ("0239 Tiny Toon Adventures").
pub(crate) fn has_release_number(stem: &str) -> bool {
    strip_release_number(stem).len() != stem.len()
}

/// "Zelda,The-Oracle" → "Zelda, The - Oracle": a trailing article written without the spaces around it. Names that
/// don't have one are returned as they are (the hyphen of "Spider-Man" stays).
fn fix_glued_article(stem: &str) -> String {
    for article in ["The", "A", "An"] {
        for sep in [",", ", "] {
            let Some(at) = stem.find(&format!("{sep}{article}")).filter(|&at| at > 0) else { continue };
            let after = &stem[at + sep.len() + article.len()..];
            let glued_dash = after.starts_with('-');
            let ends_there = after.is_empty() || after.starts_with(" -") || after.starts_with(" (") || after.starts_with(" [");
            // Something must be glued, or the name is fine as it is; and the article must really end there ("Anna").
            if !(sep == "," || glued_dash) || !(glued_dash || ends_there) {
                continue;
            }
            let rest = if glued_dash { format!(" - {}", after[1..].trim_start()) } else { after.to_string() };
            return format!("{}, {article}{rest}", &stem[..at]);
        }
    }
    stem.to_string()
}

/// Small words that stay lower case in a title made by [`title_case`], unless they are its first word or the first
/// after " - " or ":".
const TITLE_SMALL_WORDS: &[&str] = &["a", "an", "and", "as", "at", "by", "for", "from", "in", "of", "on", "or", "the", "to", "vs", "with"];
/// Roman numerals, upper case in a title made by [`title_case`] ("Super Mario Land II").
const TITLE_ROMAN: &[&str] = &["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"];

/// A name for the shelf, cased when the file name had no capital letter at all: "libbet and the magic floor" is
/// "Libbet and the Magic Floor", "concentration room" is "Concentration Room". A name with any capital letter stays as
/// it is ("Super mario" is not changed), and so does a word with a digit ("sf2ce", "2x"). Only the display uses this;
/// the matching of games keeps the name as the file gives it (`display_name`).
pub fn title_case(name: &str) -> String {
    if name.chars().any(char::is_uppercase) {
        return name.to_string();
    }
    let mut words = Vec::new();
    let mut phrase_start = true;
    for token in name.split_whitespace() {
        let bare = token.trim_matches(|c: char| !c.is_alphanumeric());
        let cased = if token.chars().any(|c| c.is_ascii_digit()) {
            token.to_string()
        } else if !phrase_start && TITLE_SMALL_WORDS.contains(&bare) {
            token.to_string()
        } else if TITLE_ROMAN.contains(&bare) {
            token.to_uppercase()
        } else {
            capitalise(token)
        };
        phrase_start = token == "-" || token.ends_with(':');
        words.push(cased);
    }
    words.join(" ")
}

/// `token` with its first letter capitalised, and the first letter after each hyphen ("spider-man" → "Spider-Man").
fn capitalise(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let mut word_start = true;
    for c in token.chars() {
        if word_start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            word_start = false;
        } else {
            out.push(c);
            if c == '-' {
                word_start = true;
            } else if c.is_alphabetic() {
                word_start = false;
            }
        }
    }
    out
}

/// A version at the end of a name, the way homebrew and scene files carry it: "Pipes.v1.02" is ("Pipes",
/// Some("v1.02")). Taken off after a dot, underscore or dash ("_v1.2", "-v3"), and after a space when it has a dot
/// ("Game V1.0") or a small v ("Game v2"); "Robo V2" (a capital V and a whole number after a space) may be the title
/// and stays, and a name that is nothing but a version stays as it is.
pub fn split_version(name: &str) -> (&str, Option<&str>) {
    if let Some(bare) = bare_version(name) {
        return bare;
    }
    let Some(v) = name.rfind(['v', 'V']) else { return (name, None) };
    let number = &name[v + 1..];
    let Some(sep) = name[..v].chars().next_back() else { return (name, None) };
    // "monomyth_v1_0": a name written with underscores writes its version with them too.
    let parts: &[char] = if sep == '_' { &['.', '_'] } else { &['.'] };
    let digits_and_dots = !number.is_empty()
        && number.split(parts).all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    let taken = digits_and_dots
        && match sep {
            '.' | '_' | '-' => true,
            ' ' => number.contains('.') || name[v..].starts_with('v'),
            _ => false,
        };
    let head = name[..v].trim_end_matches([' ', '.', '_', '-']);
    if !taken || !head.chars().any(char::is_alphanumeric) {
        return (name, None);
    }
    (head, Some(&name[v..]))
}

/// A version without its v at the end, after a space: "Pokemon Ash Gray 4.5.3" is ("Pokemon Ash Gray", Some("4.5.3")).
/// Only three or more numbers with dots count; "radicalred 4.1" or "Tekken 3" may be the title and stay.
fn bare_version(name: &str) -> Option<(&str, Option<&str>)> {
    let (head, number) = name.rsplit_once(' ')?;
    let parts: Vec<&str> = number.split('.').collect();
    let version = parts.len() >= 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let head = head.trim_end_matches([' ', '-']);
    (version && head.chars().any(char::is_alphabetic)).then_some((head, Some(number)))
}

/// What `display_name` leaves out of a name, in the order it stands: the version ("v1.02") and the tags, each with
/// its brackets ("(Europe)", "[b1]"). Two games of a system with the same name get back what tells them apart
/// (`tell_apart`).
pub fn name_extras(stem: &str) -> Vec<String> {
    let stem = strip_inner_ext(stem);
    let (mut tags, mut plain) = (Vec::new(), String::new());
    let (mut depth, mut tag) = (0, String::new());
    for ch in stem.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                tag.push(ch);
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                tag.push(ch);
                if depth == 0 {
                    tags.push(std::mem::take(&mut tag));
                }
            }
            _ if depth == 0 => plain.push(ch),
            _ => tag.push(ch),
        }
    }
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: Vec<String> = split_version(&plain).1.map(str::to_string).into_iter().collect();
    out.extend(tags.into_iter().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| t.len() > 2));
    out
}

pub fn strip_inner_ext(stem: &str) -> &str {
    [".nkit", ".NKIT", ".p8", ".xiso", ".XISO"].iter().find_map(|e| stem.strip_suffix(e)).unwrap_or(stem)
}

/// `display_name`, for a name that is going to be painted (the recents, the hidden games, the gallery, the history):
/// the result is learned as a name (`i18n::learn_names`). Not for a name only compared (`gamedb`'s matching).
pub fn shelf_name(stem: &str) -> String {
    let name = title_case(&display_name(stem));
    crate::i18n::learn_names([&name]);
    name
}

/// A system pocket-ui can start, as es_systems.cfg describes it, without looking at its games.
#[derive(Clone, Debug, PartialEq)]
pub struct SysInfo {
    /// ROCKNIX id, e.g. "gba".
    pub id: String,
    /// Full name, e.g. "Game Boy Advance".
    pub name: String,
    /// The ROM folder as people see it over the share: "roms/gba".
    pub folder: String,
    /// The folder itself.
    pub path: std::path::PathBuf,
    /// File types it takes, lowercase without the dot, in es_systems order, each once.
    pub extensions: Vec<String>,
}

/// The systems an upload may go into, one folder per console sold under regional names (`region_pairs`): its main
/// folder (`megadrive`, `snes`, `nes`, `pcengine`) when the card has it, else the other one that is there (`genesis`
/// alone), else the main one, made by the upload; the one shown by the name the player chose. Another system of the
/// list stays as it is. dArkOS's second "snes" entry (`/roms/sufami`) gives way to `/roms/snes`, a folder named for the
/// console. A page offering this list never asks "Mega Drive or Genesis?" and never shows one console twice.
pub fn upload_folders<'a>(systems: impl IntoIterator<Item = &'a SysInfo>) -> Vec<SysInfo> {
    let all: Vec<&SysInfo> = systems.into_iter().collect();
    let rank = |s: &SysInfo| {
        let pair = crate::region_pairs::pair_of(&s.id).expect("asked for pairs only");
        let folder = s.path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let known = crate::region_pairs::folder_system(folder).is_some_and(|f| pair.ids.contains(&f));
        let at = pair.ids.iter().position(|id| *id == s.id).unwrap_or(usize::MAX);
        (!known, !crate::background_io::is_dir(&s.path), at != 0, at)
    };
    let mut out = Vec::with_capacity(all.len());
    for (i, s) in all.iter().enumerate() {
        let Some(pair) = crate::region_pairs::pair_of(&s.id) else {
            out.push((*s).clone());
            continue;
        };
        let best = all.iter().enumerate().filter(|(_, o)| crate::region_pairs::pair_of(&o.id).is_some_and(|p| p.key == pair.key)).min_by_key(|(j, o)| (rank(o), *j)).map(|(j, _)| j);
        if best == Some(i) {
            let mut one = (*s).clone();
            one.name = crate::region_pairs::name_of(pair).long.to_string();
            out.push(one);
        }
    }
    out
}
