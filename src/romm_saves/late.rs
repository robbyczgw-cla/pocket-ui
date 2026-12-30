//! Uploads this Pocket sent and never got a clear answer for, once another save took their place here. Such a request can
//! still reach RomM later, and RomM 5.4 then puts the old bytes on top of the slot. Taking them down as "changed there"
//! would replace newer play with an older save of this very Pocket, so the sync asks instead ([`super::Why::LateUpload`]).
//!
//! `<data>/romm/late/<account and game>.json` lies outside the book: it outlives unpairing, and pairing the same account
//! again finds it, also under a new device id. Nothing in it runs out. A book that couldn't hand its uploads over lies
//! beside it as `book-<n>.json` and is read with it; one that can't be read says that something is missing
//! ([`Late::lost`]).

use super::*;

const DIR: &str = "late";

/// One file changes at a time (a wake pass doesn't hold [`ONE`] during its requests).
static FILES: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Late {
    #[serde(default)]
    prints: Vec<Post>,
    /// An upload may be missing here: a file of these, or a book, couldn't be read.
    #[serde(default)]
    pub(super) lost: bool,
}

fn dir(data_dir: &Path) -> PathBuf {
    crate::romm::dir(data_dir).join(DIR)
}

fn account_word(server: &str, user: &str) -> String {
    format!("{}\n{user}", crate::romm::normalize_server(server).unwrap_or_else(|_| server.to_string()))
}

/// The account a sync with `server` runs for: server and user, as the book names its owner.
pub(super) fn owner(data_dir: &Path, server: &str) -> String {
    let word = account_word(server, "");
    let user = crate::romm::account(data_dir).filter(|a| account_word(&a.server, "") == word).map(|a| a.user).unwrap_or_default();
    account_word(server, &user)
}

/// Whose book these bytes are, when they say so.
fn owner_in(book: &serde_json::Value) -> Option<String> {
    let o = book.get("owner")?;
    Some(account_word(o.get("server")?.as_str()?, o.get("user")?.as_str()?))
}

/// Whether the book in `bytes` is another account's than the one paired now.
pub(super) fn is_foreign(data_dir: &Path, book: &serde_json::Value) -> bool {
    owner_in(book).is_some_and(|o| crate::romm::account(data_dir).is_none_or(|a| account_word(&a.server, &a.user) != o))
}

fn file(data_dir: &Path, owner: &str, rom_id: u64) -> PathBuf {
    dir(data_dir).join(format!("{}.json", &crate::md5::hex(format!("{owner}\n{rom_id}").as_bytes())[..16]))
}

impl Late {
    /// Err: the card doesn't answer, and nothing may be decided without it.
    pub(super) fn load(data_dir: &Path, owner: &str, rom_id: u64) -> Result<Late, String> {
        let mut late = match std::fs::read(file(data_dir, owner, rom_id)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Late { prints: Vec::new(), lost: true }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Late::default(),
            Err(e) => return Err(e.to_string()),
        };
        let entries = match std::fs::read_dir(dir(data_dir)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(late),
            Err(e) => return Err(e.to_string()),
        };
        for e in entries {
            let e = e.map_err(|e| e.to_string())?;
            if !e.file_name().to_str().is_some_and(|n| n.starts_with("book-")) {
                continue;
            }
            let bytes = std::fs::read(e.path()).map_err(|e| e.to_string())?;
            let read = serde_json::from_slice::<serde_json::Value>(&bytes).and_then(|v| Ok((owner_in(&v), serde_json::from_value::<Book>(v)?)));
            match read {
                // A book from before accounts were named in it can be anybody's.
                Ok((whose, book)) if whose.as_deref().is_none_or(|w| w == owner) => {
                    if let Some(b) = book.games.get(&rom_id) {
                        late.take_in(&b.open_posts());
                    }
                }
                Ok(_) => {}
                Err(_) => late.lost = true,
            }
        }
        Ok(late)
    }

    pub(super) fn take_in(&mut self, posts: &[Post]) {
        for p in posts {
            if !self.prints.contains(p) {
                self.prints.push(p.clone());
            }
        }
    }

    /// Whether RomM's version `s` is one of these uploads (`me`: this Pocket's device id now). A device that isn't known on
    /// either side is no other device.
    pub(super) fn is_one(&self, s: &ServerSave, me: Option<&str>) -> bool {
        let device = s.device.as_deref();
        self.prints.iter().any(|p| s.md5.as_deref() == Some(p.md5.as_str()) && (device.is_none() || p.device.is_none() || device == me || device == p.device.as_deref()))
    }

    /// Whether RomM's version `s` can have come from this Pocket (`me`: its device id now). No device is no answer.
    pub(super) fn can_be_ours(&self, s: &ServerSave, me: Option<&str>) -> bool {
        s.device.as_deref().is_none_or(|d| Some(d) == me || self.prints.iter().any(|p| p.device.as_deref() == Some(d)))
    }
}

/// Whether a book of this account, or one that doesn't say whose it is, was laid aside because it couldn't be made out. What
/// can't be looked at may be one.
pub(super) fn has_damaged_book(data_dir: &Path) -> bool {
    let entries = match std::fs::read_dir(dir(data_dir)) {
        Ok(entries) => entries,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    for e in entries {
        let Ok(e) = e else { return true };
        if !e.file_name().to_str().is_some_and(|n| n.starts_with("book-")) {
            continue;
        }
        let Ok(bytes) = std::fs::read(e.path()) else { return true };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return true };
        if !is_foreign(data_dir, &value) && serde_json::from_value::<Book>(value).is_err() {
            return true;
        }
    }
    false
}

/// Notes these uploads for good. Err: not certainly on the card, so nothing may take their place yet.
pub(super) fn add(data_dir: &Path, owner: &str, rom_id: u64, posts: &[Post]) -> Result<(), String> {
    if posts.is_empty() {
        return Ok(());
    }
    let _files = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let mut late = Late::load(data_dir, owner, rom_id)?;
    late.take_in(posts);
    write_sure(&file(data_dir, owner, rom_id), &serde_json::to_vec(&late).map_err(|e| e.to_string())?)
}

/// The book goes (unpaired, another account's, unreadable): its open uploads are noted first. When that fails, the book
/// itself is laid aside, which needs no room on the card.
pub(super) fn retire_book(data_dir: &Path) {
    let path = Book::path(data_dir);
    let Ok(bytes) = std::fs::read(&path) else { return };
    let noted = || -> Option<()> {
        let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let whose = owner_in(&value).or_else(|| crate::romm::account(data_dir).map(|a| account_word(&a.server, &a.user)));
        let book: Book = serde_json::from_value(value).ok()?;
        for (rom_id, b) in book.games.iter().filter(|(_, b)| !b.uploading.is_empty()) {
            add(data_dir, whose.as_deref()?, *rom_id, &b.open_posts()).ok()?;
        }
        Some(())
    };
    if noted().is_some() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    let dir = dir(data_dir);
    let _ = std::fs::create_dir_all(&dir);
    for n in 0..10_000 {
        match crate::fsutil::rename_no_replace(&path, &dir.join(format!("book-{n}.json"))) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            other => {
                if let Err(e) = other {
                    eprintln!("romm: the save book couldn't be laid aside: {e}");
                }
                break;
            }
        }
    }
}
