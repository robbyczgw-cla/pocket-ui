//! The cases' pictures, made with pocket-ui's own case painter (`pocket_ui::media`: the templates, the cover's colours
//! on the spine, the title read top to bottom) and kept in caches that never pass a byte budget. A cover is decoded,
//! cut to the size it is shown at and let go at once: no full-size picture stays. What a cover's colours are is kept
//! per game (8 bytes) and on the card (`colours.tsv`), so a later start paints its spines without decoding.
//!
//! The consoles' logos on Home's books ([`Logos`]) are kept apart from the games' pictures: read and made on a thread of
//! their own, in a cache of their own, and never a part of `colours.tsv`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};

use pocket_ui::cabinet_art::{cover_fit, Look, Pic};
use pocket_ui::image::Image;
use pocket_ui::media::system_spine::{self, Limits};
use pocket_ui::media::{self, Medium};
use pocket_ui::text::Text;

/// Bytes the spines may hold (a spine on the 560-line shelf is about 40 x 200 pixels, 32 KB): about forty.
pub const SPINE_BYTES: usize = 1280 << 10;
/// Bytes the case fronts may hold (one is about 200 x 200, 160 KB): holds the current case plus preloaded neighbors.
pub const FRONT_BYTES: usize = 2048 << 10;
/// Bytes the consoles' logos may hold (one on a 560-line Home is about 34 x 142 pixels, 19 KB).
pub const LOGO_BYTES: usize = 2048 << 10;
/// Logos held at most: more than the books that stand on Home at once.
pub const LOGO_COUNT: usize = 24;

/// A small cache that drops the least recently used entries once its pictures pass `budget` bytes.
pub struct Lru<K> {
    map: HashMap<K, (Rc<Pic>, u64)>,
    tick: u64,
    bytes: usize,
    budget: usize,
}

impl<K: std::hash::Hash + Eq + Clone> Lru<K> {
    pub fn new(budget: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, bytes: 0, budget }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn contains<Q>(&self, key: &Q) -> bool
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        self.map.contains_key(key)
    }

    pub fn get_hit<Q>(&mut self, key: &Q) -> Option<Rc<Pic>>
    where
        K: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        let (p, t) = self.map.get_mut(key)?;
        self.tick += 1;
        *t = self.tick;
        Some(p.clone())
    }

    /// Keeps `pic`, at most `most` of them and never over the budget: one that is over it alone is not taken. Only
    /// entries that are not `needed` make room for it, the least recently used first; without that room it is not taken.
    pub fn put_within(&mut self, key: K, pic: Pic, most: usize, needed: impl Fn(&K) -> bool) -> bool {
        let size = pic.px.len() * 4;
        if size > self.budget || most == 0 {
            return false;
        }
        self.forget(|k| *k == key);
        while self.bytes + size > self.budget || self.map.len() >= most {
            let oldest = self.map.iter().filter(|(k, _)| !needed(k)).min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone());
            let Some(oldest) = oldest else { return false };
            self.forget(|k| *k == oldest);
        }
        self.tick += 1;
        self.bytes += size;
        self.map.insert(key, (Rc::new(pic), self.tick));
        true
    }

    /// Drops the entries `gone` names.
    pub fn forget(&mut self, gone: impl Fn(&K) -> bool) {
        let bytes = &mut self.bytes;
        self.map.retain(|k, (p, _)| {
            let stays = !gone(k);
            if !stays {
                *bytes -= p.px.len() * 4;
            }
            stays
        });
    }

    pub fn get_or(&mut self, key: K, make: impl FnOnce() -> Pic) -> Rc<Pic> {
        self.tick += 1;
        if let Some((p, t)) = self.map.get_mut(&key) {
            *t = self.tick;
            return p.clone();
        }
        let p = Rc::new(make());
        self.bytes += p.px.len() * 4;
        self.map.insert(key, (p.clone(), self.tick));
        while self.bytes > self.budget && self.map.len() > 1 {
            let oldest = self.map.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone());
            let Some(k) = oldest else { break };
            if let Some((p, _)) = self.map.remove(&k) {
                self.bytes -= p.px.len() * 4;
            }
        }
        p
    }
}

/// A console's logo as a book of Home shows it: whose (`library::logo_key`), the room it has and the book's colour.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct LogoKey {
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub paper: u32,
}

