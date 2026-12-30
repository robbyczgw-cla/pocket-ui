//! What an import has to know about a game's moments (`save_import`): which of the phone's old files are protected, which
//! names in the new folder protect as well, and which files the import may replace.

use super::*;
use std::ffi::OsString;

/// The cores that keep this console's moments apart from the others', each in `.cores/<name>/` (`slots::base_for_core`).
pub fn cores(system: &str) -> &'static [&'static str] {
    match system {
        "gba" | "gbah" | "gbav" => &[crate::armgba::CORE, crate::armgba::GBA_DS_CORE],
        "nds" => &["dsperate"],
        "psx" => &[crate::frozen_phone::SWANSTATION_CORE],
        "dreamcast" => &["nodosumi"],
        s if crate::armgba::is_system(s) => &[crate::armgba::CORE],
        _ => &[],
    }
}

/// The game a states folder is for, as the library knows it. A file in that folder is the game's only when this says so: any
/// other one may be somebody else's, whatever it is called, and isn't touched.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Whose {
    pub system: String,
    /// The name the player gives its files (`softpatch::save_stem`).
    pub stem: String,
}

impl Whose {
    /// Whether pocket-ui keeps this game's moments in `folder`, a path below its states folder: that folder itself, and the
    /// ones of the cores that play its console.
    pub fn has_place(&self, folder: &Path) -> bool {
        folder.as_os_str().is_empty() || folder.strip_prefix(".cores").is_ok_and(|core| cores(&self.system).iter().any(|c| core == Path::new(c)))
    }

    /// Whether the names that start with `base` are this game's: its own name or one of its patched editions, in its places.
    fn has(&self, base: &Path) -> bool {
        let name = base.file_name().and_then(|n| n.to_str());
        base.parent().is_some_and(|p| self.has_place(p)) && name.is_some_and(|n| n == self.stem || crate::softpatch::is_patch_save_stem(n, &self.stem))
    }

    /// The base of this game that the private file at `path` was made for. Its name tells that only to who knows the names it
    /// can be of: the game's own, and those of its editions among `names`.
    fn base_of_private(&self, path: &Path, names: &[PathBuf]) -> Option<PathBuf> {
        let family = family_of(path.file_name()?);
        let own = path.with_file_name(&self.stem);
        std::iter::once(own)
            .chain(names.iter().filter(|n| n.parent() == path.parent()).filter_map(|n| state_base(n)))
            .find(|base| self.has(base) && slots::auto_path(base).file_name().is_some_and(|n| family_of(n) == family))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Auto,
    Prev,
    /// Left by a start or an exit, of an older version, or a whole moment under a private name.
    Left,
    Kept,
}

/// A file of the phone's old folder that must not go without a copy.
#[derive(Debug)]
pub struct Original {
    pub role: Role,
    /// The game's base below its states folder.
    pub base: PathBuf,
    pub packed: bool,
    pub content: Content,
    /// Only a kept name is as good. Else Previous quit counts as well.
    pub protected: bool,
    /// The name its picture has, if it can have one.
    pub picture: Option<PathBuf>,
}

/// A family name's parts: base, whether the format is the packed one, and what follows.
fn parts(path: &Path) -> Option<(PathBuf, bool, Vec<u8>)> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    const AUTO: &[u8] = b".pstate.auto";
    let name = path.file_name()?.as_bytes();
    let at = name.windows(AUTO.len()).rposition(|w| w == AUTO)?;
    let rest = &name[at + AUTO.len()..];
    let packed = rest.starts_with(b".z");
    Some((path.with_file_name(OsString::from_vec(name[..at].to_vec())), packed, rest.strip_prefix(b".z").unwrap_or(rest).to_vec()))
}

pub fn is_packed(path: &Path) -> bool {
    super::is_packed(path)
}

/// The base of the game a moment's name belongs to.
pub fn base_of(path: &Path) -> Option<PathBuf> {
    parts(path).map(|(base, ..)| base)
}

