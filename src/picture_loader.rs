//! Pictures decoded and scaled on a thread of their own, so that the shelf never waits for a PNG: the app asks
//! (`Loader::request`), draws what it has, and the picture arrives as an event, to be put in the image cache
//! (`app_pictures.rs`). Used for box art, in-game screenshots and title screens. One thread, one picture at a
//! time, started on the first request; the same decoder and box filter as the synchronous snapshots.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use crate::image::{self, Image};

/// A picture of a file fitted into a box: the file, the box's width and height.
pub type Key = (PathBuf, i32, i32);

/// The size a `w` x `h` picture is drawn at in a box (what `Image::fit` makes of it), known from the file's header
/// before it is decoded.
pub fn fitted(w: u32, h: u32, max_w: i32, max_h: i32) -> (i32, i32) {
    Image { w, h, px: Vec::new() }.fit(max_w, max_h)
}

/// Why a picture file is not shown. The shelf passes over it quietly; the game card says which file and what to do
/// ([`Refusal::advice`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A cover beside the games or from a gamelist larger than `max` bytes (`gamelist::COVER_MAX_BYTES`).
    TooLarge { bytes: u64, max: u64 },
    /// More pixels than this device decodes (`image::size_ok`): `w` x `h` against `max` pixels, or an edge over
    /// `image::MAX_EDGE`.
    TooManyPixels { w: u32, h: u32, max: u64 },
    /// Not a PNG or JPEG that can be read (damaged, cut short, another format under the name).
    Unreadable,
}

/// The most pixels this device decodes (`image::size_ok`).
pub fn max_pixels() -> u64 {
    if crate::device::small_memory() { image::SMALL_MEMORY_MAX_PIXELS } else { image::MAX_PIXELS }
}

/// Width and height from the file's header, without decoding the picture: a PNG's IHDR, a JPEG's frame header.
/// None for anything else or a damaged header.
pub fn header_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)?;
    let mut file = std::io::BufReader::new(crate::background_io::open(path).ok()?);
    let (w, h) = match ext.as_str() {
        "png" => {
            let mut head = [0u8; 24];
            file.read_exact(&mut head).ok()?;
            if &head[..8] != b"\x89PNG\r\n\x1a\n" || &head[12..16] != b"IHDR" {
                return None;
            }
            (u32::from_be_bytes(head[16..20].try_into().ok()?), u32::from_be_bytes(head[20..24].try_into().ok()?))
        }
        "jpg" | "jpeg" => {
            let mut decoder = jpeg_decoder::Decoder::new(file);
            decoder.read_info().ok()?;
            let info = decoder.info()?;
            (info.width as u32, info.height as u32)
        }
        _ => return None,
    };
    (w > 0 && h > 0).then_some((w, h))
}

/// Whether this device can show the picture: its header read, its size within `image::size_ok_for` (`small_memory`).
/// Its pixels are not decoded.
pub fn check_for(path: &Path, small_memory: bool) -> Result<(u32, u32), Refusal> {
    let (w, h) = header_size(path).ok_or(Refusal::Unreadable)?;
    if image::size_ok_for(w, h, small_memory) {
        Ok((w, h))
    } else {
        let max = if small_memory { image::SMALL_MEMORY_MAX_PIXELS } else { image::MAX_PIXELS };
        Err(Refusal::TooManyPixels { w, h, max })
    }
}

/// [`check_for`] on this device.
pub fn check(path: &Path) -> Result<(u32, u32), Refusal> {
    check_for(path, crate::device::small_memory())
}

/// One decimal, rounded: "4.2" for 4,194,304 pixels in millions.
fn one_decimal(x: f64) -> String {
    format!("{:.1}", (x * 10.0).round() / 10.0)
}

/// One decimal, rounded up: a file just over a limit never reads as the limit ("1.1" MB for 1,050,000 bytes).
fn one_decimal_up(x: f64) -> String {
    format!("{:.1}", (x * 10.0).ceil() / 10.0)
}

