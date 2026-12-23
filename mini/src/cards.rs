//! Three private scenes. Only the player may deserialize a state.
use crate::core::play::auto_resume_store;
use crate::core::resolver::Resolver;
use crate::core_rewind::{self, AutoIdentity, AutoResumeMeta};
use crate::input::Key;
use std::path::Path;

pub struct Card {
    pub id: AutoIdentity,
    pub title: String,
    pub status: &'static str,
    /// The scene's entry: its picture is read only while this card is the one shown ([`Cards::picture`]).
    meta: AutoResumeMeta,
}

/// The scenes as cards. Reading them looks at files' sizes and times only (never a whole game file, a core or a
/// state: the player checks those itself before it loads one), and holds the picture (128 x 96 RGB565, 24 KiB) of
/// the one card shown, never more: a move lets the old picture go before the new one is read.
pub struct Cards {
    pub rows: Vec<Card>,
    pub at: usize,
    store: core_rewind::AutoResumeStore,
    /// The shown card's picture and its row.
    shown: Option<(usize, Vec<u8>)>,
}

impl Cards {
    pub fn read(data: &Path, sd: &Path, builtin: bool, omit: Option<&AutoIdentity>) -> Self {
        let store = auto_resume_store(data);
        let rows = Self::rows(&store, data, sd, builtin, omit, None);
        let mut cards = Self { rows, at: 0, store, shown: None };
        cards.show();
        cards
    }

    /// The picture of `rom`'s newest scene whose card says "Last scene" and that has a picture, read alone (Home's
    /// Continue): a newer scene of the game for another core or one that no longer fits is passed over, not taken as
    /// "no picture"; the other games' pictures are not read, no game file is read whole, one picture at a time.
    pub fn scene_picture(data: &Path, sd: &Path, rom: &Path) -> Option<Vec<u8>> {
        let store = auto_resume_store(data);
        Self::rows(&store, data, sd, true, None, Some(rom)).into_iter().filter(|card| card.status == "Last scene").find_map(|card| store.preview(&card.meta))
    }

    fn rows(store: &core_rewind::AutoResumeStore, data: &Path, sd: &Path, builtin: bool, omit: Option<&AutoIdentity>, only: Option<&Path>) -> Vec<Card> {
        // The pause menu already holds the session lock.
        let _guard = if omit.is_none() {
            let Ok(lock) = crate::savecare::lock(sd, data) else { return Vec::new() };
            Some(lock)
        } else {
            None
        };
        let mut rows = Vec::new();
        let entries: Vec<AutoResumeMeta> = store.entries().unwrap_or_default().into_iter().filter(|m| only.is_none_or(|rom| m.identity.rom_path == rom)).collect();
        if !entries.is_empty() && !crate::savecare::pending(data) {
            let games = entries.iter().map(|m| m.identity.rom_path.as_path()).collect::<Vec<_>>();
            let resolver = Resolver::focused(sd, data, builtin, &games).ok();
            let resume = builtin && crate::core::Prefs::load(data).auto_resume;
            for m in entries {
                if Some(&m.identity) == omit {
                    continue;
                }
                let status = resolver.as_ref().map_or("Start", |r| status(r, store, &m, resume));
                let title = pocket_ui::disc_serial::shelf_name(m.identity.rom_path.file_stem().and_then(|s| s.to_str()).unwrap_or("?"));
                rows.push(Card { id: m.identity.clone(), title, status, meta: m });
            }
        }
        rows
    }

    /// Reads the shown card's picture, the one held before let go first.
    fn show(&mut self) {
        if self.shown.as_ref().is_some_and(|(i, _)| *i == self.at) {
            return;
        }
        self.shown = None;
        self.shown = self
            .rows
            .get(self.at)
            .filter(|c| c.status == "Last scene")
            .and_then(|c| self.store.preview(&c.meta))
            .map(|raw| (self.at, raw));
    }

    pub fn navigate(&mut self, k: Key) {
        let n = self.rows.len().max(1);
        match k {
            Key::Left | Key::Up => self.at = (self.at + n - 1) % n,
            Key::Right | Key::Down => self.at = (self.at + 1) % n,
            _ => {}
        }
        self.show();
    }

    pub fn selected(&self) -> Option<&Card> {
        self.rows.get(self.at)
    }

    /// The picture of card `i` when it is the one shown and has one (any other card: None).
    pub fn picture(&self, i: usize) -> Option<&[u8]> {
        self.shown.as_ref().filter(|(at, _)| *at == i && i == self.at).map(|(_, raw)| raw.as_slice())
    }

    /// How many pictures are held (the tests' check that it is never more than one).
    pub fn pictures_held(&self) -> usize {
        usize::from(self.shown.is_some())
    }
}

/// What starting the scene's game does now, from files' sizes and times only: "Last scene" when the scene still fits
/// the game, the core and the saves; the player checks the game, the core and the state whole before it loads one.
fn status(r: &Resolver, store: &core_rewind::AutoResumeStore, m: &AutoResumeMeta, resume: bool) -> &'static str {
    let id = &m.identity;
    let rom = &id.rom_path;
    let Ok((file, lib)) = r.library(&m.system_slug, rom) else { return "Start" };
    let Ok(paths) = r.resolve(rom, &lib) else { return "Start" };
    let state = store.state_path(m.generation, m.writer);
    if resume
        && lib == id.core_library
        && crate::core_registry::normalize_core_name(&file.to_string_lossy()) == id.core_name
        && core_rewind::size_and_mtime_ns(&file) == (id.core_size, id.core_mtime_ns)
        && std::fs::metadata(rom).is_ok_and(|f| f.is_file() && f.len() == id.rom_size)
        && crate::core::saves::vacant(&store.guard(m))
        && m.current(&paths)
        && std::fs::metadata(&state).is_ok_and(|f| f.is_file() && f.len() == id.state_size as u64)
    {
        "Last scene"
    } else if paths.srm().is_file() {
        "Save file"
    } else {
        "Start"
    }
}

pub fn pixel(raw: &[u8], x: usize, y: usize) -> u32 {
    let i = (y * 128 + x) * 2;
    let v = u16::from_le_bytes([raw[i], raw[i + 1]]) as u32;
    0xff000000 | ((v >> 11) * 255 / 31 << 16) | (((v >> 5) & 63) * 255 / 63 << 8) | (v & 31) * 255 / 31
}