/// What `path` below `dir` is, read whole. `names`: everything known of the game's folders, old and new, which is where a
/// private file's edition is found. None for everything that is no moment of this game, or not a whole one under a private
/// name.
pub fn original(dir: &Path, path: &Path, names: &[PathBuf], whose: &Whose) -> io::Result<Option<Original>> {
    if !path.parent().is_some_and(|p| whose.has_place(p)) {
        return Ok(None);
    }
    let whole = dir.join(path);
    let private = match kind_of(path) {
        Some(Kind::Mark) => return Ok(None),
        Some(_) => true,
        None if !is_guarded(path) => return Ok(None),
        None => false,
    };
    let named = if private { None } else { parts(path) };
    if named.as_ref().is_some_and(|(base, _, rest)| rest == b".held" || !whose.has(base)) {
        return Ok(None);
    }
    let file = own(&whole)?;
    // Another program's file may be larger than any moment. It is compared all the same.
    let (bytes, content) = if file.ident()?.len() > MAX_FILE as u64 { (Vec::new(), file.content()?) } else { file.read(MAX_FILE as u64)? };
    let known = Known::of(&bytes).is_ok();
    if private {
        let base = whose.base_of_private(path, names).filter(|_| known);
        return Ok(base.map(|base| Original { role: Role::Left, base, packed: true, content, protected: true, picture: None }));
    }
    let Some((base, packed, rest)) = named else { return Ok(None) };
    let role = match rest.as_slice() {
        b"" => Role::Auto,
        b".prev" => Role::Prev,
        r if r.starts_with(b".kept") => Role::Kept,
        _ => Role::Left,
    };
    let protected = match role {
        Role::Auto => !packed || !known || Family::of(&dir.join(&base)).unsettled(),
        Role::Prev => !packed || !known,
        Role::Left | Role::Kept => true,
    };
    Ok(Some(Original { role, base, packed, content, protected, picture: picture_of(path) }))
}

/// The base a state's name begins with, for any of the names a game's states have.
fn state_base(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let name = path.file_name()?.as_bytes();
    let at = name.windows(7).rposition(|w| w == b".pstate")?;
    Some(path.with_file_name(OsString::from_vec(name[..at].to_vec())))
}

/// Whether a moment of `base` may count on the name `to`: it is the same game's under the same core, says the same format,
/// and protects as much. Previous quit makes way for the next one, so it is enough only for what isn't `protected`.
pub fn admits(to: &Path, base: &Path, packed: bool, protected: bool) -> bool {
    is_guarded(to) && kind_of(to).is_none()
        && parts(to).is_some_and(|(b, p, rest)| b == base && p == packed && (rest.starts_with(b".kept") || (!protected && packed && rest == b".prev")))
}

/// The names in the new folder that a moment of `base` may count on, those that are there. Strict.
pub fn covering(base: &Path, packed: bool, protected: bool) -> io::Result<Vec<PathBuf>> {
    let family = Family::of(base);
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(family.dir()) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
    };
    for e in entries {
        let path = e?.path();
        if admits(&path, base, packed, protected) {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

pub fn kept_names(base: &Path, packed: bool) -> impl Iterator<Item = PathBuf> {
    let auto = Family::of(base).name(packed, Place::Auto);
    (0..KEPT_NAMES).map(move |n| with(&auto, &format!(".kept{n}")))
}

/// The picture of the kept moment at `to`.
pub fn picture_for(to: &Path) -> PathBuf {
    slots::preview_path(to)
}

/// Whether the player's answer covers the file at `path` below a game's states folder `dir`: slots, "Before load" and the
/// earlier states with their pictures, in one of the folders and under exactly the names pocket-ui gives this game, and a mark
/// that holds what ours holds. Everything else may be somebody else's. A guarded moment's picture is no part of this: it goes
/// only with its moment. `names`: as for [`original`].
pub fn is_replaceable(dir: &Path, path: &Path, names: impl FnOnce() -> io::Result<Vec<PathBuf>>, whose: &Whose) -> io::Result<bool> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    if !path.parent().is_some_and(|p| whose.has_place(p)) {
        return Ok(false);
    }
    let whole = dir.join(path);
    let is_the_mark = || own(&whole).and_then(|own| is_mark(&own));
    if kind_of(path) == Some(Kind::Mark) {
        return Ok(whose.base_of_private(path, &names()?).is_some() && is_the_mark()?);
    }
    if let Some((base, _, rest)) = parts(path) {
        if rest == b".held" && is_guarded(path) {
            return Ok(whose.has(&base) && is_the_mark()?);
        }
        if rest == b".battery-unsaved" {
            return Ok(whose.has(&base) && std::fs::symlink_metadata(whole)?.len() == 0);
        }
    }
    let bytes = path.as_os_str().as_bytes();
    let state = bytes.strip_suffix(b".png").map_or_else(|| path.to_path_buf(), |b| PathBuf::from(OsString::from_vec(b.to_vec())));
    let Some(base) = state_base(&state).filter(|b| whose.has(b)) else { return Ok(false) };
    Ok((0..slots::SLOTS).any(|n| slots::state_path(&base, n) == state)
        || slots::undo_path(&base) == state
        || crate::timeline::Name::all().any(|n| crate::timeline::path(&base, n) == state))
}