impl Refusal {
    /// What the card says, in two sentences: the file, what it is, and how to fix it ("Box.png is not shown: 3000 x
    /// 2000 pixels (6.0 MP), this device reads up to 4.2 MP. Resize it to 2508 x 1672 pixels or smaller.").
    pub fn advice(&self, file: &str) -> String {
        match *self {
            Refusal::TooLarge { bytes, .. } => format!(
                "{file} is not shown: {} MB, covers can be up to 1 MB. Save it under 1 MB, as JPEG for example.",
                one_decimal_up(bytes as f64 / (1u64 << 20) as f64)
            ),
            Refusal::TooManyPixels { w, h, max } => {
                let (fw, fh) = fit_within(w, h, max);
                format!(
                    "{file} is not shown: {w} x {h} pixels ({} MP), this device reads up to {} MP. Resize it to {fw} x {fh} pixels or smaller.",
                    one_decimal_up(w as f64 * h as f64 / 1e6),
                    one_decimal(max as f64 / 1e6)
                )
            }
            Refusal::Unreadable => format!("{file} is not shown: it can't be read. Save it again as PNG or JPEG."),
        }
    }
}

/// The largest size of the same shape within `max` pixels and `image::MAX_EDGE` a side.
pub fn fit_within(w: u32, h: u32, max: u64) -> (u32, u32) {
    let by_pixels = (max as f64 / (w as f64 * h as f64)).sqrt();
    let by_edge = image::MAX_EDGE as f64 / w.max(h) as f64;
    let f = by_pixels.min(by_edge).min(1.0);
    let (mut fw, mut fh) = (((w as f64 * f).round() as u32).max(1), ((h as f64 * f).round() as u32).max(1));
    while fw as u64 * fh as u64 > max {
        (fw, fh) = (fw.saturating_sub(1).max(1), fh.saturating_sub(1).max(1));
    }
    (fw, fh)
}

/// Pictures the loader could not show, and why (kept until the file is read well again).
static REFUSED: Mutex<Option<HashMap<PathBuf, Refusal>>> = Mutex::new(None);

/// Why the loader did not show `path` the last time it read it; None when it did, or never tried.
pub fn refused(path: &Path) -> Option<Refusal> {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(path).cloned()
}

fn note(path: &Path, why: Option<Refusal>) {
    let mut map = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    let map = map.get_or_insert_with(HashMap::new);
    match why {
        Some(why) => {
            // A card's worth of files at most: the oldest note is not worth a growing map.
            if map.len() >= 512 {
                map.clear();
            }
            map.insert(path.to_path_buf(), why);
        }
        None => {
            map.remove(path);
        }
    }
}

/// The file read and scaled to fit the box; `None` for a missing, damaged or oversized one (`image::size_ok`). Why a
/// file that is there gave nothing is kept for the card ([`refused`]).
pub fn load_fitted(key: &Key) -> Option<Image> {
    if key.1 <= 0 || key.2 <= 0 {
        return None;
    }
    let Some(img) = image::load_image_fitted(&key.0, key.1, key.2) else {
        if crate::background_io::exists(&key.0) {
            note(&key.0, Some(check(&key.0).err().unwrap_or(Refusal::Unreadable)));
        }
        return None;
    };
    note(&key.0, None);
    Some(img)
}

#[derive(Default)]
struct Queue {
    waiting: Vec<Key>,
    soon: VecDeque<Key>,
    closed: bool,
    #[cfg(test)]
    pause_waits: usize,
}

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
}

impl Drop for Loader {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.closed = true;
            cv.notify_all();
        }
    }
}