#[derive(Default)]
struct LogoWork {
    /// Goes up when what was read before no longer counts; an answer from an older one is dropped.
    generation: u64,
    queue: VecDeque<LogoKey>,
    reading: Option<(u64, LogoKey)>,
    /// None: the console has no logo.
    ready: Vec<(LogoKey, Option<Pic>)>,
    running: bool,
    /// Logos looked for on the card so far.
    #[cfg(test)]
    reads: usize,
    /// The next answer is held back once it is read, and whether it is.
    #[cfg(test)]
    hold: (bool, bool),
}

/// The consoles' logos for Home's books. [`Self::get`] and [`Self::take`] only look into memory; the card is read and
/// the pictures are made on a thread that ends when nothing is left to do. A logo's file is let go before the next one is read.
pub struct Logos {
    data_dir: PathBuf,
    made: Lru<LogoKey>,
    /// Consoles without a logo: not looked for again until one comes.
    none: HashSet<LogoKey>,
    /// What was asked for last (no more than are held at once): none of it makes room for another logo.
    wanted: Vec<LogoKey>,
    work: Arc<(Mutex<LogoWork>, Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Logos {
    pub fn new(data_dir: &Path) -> Self {
        Self { data_dir: data_dir.to_path_buf(), made: Lru::new(LOGO_BYTES), none: HashSet::new(), wanted: Vec::new(), work: Default::default(), worker: None }
    }

    fn work(&self) -> std::sync::MutexGuard<'_, LogoWork> {
        self.work.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The logo, if it is made.
    pub fn get(&mut self, key: &LogoKey) -> Option<Rc<Pic>> {
        self.made.get_hit(key)
    }

    /// How many logos of `w` x `h` are held at once.
    pub fn room_for(w: i32, h: i32) -> usize {
        let size = w.max(0) as usize * h.max(0) as usize * 4;
        if size == 0 { 0 } else { (LOGO_BYTES / size).min(LOGO_COUNT) }
    }

    /// Reads those of `wanted` that are not known yet, in this order, in place of what was still to be read. All of
    /// `wanted` stays held until something else is asked for, so that asking again reads nothing.
    pub fn ask(&mut self, wanted: Vec<LogoKey>) {
        let mut work = self.work.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = work.generation;
        let known = |k: &LogoKey| {
            self.made.contains(k)
                || self.none.contains(k)
                || work.ready.iter().any(|(r, _)| r == k)
                || work.reading.as_ref().is_some_and(|(g, r)| *g == now && r == k)
        };
        let queue: VecDeque<LogoKey> = wanted.iter().filter(|k| !known(k)).cloned().collect();
        self.wanted = wanted;
        work.queue = queue;
        if work.queue.is_empty() || work.running {
            return;
        }
        work.running = true;
        drop(work);
        let (shared, data_dir) = (self.work.clone(), self.data_dir.clone());
        self.worker = std::thread::Builder::new().name("mini-logos".into()).spawn(move || read_logos(&shared, &data_dir)).ok();
        if self.worker.is_none() {
            let mut work = self.work();
            work.running = false;
            work.queue.clear();
        }
    }

    /// Takes over what was read since the last call. True when a logo came.
    pub fn take(&mut self) -> bool {
        let ready = std::mem::take(&mut self.work().ready);
        let mut came = false;
        for (key, pic) in ready {
            match pic {
                Some(pic) => came |= self.made.put_within(key, pic, LOGO_COUNT, |k| self.wanted.contains(k)),
                None => {
                    self.none.insert(key);
                }
            }
        }
        came
    }

    /// Logos are being read.
    pub fn reading(&self) -> bool {
        self.work().running
    }

    /// Logos are being read or wait to be taken.
    pub fn busy(&self) -> bool {
        let work = self.work();
        work.running || !work.ready.is_empty()
    }

    /// The console `name` got another logo: all that is known of it is dropped, also what is being read.
    pub fn forget(&mut self, name: &str) {
        self.made.forget(|k| k.name == name);
        self.none.retain(|k| k.name != name);
        let mut work = self.work();
        work.generation += 1;
        work.ready.retain(|(k, _)| k.name != name);
    }

    /// What is still to be read is not read any more (a scene begins).
    pub fn rest(&self) {
        self.work().queue.clear();
    }

    /// Everything dropped: the memory is needed.
    pub fn clear(&mut self) {
        self.made = Lru::new(LOGO_BYTES);
        self.none.clear();
        self.wanted.clear();
        let mut work = self.work();
        work.generation += 1;
        work.queue.clear();
        work.ready.clear();
    }

    #[cfg(test)]
    pub fn settle(&self) {
        let work = self.work();
        let (work, late) = self.work.1.wait_timeout_while(work, std::time::Duration::from_secs(10), |w| w.running).unwrap();
        assert!(!late.timed_out(), "the logos are read ({} to go)", work.queue.len());
    }

    #[cfg(test)]
    pub fn reads(&self) -> usize {
        self.work().reads
    }

    #[cfg(test)]
    pub fn held(&self) -> (usize, usize) {
        (self.made.len(), self.made.bytes())
    }
}

impl Drop for Logos {
    fn drop(&mut self) {
        self.rest();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn read_logos((work, done): &(Mutex<LogoWork>, Condvar), data_dir: &Path) {
    let lock = || work.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let (generation, key) = {
            let mut work = lock();
            let Some(key) = work.queue.pop_front() else {
                work.running = false;
                done.notify_all();
                break;
            };
            #[cfg(test)]
            {
                work.reads += 1;
            }
            work.reading = Some((work.generation, key.clone()));
            (work.generation, key)
        };
        // The logo as its file has it (up to 1 MiB) lives only here.
        let pic = system_spine::load(data_dir, &key.name, true, Limits::Mini).and_then(|logo| system_spine::render(&logo, key.w, key.h, key.paper));
        #[cfg(test)]
        {
            let mut work = lock();
            while work.hold.0 {
                work.hold.1 = true;
                done.notify_all();
                work = done.wait(work).unwrap();
            }
        }
        let mut work = lock();
        work.reading = None;
        if work.generation == generation {
            work.ready.push((key, pic));
        }
    }
    crate::trim_heap();
}

/// One game as the art knows it: its system, title, file and box art.
#[derive(Clone, Debug)]
pub struct Item {
    pub system: String,
    pub title: String,
    pub path: PathBuf,
    pub cover: Option<PathBuf>,
    /// A photo of the game's real spine (`library::ImgIndex::spine_path`): the card's own or ScreenScraper's.
    pub spine: Option<PathBuf>,
    /// Never started: in the shop's film (`pocket_ui::shrink_wrap`) until its first start.
    pub sealed: bool,
    /// The player's stickers on its case (`pocket_ui::case_stickers`).
    pub stickers: pocket_ui::case_stickers::CaseStickers,
    /// Wear earned by play time on a cardboard box (`patina`), baked into its pictures.
    pub patina: crate::patina::PatinaTier,
}

impl Item {
    /// What else is on the case than its cover, and whether it has box art: a picture of its own in the caches.
    fn extras(&self) -> u32 {
        self.stickers.key()
            ^ if self.sealed { 0x8000_0000 } else { 0 }
            ^ if self.cover.is_some() { 0x4000_0000 } else { 0 }
            ^ if self.spine.is_some() { 0x2000_0000 } else { 0 }
            ^ (u32::from(self.patina.bits()) << 26)
    }
}

/// A cover's two colours (`media::cover_colors`), or none: no box art, or it did not decode.
type Colours = Option<(u32, u32)>;

/// Borrowed lookup key for `Art`'s caches so cache hits allocate nothing.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct PicKey(pub PathBuf, pub u32, pub u32);

#[derive(Hash, PartialEq, Eq)]
struct PicKeyRef<'a>(&'a Path, u32, u32);

trait PicKeyLike {
    fn as_ref_key(&self) -> (&Path, u32, u32);
}

impl PicKeyLike for PicKey {
    fn as_ref_key(&self) -> (&Path, u32, u32) {
        (&self.0, self.1, self.2)
    }
}

impl PicKeyLike for PicKeyRef<'_> {
    fn as_ref_key(&self) -> (&Path, u32, u32) {
        (self.0, self.1, self.2)
    }
}

impl<'a> std::borrow::Borrow<dyn PicKeyLike + 'a> for PicKey {
    fn borrow(&self) -> &(dyn PicKeyLike + 'a) {
        self
    }
}

impl PartialEq for dyn PicKeyLike + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref_key() == other.as_ref_key()
    }
}

