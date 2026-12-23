//! RAM-bounded background neighbor cover and spine preloader for shelf browsing.
//!
//! While the player stands on a shelf, one idle-sleeping worker thread decodes and downscales the `±3` neighbor covers
//! (and real spine photos, where present) into small label-sized `Image` buffers on the second core. The full-size PNG
//! or JPEG is dropped immediately after `cover_fit`, `ready` is strictly capped, and the worker pauses only during the
//! insert scene or case turn (never during ScreenScraper or other network tasks, which wait on the network while
//! preloading reads local box art from the SD card).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::cover_fit;
use pocket_ui::image::Image;
use pocket_ui::media;

use crate::art::Item;

/// Maximum decoded neighbor results buffered before the main thread drains them into `Art`'s bounded LRU caches.
pub const MAX_READY: usize = 6;

/// One neighbor preload job scheduled from the shelf.
#[derive(Clone, Debug)]
pub struct Job {
    pub item: Item,
    pub front_k: f32,
    pub spine_k: f32,
    pub label_w: i32,
    pub label_h: i32,
    pub need_front: bool,
    pub need_spine: bool,
    pub need_colours: bool,
}

/// Decoded, already-downscaled neighbor assets ready for `Art` to assemble into cached `Pic`s without disk I/O.
pub struct Ready {
    pub item: Item,
    pub front_k: f32,
    pub spine_k: f32,
    pub fitted: Option<Image>,
    pub colours: Option<(u32, u32)>,
    pub spine_photo: Option<Image>,
    pub has_front: bool,
    pub has_spine: bool,
    pub colours_checked: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct FlightKey {
    path: PathBuf,
    front_k: u32,
    spine_k: u32,
    need_front: bool,
    need_spine: bool,
}

impl FlightKey {
    fn of(j: &Job) -> Self {
        Self {
            path: j.item.path.clone(),
            front_k: j.front_k.to_bits(),
            spine_k: j.spine_k.to_bits(),
            need_front: j.need_front,
            need_spine: j.need_spine,
        }
    }

    /// True when this in-flight decode already covers everything `j` asks for.
    fn covers(&self, j: &Job) -> bool {
        self.path == j.item.path
            && (!j.need_front || (self.need_front && self.front_k == j.front_k.to_bits()))
            && (!j.need_spine || (self.need_spine && self.spine_k == j.spine_k.to_bits()))
    }
}

#[derive(Default)]
struct State {
    gen: u64,
    paused: bool,
    stop: bool,
    in_flight: Option<FlightKey>,
    queue: VecDeque<Job>,
    ready: VecDeque<Ready>,
}

pub struct Preloader {
    shared: Arc<(Mutex<State>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl Default for Preloader {
    fn default() -> Self {
        Self::new()
    }
}

impl Preloader {
    pub fn new() -> Self {
        Self { shared: Arc::new((Mutex::new(State::default()), Condvar::new())), worker: None }
    }

    fn ensure_worker(&mut self) {
        if self.worker.is_some() {
            return;
        }
        let shared = self.shared.clone();
        self.worker = std::thread::Builder::new().name("mini-preload".into()).spawn(move || worker_loop(shared)).ok();
    }

    /// Replaces the pending target queue with `jobs` (prioritized nearest-first). If an in-flight job is still wanted
    /// by `jobs`, keeps it running instead of discarding its decode; stale in-flight work is discarded when it finishes.
    /// Spawns the worker lazily on first non-empty queue.
    pub fn set_targets(&mut self, jobs: Vec<Job>) {
        if jobs.is_empty() {
            self.clear_queue();
            return;
        }
        self.ensure_worker();
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        let keep_in_flight = st.in_flight.as_ref().is_some_and(|f| jobs.iter().any(|j| f.covers(j)));
        if !keep_in_flight {
            st.gen = st.gen.wrapping_add(1);
        }
        st.queue.clear();
        for j in jobs {
            if keep_in_flight && st.in_flight.as_ref().is_some_and(|f| f.covers(&j)) {
                continue;
            }
            st.queue.push_back(j);
        }
        cv.notify_one();
    }

    /// Drops queued jobs without discarding already-decoded ready items.
    pub fn clear_queue(&self) {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if !st.queue.is_empty() {
            st.gen = st.gen.wrapping_add(1);
            st.queue.clear();
        }
    }

    /// Drops both queued jobs and buffered ready images immediately (before the insert scene or screen rescale).
    pub fn clear(&self) {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.gen = st.gen.wrapping_add(1);
        st.queue.clear();
        st.ready.clear();
    }

    /// Pauses or resumes decoding (paused during the insert scene and case turn, never during network workers).
    pub fn set_paused(&self, paused: bool) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if st.paused != paused {
            st.paused = paused;
            if !paused && !st.queue.is_empty() {
                cv.notify_one();
            }
        }
    }

    /// True while unpaused work is queued/in flight or decoded results are waiting to be drained into `Art`.
    pub fn busy(&self) -> bool {
        let (lock, _) = &*self.shared;
        let st = lock.lock().unwrap();
        if !st.ready.is_empty() {
            return true;
        }
        !st.paused && (st.in_flight.is_some() || !st.queue.is_empty())
    }

    /// Whether a ready result for this ROM at `front_k` is already buffered.
    pub fn has_ready_front(&self, rom: &Path, front_k: f32) -> bool {
        let kb = front_k.to_bits();
        let (lock, _) = &*self.shared;
        let st = lock.lock().unwrap();
        st.ready.iter().any(|r| r.has_front && r.item.path == rom && r.front_k.to_bits() == kb)
    }

    /// Whether a ready spine result for this ROM at `spine_k` is already buffered.
    pub fn has_ready_spine(&self, rom: &Path, spine_k: f32) -> bool {
        let kb = spine_k.to_bits();
        let (lock, _) = &*self.shared;
        let st = lock.lock().unwrap();
        st.ready.iter().any(|r| r.has_spine && r.item.path == rom && r.spine_k.to_bits() == kb)
    }

    /// Non-blocking drain of all ready decoded neighbors.
    pub fn drain(&self) -> Vec<Ready> {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if st.ready.is_empty() {
            return Vec::new();
        }
        let out: Vec<Ready> = st.ready.drain(..).collect();
        if !st.paused && !st.queue.is_empty() {
            cv.notify_one();
        }
        out
    }

    /// Waits up to `timeout_ms` for queued and in-flight work to finish (used by benchmarks and tests).
    pub fn settle(&self, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        while !st.stop && !st.paused && (!st.queue.is_empty() || st.in_flight.is_some()) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next, _) = cv.wait_timeout(st, deadline - now).unwrap();
            st = next;
        }
    }