impl Loader {
    /// `done` runs on the thread for every request, with the picture or `None`. Prefetched pictures are answered the same
    /// way; the cache tells them apart (`App::picture_arrived`).
    pub fn start(done: impl Fn(Key, Option<Image>) + Send + 'static) -> Loader {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        let worker = queue.clone();
        let _ = std::thread::Builder::new().name("pictures".into()).spawn(move || {
            let _unpause = crate::background_io::on_unpause({
                let worker = worker.clone();
                move || {
                    let (lock, cv) = &*worker;
                    let _g = lock.lock();
                    cv.notify_all();
                }
            });
            loop {
                let (key, requested) = {
                    let (lock, cv) = &*worker;
                    let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if q.closed {
                            return;
                        }
                        if crate::background_io::paused() {
                            #[cfg(test)]
                            {
                                q.pause_waits += 1;
                            }
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                            continue;
                        }
                        if let Some(key) = q.waiting.pop() {
                            break (key, true);
                        }
                        if let Some(key) = q.soon.pop_front() {
                            break (key, false);
                        }
                        q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                    }
                };
                if let Some(img) = crate::background_io::job(|| load_fitted(&key)) {
                    done(key, img);
                } else if requested {
                    let (lock, _) = &*worker;
                    let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                    q.waiting.insert(0, key);
                }
            }
        });
        Loader { queue }
    }

    pub fn request(&self, key: Key) {
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.soon.retain(|k| k != &key);
        q.waiting.retain(|old| old != &key);
        q.waiting.push(key);
        cv.notify_one();
    }

    /// The pictures to decode in the background, nearest first, in place of the last window's that are not done yet.
    pub fn prefetch(&self, keys: Vec<Key>) {
        let (lock, cv) = &*self.queue;
        lock.lock().unwrap_or_else(|e| e.into_inner()).soon = keys.into();
        cv.notify_one();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn r36s_secondary_picture_loader_keeps_the_request_until_the_game_ends() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, rx) = mpsc::channel();
        let loader = Loader::start(move |key, _| { let _ = tx.send(key); });
        let key = ("queued.png".into(), 8, 8);
        crate::covers::set_game_on(true);
        loader.request(key.clone());
        let early = rx.recv_timeout(Duration::from_millis(300));
        crate::covers::set_game_on(false);
        assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
        let resumed = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(3))).unwrap();
        assert_eq!(resumed, key);
    }

    #[test]
    fn the_worker_returns_fitted_pixels_with_the_same_alpha_and_box_filter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
        ]).unwrap();
        let (tx, rx) = mpsc::channel();
        let loader = Loader::start(move |key, img| { tx.send((key, img)).unwrap(); });
        let key = (path, 1, 1);
        loader.request(key.clone());
        let (returned, img) = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).expect("cover decoded off-thread");
        assert_eq!(returned, key);
        let img = img.expect("valid cover");
        assert_eq!((img.w, img.h), (1, 1));
        assert_eq!(img.px, [0x5f5f5f]);
    }

    #[test]
    fn a_new_selection_passes_the_backlog_without_losing_older_answers() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let (tx, rx) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let loader = Loader::start(move |key, _| {
            let first = key.1 == 0;
            tx.send(key.1).unwrap();
            if first { blocked.recv().unwrap(); }
        });
        loader.request(("missing".into(), 0, 1));
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap(), 0);
        for i in 1..20 { loader.request(("missing".into(), i, 1)); }
        release.send(()).unwrap();
        let got: Vec<_> = (1..20).map(|_| rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap()).collect();
        assert_eq!(got, (1..20).rev().collect::<Vec<_>>());
    }

    #[test]
    fn the_size_known_from_the_header_is_the_size_drawn() {
        for (w, h) in [(256, 224), (640, 480), (240, 160), (1, 1), (4096, 100)] {
            let img = Image { w, h, px: vec![0; (w * h) as usize] };
            assert_eq!(fitted(w, h, 590, 250), img.fit(590, 250));
        }
    }

    /// A PNG of `w` x `h` (grey, one byte a pixel: a huge picture stays a small file).
    pub(crate) fn png(path: &Path, w: u32, h: u32) {
        let mut encoder = png::Encoder::new(std::fs::File::create(path).unwrap(), w, h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Best);
        encoder.write_header().unwrap().write_image_data(&vec![0u8; (w * h) as usize]).unwrap();
    }

    /// A player's cover beside the game never showed, and nothing said why. The three limits are told
    /// apart, with the file's own numbers and a size that fits.
    #[test]
    fn a_refused_picture_says_which_limit_it_hit_and_how_to_fix_it() {
        let dir = tempfile::tempdir().unwrap();
        let (fits, wide, broken) = (dir.path().join("fits.png"), dir.path().join("Box.png"), dir.path().join("broken.png"));
        png(&fits, 2048, 2048);
        png(&wide, 2049, 2048);
        std::fs::write(&broken, b"\x89PNG not really").unwrap();
        assert_eq!(check_for(&fits, true), Ok((2048, 2048)));
        assert_eq!(check_for(&wide, false), Ok((2049, 2048)), "the 16.7 MP limit of a 2 GB handheld");
        let refused = check_for(&wide, true).unwrap_err();
        assert_eq!(refused, Refusal::TooManyPixels { w: 2049, h: 2048, max: image::SMALL_MEMORY_MAX_PIXELS });
        assert_eq!(
            refused.advice("Box.png"),
            "Box.png is not shown: 2049 x 2048 pixels (4.2 MP), this device reads up to 4.2 MP. Resize it to 2048 x 2048 pixels or smaller."
        );
        let photo = Refusal::TooManyPixels { w: 3000, h: 2000, max: image::SMALL_MEMORY_MAX_PIXELS };
        assert_eq!(
            photo.advice("Box.png"),
            "Box.png is not shown: 3000 x 2000 pixels (6.0 MP), this device reads up to 4.2 MP. Resize it to 2508 x 1672 pixels or smaller."
        );
        assert_eq!(check_for(&broken, true), Err(Refusal::Unreadable));
        assert_eq!(Refusal::Unreadable.advice("broken.png"), "broken.png is not shown: it can't be read. Save it again as PNG or JPEG.");
        let big = Refusal::TooLarge { bytes: (1 << 20) + 1000, max: 1 << 20 };
        assert_eq!(big.advice("Box.jpg"), "Box.jpg is not shown: 1.1 MB, covers can be up to 1 MB. Save it under 1 MB, as JPEG for example.");
        // Every size suggested fits the limit and keeps the shape.
        for (w, h, max) in [(3000, 2000, image::SMALL_MEMORY_MAX_PIXELS), (8193, 10, image::MAX_PIXELS), (5000, 5000, image::MAX_PIXELS), (2049, 2048, image::SMALL_MEMORY_MAX_PIXELS)] {
            let (fw, fh) = fit_within(w, h, max);
            assert!(image::size_ok_for(fw, fh, max == image::SMALL_MEMORY_MAX_PIXELS), "{w}x{h} -> {fw}x{fh}");
            assert!(((fw as f64 / fh as f64) - (w as f64 / h as f64)).abs() < 0.01 * (w as f64 / h as f64), "{w}x{h} -> {fw}x{fh}");
        }
    }

    /// The loader's `None` keeps its reason for the card; a file read well again forgets it, a missing one has none.
    #[test]
    fn the_loader_keeps_why_a_file_that_is_there_gave_no_picture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        std::fs::write(&path, b"not a picture").unwrap();
        assert!(load_fitted(&(path.clone(), 10, 10)).is_none());
        assert_eq!(refused(&path), Some(Refusal::Unreadable));
        png(&path, 4, 4);
        assert!(load_fitted(&(path.clone(), 10, 10)).is_some());
        assert_eq!(refused(&path), None, "replaced: read anew, nothing to say");
        let gone = dir.path().join("gone.png");
        assert!(load_fitted(&(gone.clone(), 10, 10)).is_none());
        assert_eq!(refused(&gone), None, "a missing file is no refused picture");
    }

    #[test]
    fn a_missing_file_comes_back_as_none_and_a_request_is_always_answered() {
        let (tx, rx) = mpsc::channel();
        let loader = Loader::start(move |key, img| {
            let _ = tx.send((key, img.is_some()));
        });
        loader.request((PathBuf::from("/nonexistent/none.png"), 100, 100));
        let (key, got) = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).expect("answered");
        assert_eq!(key.0, PathBuf::from("/nonexistent/none.png"));
        assert!(!got);
    }

    #[test]
    fn paused_loader_parks_without_polling_and_wakes_on_unpause() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        struct ClearGame;
        impl Drop for ClearGame {
            fn drop(&mut self) { crate::covers::set_game_on(false); }
        }
        let _clear = ClearGame;
        crate::covers::set_game_on(true);

        let (tx, rx) = mpsc::channel();
        let loader = Loader::start(move |key, _| { let _ = tx.send(key); });
        let key = (PathBuf::from("parked.png"), 16, 16);
        loader.request(key.clone());

        // Stay paused longer than 2x the old 150 ms polling interval.
        assert!(matches!(rx.recv_timeout(Duration::from_millis(380)), Err(mpsc::RecvTimeoutError::Timeout)));
        let waits = loader.queue.0.lock().unwrap().pause_waits;
        assert!(
            waits <= 2,
            "loader should park on condvar instead of polling every 150 ms (saw {waits} pause waits)"
        );

        crate::covers::set_game_on(false);
        let got = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))).expect("woke on unpause");
        assert_eq!(got, key);
    }
}