impl Eq for dyn PicKeyLike + '_ {}

impl std::hash::Hash for dyn PicKeyLike + '_ {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_ref_key().hash(state);
    }
}

pub struct Art {
    pub spines: Lru<PicKey>,
    pub fronts: Lru<PicKey>,
    colours: HashMap<PathBuf, Colours>,
    colours_file: Option<PathBuf>,
    /// Covers decoded so far (for the measurements).
    pub decoded: u32,
    /// Real spine photos read so far (for the measurements and tests).
    pub photos: u32,
}

impl Art {
    pub fn new(data_dir: Option<&Path>) -> Self {
        let colours_file = data_dir.map(|d| d.join("colours.tsv"));
        let mut colours = HashMap::new();
        if let Some(text) = colours_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                let mut it = line.split('\t');
                let (Some(path), Some(a), Some(b)) = (it.next(), it.next(), it.next()) else { continue };
                let c = match (u32::from_str_radix(a, 16), u32::from_str_radix(b, 16)) {
                    (Ok(a), Ok(b)) => Some((a, b)),
                    _ => None,
                };
                colours.insert(PathBuf::from(path), c);
            }
        }
        Self { spines: Lru::new(SPINE_BYTES), fronts: Lru::new(FRONT_BYTES), colours, colours_file, decoded: 0, photos: 0 }
    }

    /// Every spine and front made so far dropped (another screen size or other letters).
    pub fn forget_made(&mut self) {
        self.spines = Lru::new(SPINE_BYTES);
        self.fronts = Lru::new(FRONT_BYTES);
    }

    /// A game got its box art just now: its colours are read again from it.
    pub fn forget_colours(&mut self, rom: &Path) {
        self.colours.remove(rom);
    }

    /// Every game's colours read again from its cover (another set of covers is shown). The file goes too: it would
    /// bring the old covers' colours back at the next start.
    pub fn clear_colours(&mut self) {
        self.colours.clear();
        if let Some(f) = &self.colours_file {
            let _ = std::fs::remove_file(f);
        }
    }

    pub fn colour_entries(&self) -> usize {
        self.colours.len()
    }

    pub fn has_colours(&self, rom: &Path) -> bool {
        self.colours.contains_key(rom)
    }

    pub fn has_front(&self, item: &Item, k: f32) -> bool {
        let lookup = PicKeyRef(&item.path, k.to_bits(), item.extras());
        self.fronts.contains(&lookup as &dyn PicKeyLike)
    }

    pub fn has_spine(&self, item: &Item, k: f32) -> bool {
        let lookup = PicKeyRef(&item.path, k.to_bits(), item.extras());
        self.spines.contains(&lookup as &dyn PicKeyLike)
    }

    /// The cover itself, decoded now (the insert scene's label); not kept.
    pub fn cover_image(&mut self, item: &Item) -> Option<Image> {
        self.decode(item)
    }

    fn decode(&mut self, item: &Item) -> Option<Image> {
        let img = crate::coverload::load(item.cover.as_deref()?)?;
        self.decoded += 1;
        Some(img)
    }

    fn remember(&mut self, item: &Item, c: Colours) {
        self.colours.insert(item.path.clone(), c);
        if let Some(f) = &self.colours_file {
            use std::io::Write;
            let line = match c {
                Some((a, b)) => format!("{}\t{a:06x}\t{b:06x}\n", item.path.display()),
                None => format!("{}\t-\t-\n", item.path.display()),
            };
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
                let _ = file.write_all(line.as_bytes());
            }
        }
    }

    /// The case's look: the cover's colours (known, or read from the cover once), the system's colour without one.
    pub fn look(&mut self, item: &Item, m: Medium) -> Look {
        let colours = match self.colours.get(&item.path) {
            Some(c) => *c,
            None => {
                let c = self.decode(item).and_then(|img| media::cover_colors(&img.px));
                self.remember(item, c);
                c
            }
        };
        let stripe = pocket_ui::bezel::system_colour(&item.system);
        let look = media::case_look(&item.system, stripe, m, colours);
        if item.cover.is_none() { media::homemade(look, m) } else { look }
    }

    /// A fast uncached stand-in spine at its exact shelf size (`media::spine_pic_size`): used during deferred scroll so
    /// held movement never decodes cover or spine PNGs.
    fn spine_stand_in(&self, item: &Item, m: Medium, k: f32) -> Pic {
        let stripe = pocket_ui::bezel::system_colour(&item.system);
        let look = media::case_look(&item.system, stripe, m, self.colours.get(&item.path).copied().flatten());
        let (w, h) = media::spine_pic_size(m, k);
        let (w, h) = (w.max(6), h.max(12));
        let mut p = Pic::new(w, h, 0xff00_0000 | look.color);
        let e = 2.min(w / 3);
        let cap = (h / 7).clamp(4, h / 2);
        p.fill(e, e, w - 2 * e, cap, 0xff00_0000 | look.band);
        p.fill(0, 0, w, e, 0xff0d0a08);
        p.fill(0, h - e, w, e, 0xff0d0a08);
        p.fill(0, 0, e, h, 0xff0d0a08);
        p.fill(w - e, 0, e, h, 0xff0d0a08);
        p
    }

    /// The spine of `item`'s case at `k` times its shelf size.
    #[cfg(test)]
    pub fn spine(&mut self, text: &mut Text, item: &Item, k: f32) -> Rc<Pic> {
        self.spine_deferred(text, item, k, false).0
    }

    /// Like [`Self::spine`], but when `defer` is true avoids decoding any cover or spine photo from disk: if the spine
    /// is not cached and making it would decode an image, returns a fast uncached stand-in spine and `true` (pending).
    pub fn spine_deferred(&mut self, text: &mut Text, item: &Item, k: f32, defer: bool) -> (Rc<Pic>, bool) {
        let (kb, ex) = (k.to_bits(), item.extras());
        let lookup = PicKeyRef(&item.path, kb, ex);
        if let Some(p) = self.spines.get_hit(&lookup as &dyn PicKeyLike) {
            return (p, false);
        }
        let m = Medium::of(&item.system);
        if defer && (item.spine.is_some() || (item.cover.is_some() && !self.colours.contains_key(&item.path))) {
            return (Rc::new(self.spine_stand_in(item, m, k)), true);
        }
        // The real spine's photo, read small and stood up, then let go: only the made spine stays (in the cache).
        // When a real spine photo exists, `photo_spine` uses the neutral photo frame rather than cover colours, so
        // avoid decoding the game's full cover PNG just to extract colours that will be discarded.
        let photo = item.spine.as_deref().and_then(crate::coverload::load).and_then(|img| media::upright_spine(&img));
        let look = if photo.is_some() {
            self.photos += 1;
            self.look_known(item, m)
        } else {
            self.look(item, m)
        };
        let pic = self.build_spine(text, item, m, k, look, photo);
        (pic, false)
    }

    /// Like [`Self::spine_deferred`], optionally rotated by `lean_deg` degrees for the Lived-in shelf. Leaned spines
    /// share the same `SPINE_BYTES` LRU budget so peak memory never rises above the existing spine budget.
    pub fn spine_posed(&mut self, text: &mut Text, item: &Item, k: f32, lean_deg: i8, defer: bool) -> (Rc<Pic>, bool) {
        if lean_deg == 0 {
            return self.spine_deferred(text, item, k, defer);
        }
        let (kb, ex) = (k.to_bits(), item.extras() ^ crate::parity::lean_key_bits(lean_deg));
        let lookup = PicKeyRef(&item.path, kb, ex);
        if let Some(p) = self.spines.get_hit(&lookup as &dyn PicKeyLike) {
            return (p, false);
        }
        let (upright, pending) = self.spine_deferred(text, item, k, defer);
        if pending {
            return (Rc::new(pocket_ui::lived_in::turned(&upright, lean_deg as f32)), true);
        }
        let key = PicKey(item.path.clone(), kb, ex);
        let pic = self.spines.get_or(key, || pocket_ui::lived_in::turned(&upright, lean_deg as f32));
        (pic, false)
    }

    /// Inserts a background-preloaded spine into the cache without decoding on the main thread.
    pub fn put_preloaded_spine(&mut self, text: &mut Text, item: &Item, k: f32, photo: Option<Image>, colours: Option<(u32, u32)>, colours_checked: bool) {
        if self.has_spine(item, k) {
            return;
        }
        if !self.colours.contains_key(&item.path) && (colours.is_some() || colours_checked || item.cover.is_none()) {
            self.remember(item, colours);
        }
        let m = Medium::of(&item.system);
        let look = self.look_known(item, m);
        if photo.is_some() {
            self.photos += 1;
        }
        let _ = self.build_spine(text, item, m, k, look, photo);
    }

    fn look_known(&self, item: &Item, m: Medium) -> Look {
        let stripe = pocket_ui::bezel::system_colour(&item.system);
        let look = media::case_look(&item.system, stripe, m, self.colours.get(&item.path).copied().flatten());
        if item.cover.is_none() { media::homemade(look, m) } else { look }
    }

    fn build_spine(&mut self, text: &mut Text, item: &Item, m: Medium, k: f32, look: Look, photo: Option<Image>) -> Rc<Pic> {
        let (kb, ex) = (k.to_bits(), item.extras());
        let title = item.title.clone();
        let (sealed, stickers, seed, patina) = (item.sealed, item.stickers, crate::ui::seed(&item.path), item.patina);
        let key = PicKey(item.path.clone(), kb, ex);
        let homemade = item.cover.is_none();
        if homemade {
            text.forget_narrow();
        } else if pocket_ui::tape_label::is_loaded() {
            pocket_ui::tape_label::forget_cache();
        }
        self.spines.get_or(key, || {
            let mut p = photo.and_then(|ph| media::photo_spine(m, k, look, &ph)).unwrap_or_else(|| media::spine(text, m, k, look, &title));
            // Wear first: the stickers go on over it, never under it.
            if !sealed {
                crate::patina::apply_spine(&mut p, patina, seed);
            }
            if !stickers.is_empty() {
                let (_, label_y, _, _) = media::spine_label_rect(m, k);
                let w = p.w;
                pocket_ui::case_stickers::on_spine(text, &mut p, &stickers, (0, 0, w, label_y), seed);
            }
            if sealed {
                pocket_ui::shrink_wrap::wrap(&mut p, media::shelf_scale() * k, seed, pocket_ui::shrink_wrap::Glare::Spine);
            }
            p
        })
    }

    /// The front when it is made already (nothing is decoded).
    pub fn front_if_made(&mut self, item: &Item, k: f32) -> Option<Rc<Pic>> {
        let lookup = PicKeyRef(&item.path, k.to_bits(), item.extras());
        self.fronts.get_hit(&lookup as &dyn PicKeyLike)
    }

    /// A sharp uncached colour + typography stand-in case at its exact shelf size: draws the case colour, top system
    /// band, crisp border, and wrapped title with zero disk I/O or PNG decoding while the background worker decodes
    /// the cover.
    pub fn stand_in_titled(&self, text: &mut Text, item: &Item, k: f32) -> Pic {
        let m = Medium::of(&item.system);
        let stripe = pocket_ui::bezel::system_colour(&item.system);
        let look = media::case_look(&item.system, stripe, m, self.colours.get(&item.path).copied().flatten());
        let (w, h) = media::front_size(m, k);
        let (w, h) = (w.max(16), h.max(20));
        let mut p = Pic::new(w, h, 0xff00_0000 | look.color);
        let e = 3.min(w / 6).max(2);
        let band_h = (h / 7).clamp(8, h / 3);
        p.fill(e, e, w - 2 * e, band_h, 0xff00_0000 | look.band);
        // Subtle inner highlight line under the top band.
        if e + band_h + 2 < h - e {
            let line_col = pocket_ui::gfx::mix(look.color, look.band, 128);
            p.fill(e + 4, e + band_h + 2, (w - 2 * e - 8).max(1), 1, 0xff00_0000 | line_col);
        }
        // Dark case outer border.
        p.fill(0, 0, w, e, 0xff0d0a08);
        p.fill(0, h - e, w, e, 0xff0d0a08);
        p.fill(0, 0, e, h, 0xff0d0a08);
        p.fill(w - e, 0, e, h, 0xff0d0a08);
        // Crisp wrapped game title in high-contrast ink.
        let ink = if pocket_ui::palette::luminance(look.color) > 0.42 { 0x161411 } else { 0xf5efe6 };
        let px = ((h as f32 * 0.12).round() as u32).clamp(11, 22);
        let pad = (w / 10).clamp(6, 14);
        let max_w = (w - 2 * pad).max(12);
        let lines = text.wrap_at_most(pocket_ui::text::Face::Title, px, &item.title, max_w, 3);
        if !lines.is_empty() {
            let step = (px as i32 + 4).max(14);
            let total_h = lines.len() as i32 * step;
            let body_top = e + band_h + 6;
            let body_h = (h - e - 4 - body_top).max(step);
            let mut y = body_top + ((body_h - total_h) / 2).max(0) + px as i32 - 2;
            let mut canvas = pocket_ui::gfx::Canvas::new(&mut p.px, w as u32, h as u32);
            for line in &lines {
                let lw = text.width(pocket_ui::text::Face::Title, px, line);
                let tx = ((w - lw) / 2).max(pad);
                text.draw(&mut canvas, pocket_ui::text::Face::Title, px, tx, y, ink, line);
                y += step;
            }
            for px_v in &mut p.px {
                *px_v |= 0xff00_0000;
            }
        }
        p
    }

    /// The front of `item`'s case at `k` times its shelf size, its cover in it.
    pub fn front(&mut self, text: &mut Text, item: &Item, k: f32) -> Rc<Pic> {
        let (kb, ex) = (k.to_bits(), item.extras());
        let lookup = PicKeyRef(&item.path, kb, ex);
        if let Some(p) = self.fronts.get_hit(&lookup as &dyn PicKeyLike) {
            return p;
        }
        let img = self.decode(item);
        self.front_with_cover(text, item, k, img.as_ref())
    }

    /// Builds and caches the front using an already-decoded cover `img` (avoids decoding the cover twice on launch).
    pub fn front_with_cover(&mut self, text: &mut Text, item: &Item, k: f32, img: Option<&Image>) -> Rc<Pic> {
        let (kb, ex) = (k.to_bits(), item.extras());
        let lookup = PicKeyRef(&item.path, kb, ex);
        if let Some(p) = self.fronts.get_hit(&lookup as &dyn PicKeyLike) {
            return p;
        }
        let m = Medium::of(&item.system);
        if !self.colours.contains_key(&item.path) {
            let c = img.and_then(|i| media::cover_colors(&i.px));
            self.remember(item, c);
        }
        let (_, _, lw, lh) = media::label_rect(m, k);
        let fitted = img.map(|i| cover_fit(i, lw, lh));
        let look = self.look_known(item, m);
        self.build_front(text, item, m, k, look, fitted)
    }

    /// Inserts a background-preloaded front (already downscaled to the label rect) without decoding on the main thread.
    pub fn put_preloaded_front(&mut self, text: &mut Text, item: &Item, k: f32, fitted: Option<Image>, colours: Option<(u32, u32)>) -> Rc<Pic> {
        let (kb, ex) = (k.to_bits(), item.extras());
        let lookup = PicKeyRef(&item.path, kb, ex);
        if let Some(p) = self.fronts.get_hit(&lookup as &dyn PicKeyLike) {
            return p;
        }
        if !self.colours.contains_key(&item.path) && (colours.is_some() || fitted.is_none()) {
            self.remember(item, colours);
        }
        let m = Medium::of(&item.system);
        let look = self.look_known(item, m);
        self.build_front(text, item, m, k, look, fitted)
    }

    fn build_front(&mut self, text: &mut Text, item: &Item, m: Medium, k: f32, look: Look, fitted: Option<Image>) -> Rc<Pic> {
        let (kb, ex) = (k.to_bits(), item.extras());
        let (title, system) = (item.title.clone(), item.system.clone());
        let (sealed, stickers, seed, cover, patina) = (item.sealed, item.stickers, crate::ui::seed(&item.path), fitted.is_some(), item.patina);
        let key = PicKey(item.path.clone(), kb, ex);
        if item.cover.is_none() {
            text.forget_narrow();
        } else if pocket_ui::tape_label::is_loaded() {
            pocket_ui::tape_label::forget_cache();
        }
        self.fronts.get_or(key, || {
            let mut p = media::front(text, m, k, look, &title, fitted.as_ref(), None, &system);
            // Wear first: the stickers go on over it, never under it.
            if !sealed {
                crate::patina::apply_front(&mut p, patina, seed);
            }
            if !stickers.is_empty() {
                pocket_ui::case_stickers::on_front_of(text, &mut p, &stickers, m, k, &title, cover, None, seed);
            }
            if sealed {
                pocket_ui::shrink_wrap::wrap(&mut p, media::shelf_scale() * k, seed, pocket_ui::shrink_wrap::Glare::Front);
            }
            p
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_never_holds_more_than_its_budget() {
        let mut lru: Lru<u32> = Lru::new(100 * 4 * 3);
        for i in 0..10 {
            lru.get_or(i, || Pic::new(10, 10, 0xff00_0000));
        }
        assert!(lru.bytes() <= 100 * 4 * 3);
        assert_eq!(lru.len(), 3);
        // The newest stay.
        let mut made = false;
        lru.get_or(9, || {
            made = true;
            Pic::new(10, 10, 0)
        });
        assert!(!made);
    }

    /// A logo saved, or everything dropped, while the one before is being read: the old picture never shows, and the next
    /// look finds the new one.
    #[test]
    fn a_logo_read_before_another_came_is_not_kept() {
        let d = std::env::temp_dir().join(format!("mini-logo-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = system_spine::own_path(&d, "gba");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let save = |rgb: [u8; 3]| {
            let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), 60, 20);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&rgb.repeat(60 * 20)).unwrap();
        };
        let key = LogoKey { name: "gba".into(), w: 34, h: 142, paper: 0x202020 };
        for (all, asked_meanwhile) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut logos = Logos::new(&d);
            save([255, 80, 80]);
            logos.work().hold.0 = true;
            logos.ask(vec![key.clone()]);
            let held = logos.work.1.wait_timeout_while(logos.work(), std::time::Duration::from_secs(10), |w| !w.hold.1).unwrap();
            assert!(!held.1.timed_out());
            drop(held);
            save([80, 255, 80]);
            if all { logos.clear() } else { logos.forget("gba") }
            if asked_meanwhile {
                logos.ask(vec![key.clone()]);
            }
            logos.work().hold.0 = false;
            logos.work.1.notify_all();
            logos.settle();
            logos.ask(vec![key.clone()]);
            logos.settle();
            assert!(logos.take());
            assert_eq!(logos.reads(), 2, "the new one is read");
            let logo = logos.get(&key).unwrap();
            assert_eq!(logo.px[(71 * 34 + 17) as usize], 0xff50_ff50, "the new one shows");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The logos' cache: a picture over the whole budget is not taken and pushes nothing out, and neither the count nor
    /// the bytes are passed.
    #[test]
    fn logos_are_held_within_their_count_and_their_bytes() {
        let side = |bytes: usize| (bytes / 4) as i32;
        let mut lru: Lru<u32> = Lru::new(LOGO_BYTES);
        for i in 0..40 {
            assert!(lru.put_within(i, Pic::new(34, 142, 0), LOGO_COUNT, |_| false));
        }
        assert_eq!(lru.len(), LOGO_COUNT);
        assert!(lru.contains(&39) && !lru.contains(&0), "the newest stay");
        assert!(!lru.put_within(99, Pic::new(side(LOGO_BYTES) + 1, 1, 0), LOGO_COUNT, |_| false));
        assert!(lru.len() == LOGO_COUNT && !lru.contains(&99), "one too large alone changes nothing");
        for i in 100..106 {
            assert!(lru.put_within(i, Pic::new(side(LOGO_BYTES) / 3, 1, 0), LOGO_COUNT, |_| false));
            assert!(lru.bytes() <= LOGO_BYTES, "{} bytes", lru.bytes());
        }
        assert_eq!(lru.len(), 3);
        // What is needed stays, whatever was used last; with nothing else to give up the new one is not taken.
        assert!(lru.put_within(106, Pic::new(side(LOGO_BYTES) / 3, 1, 0), LOGO_COUNT, |k| *k == 103));
        assert!(lru.contains(&103) && !lru.contains(&104));
        assert!(!lru.put_within(107, Pic::new(side(LOGO_BYTES) / 3, 1, 0), LOGO_COUNT, |_| true));
        assert!(lru.contains(&103) && lru.contains(&105) && lru.contains(&106));
        // The same one again counts once.
        assert!(lru.put_within(105, Pic::new(10, 10, 0), LOGO_COUNT, |_| false));
        let third = side(LOGO_BYTES) as usize / 3 * 4;
        assert_eq!((lru.len(), lru.bytes()), (3, 2 * third + 400));
    }
}