    /// Stops the worker thread cleanly (before launching a game or exiting).
    pub fn stop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut st = lock.lock().unwrap();
            st.stop = true;
            st.queue.clear();
            st.ready.clear();
            cv.notify_all();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Preloader {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_loop(shared: Arc<(Mutex<State>, Condvar)>) {
    let (lock, cv) = &*shared;
    loop {
        let (job, gen) = {
            let mut st = lock.lock().unwrap();
            while !st.stop && (st.paused || st.queue.is_empty() || st.ready.len() >= MAX_READY) {
                st = cv.wait(st).unwrap();
            }
            if st.stop {
                return;
            }
            let Some(job) = st.queue.pop_front() else { continue };
            st.in_flight = Some(FlightKey::of(&job));
            (job, st.gen)
        };

        let ready = run_job(job);

        let mut st = lock.lock().unwrap();
        st.in_flight = None;
        if !st.stop && st.gen == gen {
            while st.ready.len() >= MAX_READY {
                st.ready.pop_front();
            }
            st.ready.push_back(ready);
        }
        cv.notify_all();
    }
}

fn run_job(job: Job) -> Ready {
    let mut fitted = None;
    let mut colours = None;
    if job.need_front || job.need_colours {
        if let Some(img) = job.item.cover.as_deref().and_then(crate::coverload::load) {
            if job.need_colours {
                colours = media::cover_colors(&img.px);
            }
            if job.need_front {
                fitted = Some(cover_fit(&img, job.label_w, job.label_h));
            }
            // Full-size decoded cover `img` drops here, leaving only the small fitted label image.
        }
    }
    let spine_photo = if job.need_spine {
        job.item.spine.as_deref().and_then(crate::coverload::load).and_then(|img| media::upright_spine(&img))
    } else {
        None
    };
    Ready {
        item: job.item,
        front_k: job.front_k,
        spine_k: job.spine_k,
        fitted,
        colours,
        spine_photo,
        has_front: job.need_front,
        has_spine: job.need_spine,
        colours_checked: job.need_front || job.need_colours,
    }
}
