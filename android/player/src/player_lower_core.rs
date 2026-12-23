//! JNI-free core for Android dual-screen lower rendering (`player_lower.rs`, `player_dual.rs`):
//! 1. `PictureSlot`: reusable pixel buffer pool for the companion deck (eliminates repeated 8.3 MiB heap allocations).
//! 2. `CompanionWorker` + `CompanionState`: offloads disk slot/trophy polling and full-resolution `companion_deck::paint`
//!    onto a dedicated background worker thread with dirty-flag gating (zero disk I/O, zero buffer alloc, zero CPU paint
//!    on the game GL thread).
//! 3. `LowerPresentTracker`: guards `present_lower` on dual-screen DS/3DS/GBA games against redundant 120 Hz redraws
//!    whenever `emulated_ticks == 0` (or a duplicate frame arrived) and no picture/layout/shader/surface state changed.

use super::ui::{
    achievements::snapshot::{Snapshot, State as TrophyState},
    companion_deck::{self as deck, Model, Page, Reading, SlotCard, Trophies, SLOTS},
    ds_dual::Half,
    gfx::Canvas,
    lower_deck::slot_fingerprint,
    palette,
    picture_fx::PtStrength,
    scaled_layout,
    text::Text,
    type_scale::{self, TextSize},
    video_program::Variant,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(test)]
use std::thread::ThreadId;

/// How often the slots' files and the achievements' list are checked while the companion deck is shown.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How long a button's status line stays visible under the slots.
pub const SAID_FOR: Duration = Duration::from_secs(5);

/// A painted companion-deck frame ready for Java's reader thread.
pub struct PictureFrame {
    pub width: u32,
    pub height: u32,
    pub generation: u64,
    pub pixels: Vec<u32>,
}

/// Shared picture handoff + reusable pixel buffer pool between the companion worker thread and Java's reader thread.
/// In steady state (one paint -> one JNI copy -> `recycle`), the pixel `Vec<u32>` is reused in-place with zero heap
/// reallocations.
#[derive(Default)]
pub struct PictureSlot {
    pending: Option<PictureFrame>,
    spare: Vec<u32>,
}

impl PictureSlot {
    /// Checks out a pixel buffer of `len` pixels, reusing `spare` capacity whenever large enough.
    pub fn take_spare(&mut self, len: usize) -> Vec<u32> {
        let mut buf = std::mem::take(&mut self.spare);
        buf.resize(len, 0);
        buf
    }

    /// Publishes a newly painted frame, recycling any unconsumed older frame's pixel buffer into `spare`.
    pub fn publish(&mut self, frame: PictureFrame) {
        if let Some(old) = self.pending.replace(frame) {
            self.recycle(old.pixels);
        }
    }

    /// Takes the latest painted frame for JNI transfer. Call [`Self::recycle`] once the copy finishes.
    pub fn take_pending(&mut self) -> Option<PictureFrame> {
        self.pending.take()
    }

    /// Returns a pixel buffer to the pool while preserving its allocated capacity for the next paint.
    pub fn recycle(&mut self, mut buf: Vec<u32>) {
        buf.clear();
        if buf.capacity() >= self.spare.capacity() {
            self.spare = buf;
        }
    }

    /// Drops both any pending picture and the cached spare buffer (frees the 8+ MiB buffer on close).
    pub fn clear(&mut self) {
        self.pending = None;
        self.spare = Vec::new();
    }

    #[cfg(test)]
    pub fn spare_capacity(&self) -> usize {
        self.spare.capacity()
    }
}

/// Thread-local look/scale settings snapshotted on the GL thread and applied on the companion worker thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookSnapshot {
    pub text_size: TextSize,
    pub system_scale: f32,
    pub palette_blend: u8,
    pub effective_ppi: Option<f32>,
}

impl LookSnapshot {
    pub fn capture(panel_ppi: Option<f32>) -> Self {
        Self {
            text_size: type_scale::get(),
            system_scale: type_scale::system_scale(),
            palette_blend: palette::pal().t,
            effective_ppi: panel_ppi.or_else(type_scale::android_ppi),
        }
    }
}

/// Lightweight UI-side companion model fields passed from the GL thread to the worker without cloning slot PNGs.
#[derive(Clone, Debug)]
struct UiModelFields {
    page: Page,
    title: String,
    fast_forward: bool,
    muted: bool,
    no_states: Option<String>,
    armed: Option<deck::Armed>,
    message: String,
    reading: Option<Reading>,
    trophy_top: usize,
    reset_print: bool,
}

/// Coalesced job sent from the GL thread to the companion worker thread.
struct WorkRequest {
    epoch: u64,
    ui: UiModelFields,
    base: PathBuf,
    trophies_file: Option<(PathBuf, PathBuf)>,
    size: (u32, u32),
    ppi: Option<f32>,
    dpi: f32,
    look: LookSnapshot,
    now_ms: u64,
    check_disk: bool,
    force_paint: bool,
}

impl WorkRequest {
    /// Merges a newer request into an older unstarted request, preserving `check_disk`, `force_paint`,
    /// and `reset_print` flags so no state transition or disk poll is lost.
    fn merge_newer(&mut self, newer: WorkRequest) {
        let check_disk = self.check_disk || newer.check_disk;
        let force_paint = self.force_paint || newer.force_paint;
        let reset_print = self.ui.reset_print || newer.ui.reset_print;
        *self = newer;
        self.check_disk = check_disk;
        self.force_paint = force_paint;
        self.ui.reset_print = reset_print;
    }
}

/// Complete tap state for one picture. A later paint can replace any unconsumed picture
/// without depending on its deltas. The model shares its preview pixels with the worker.
struct CompletedRender {
    epoch: u64,
    layout: deck::Layout,
    painted: u64,
    model: Model,
    #[cfg(test)]
    worker_thread: ThreadId,
}

struct WorkerQueue {
    pending: Option<WorkRequest>,
    in_flight: bool,
    shutdown: bool,
    /// Monotonically incremented each time the worker finishes processing a job (even when skipped as clean).
    processed_jobs: u64,
}

struct WorkerShared {
    queue: Mutex<WorkerQueue>,
    wake: Condvar,
    completed: Mutex<Option<CompletedRender>>,
    has_completed: AtomicBool,
    paint_count: AtomicU64,
}

/// Dedicated background thread (`pocket-companion`) that handles slot/trophy disk checks and CPU deck rendering.
pub struct CompanionWorker {
    shared: Arc<WorkerShared>,
    handle: Option<JoinHandle<()>>,
}

impl CompanionWorker {
    pub fn spawn(pictures: Arc<Mutex<PictureSlot>>, generation: Arc<AtomicU64>) -> Self {
        let shared = Arc::new(WorkerShared {
            queue: Mutex::new(WorkerQueue { pending: None, in_flight: false, shutdown: false, processed_jobs: 0 }),
            wake: Condvar::new(),
            completed: Mutex::new(None),
            has_completed: AtomicBool::new(false),
            paint_count: AtomicU64::new(0),
        });
        let worker_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("pocket-companion".into())
            .spawn(move || worker_loop(worker_shared, pictures, generation))
            .ok();
        Self { shared, handle }
    }

    fn enqueue(&self, req: WorkRequest) {
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        if q.shutdown {
            return;
        }
        match q.pending.as_mut() {
            Some(existing) => existing.merge_newer(req),
            None => q.pending = Some(req),
        }
        self.shared.wake.notify_one();
    }

    fn take_completed(&self) -> Option<CompletedRender> {
        if !self.shared.has_completed.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.shared.completed.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    #[cfg(test)]
    pub fn paint_count(&self) -> u64 {
        self.shared.paint_count.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn wait_idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        while (q.pending.is_some() || q.in_flight) && !q.shutdown {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, timeout) = self.shared.wake.wait_timeout(q, rem).unwrap_or_else(|e| e.into_inner());
            q = guard;
            if timeout.timed_out() {
                break;
            }
        }
    }
}

impl Drop for CompanionWorker {
    fn drop(&mut self) {
        {
            let mut q = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.shutdown = true;
            q.pending = None;
            self.shared.wake.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(shared: Arc<WorkerShared>, pictures: Arc<Mutex<PictureSlot>>, generation: Arc<AtomicU64>) {
    let mut text: Option<Text> = None;
    let mut cached_print: Option<u64> = None;
    let mut cached_slots: [SlotCard; SLOTS] = Default::default();
    let mut list_stamp: Option<SystemTime> = None;
    let mut cached_trophies: Option<Trophies> = None;
    let mut last_trophies_file: Option<PathBuf> = None;

    loop {
        let req = {
            let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(req) = q.pending.take() {
                    q.in_flight = true;
                    break req;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };

        if req.ui.reset_print {
            cached_print = None;
        }

        let mut dirty = req.force_paint;

        if req.check_disk {
            let print = slot_fingerprint(&req.base);
            if cached_print != Some(print) {
                cached_print = Some(print);
                cached_slots = deck::read_slots(&req.base);
                dirty = true;
            }
            if req.trophies_file.is_none() && cached_trophies.take().is_some() {
                list_stamp = None;
                last_trophies_file = None;
                dirty = true;
            }
            if let Some((file, rom)) = &req.trophies_file {
                if last_trophies_file.as_ref() != Some(file) {
                    last_trophies_file = Some(file.clone());
                    list_stamp = None;
                }
                let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
                if stamp != list_stamp || cached_trophies.is_none() {
                    list_stamp = stamp;
                    let list = Snapshot::read(file, rom)
                        .unwrap_or(Snapshot { state: TrophyState::Loading, ..Default::default() });
                    cached_trophies = Some(Trophies::Live(list));
                    dirty = true;
                }
            }
        }

        let (w, h) = req.size;
        if dirty && w > 0 && h > 0 {
            // Check shutdown before spending CPU time on a full-panel software paint.
            let shutting_down = shared.queue.lock().unwrap_or_else(|e| e.into_inner()).shutdown;
            if !shutting_down {
                let model = Model {
                    page: req.ui.page,
                    title: req.ui.title,
                    slots: cached_slots.clone(),
                    print: cached_print,
                    fast_forward: req.ui.fast_forward,
                    muted: req.ui.muted,
                    no_states: req.ui.no_states,
                    armed: req.ui.armed.filter(|a| Some(a.print) == cached_print && a.live(req.now_ms)),
                    message: req.ui.message,
                    reading: req.ui.reading,
                    trophies: cached_trophies.clone(),
                    trophy_top: req.ui.trophy_top,
                    now_secs: now_secs(),
                };

                type_scale::set(req.look.text_size);
                type_scale::set_system_scale(req.look.system_scale);
                palette::set_blend(req.look.palette_blend);

                let text_ref = text.get_or_insert_with(|| Text::builtin().following_font());
                let touch = deck::touch_px(req.ppi, req.dpi, h as i32);
                let len = (w as usize).saturating_mul(h as usize);
                let mut px = pictures.lock().unwrap_or_else(|e| e.into_inner()).take_spare(len);

                let layout = scaled_layout::with_step((w, h), (w, h), || {
                    type_scale::with_ppi(req.look.effective_ppi, (w, h), (w, h), || {
                        let mut c = Canvas::new(&mut px, w, h);
                        deck::paint(&mut c, text_ref, &model, touch, req.now_ms)
                    })
                });
                for p in &mut px {
                    *p |= 0xff00_0000;
                }
                let painted = generation.fetch_add(1, Ordering::Relaxed) + 1;
                let done = CompletedRender {
                    epoch: req.epoch,
                    layout,
                    painted,
                    model,
                    #[cfg(test)]
                    worker_thread: thread::current().id(),
                };
                // Publish the matching tap state before the reader can take the picture.
                let mut pictures = pictures.lock().unwrap_or_else(|e| e.into_inner());
                pictures.publish(PictureFrame { width: w, height: h, generation: painted, pixels: px });
                *shared.completed.lock().unwrap_or_else(|e| e.into_inner()) = Some(done);
                shared.paint_count.fetch_add(1, Ordering::Release);
                shared.has_completed.store(true, Ordering::Release);
            }
        }

        let mut q = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.in_flight = false;
        q.processed_jobs = q.processed_jobs.saturating_add(1);
        shared.wake.notify_all();
    }
}

/// Snapshot of player state read on the GL thread (zero disk I/O) to decide whether the companion needs an update.
pub struct CompanionInputs<'a> {
    pub fast_forward: bool,
    pub muted: bool,
    pub base: &'a Path,
    pub title: &'a str,
    pub no_states: Option<&'a str>,
    pub trophies_file: Option<(PathBuf, PathBuf)>,
}

/// GL-thread companion controller: tracks UI state & hit-test layout and delegates all disk checks and software
/// painting to [`CompanionWorker`].
pub struct CompanionState {
    pub model: Model,
    pub layout: deck::Layout,
    pub size: (u32, u32),
    pub ppi: Option<f32>,
    pub dpi: f32,
    pub painted: u64,
    epoch: u64,
    looked: Option<Instant>,
    said_at: Option<Instant>,
    started: Instant,
    dirty: bool,
    reset_print: bool,
    fresh: bool,
    was_paused: bool,
    worker: CompanionWorker,
    #[cfg(test)]
    last_worker_thread: Option<ThreadId>,
}

impl CompanionState {
    pub fn new(
        size: (u32, u32),
        ppi: Option<f32>,
        dpi: f32,
        pictures: Arc<Mutex<PictureSlot>>,
        generation: Arc<AtomicU64>,
    ) -> Self {
        Self {
            model: Model::default(),
            layout: deck::Layout::default(),
            size,
            ppi,
            dpi,
            painted: 0,
            epoch: 0,
            looked: None,
            said_at: None,
            started: Instant::now(),
            dirty: true,
            reset_print: false,
            fresh: false,
            was_paused: false,
            worker: CompanionWorker::spawn(pictures, generation),
            #[cfg(test)]
            last_worker_thread: None,
        }
    }

    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn reconfigure(&mut self, size: (u32, u32), ppi: Option<f32>, dpi: f32, reading: Option<Reading>) {
        self.reset_view();
        self.size = size;
        self.ppi = ppi;
        self.dpi = dpi;
        self.model.reading = reading;
    }

    /// Reject even a late completion from before a pause or window change.
    fn reset_view(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.painted = 0;
        self.model.armed = None;
        self.fresh = false;
        self.looked = None;
        self.dirty = true;
    }

    pub fn say(&mut self, line: String) {
        self.model.message = line;
        self.said_at = Some(Instant::now());
        self.dirty = true;
    }

    pub fn invalidate_slots(&mut self) {
        self.model.print = None;
        self.reset_print = true;
        self.looked = None;
        self.dirty = true;
    }

    pub fn invalidate_look(&mut self) {
        self.looked = None;
        self.dirty = true;
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Drains any completed render from the background worker without blocking the GL thread.
    pub fn poll_completed(&mut self) {
        if let Some(done) = self.worker.take_completed() {
            if done.epoch != self.epoch {
                return;
            }
            self.layout = done.layout;
            self.painted = done.painted;
            self.model.print = done.model.print;
            self.model.slots = done.model.slots;
            self.model.trophies = done.model.trophies;
            self.model.armed = done.model.armed;
            #[cfg(test)]
            {
                self.last_worker_thread = Some(done.worker_thread);
            }
            self.fresh = true;
        }
    }

    /// Updates lightweight UI fields from the player and, if dirty or due for a 500 ms disk poll, enqueues work on the
    /// background worker thread. Never performs disk I/O or software painting on the caller thread.
    pub fn tick(&mut self, paused: bool, inputs: Option<CompanionInputs<'_>>) -> bool {
        self.poll_completed();
        if paused {
            if !self.was_paused {
                self.reset_view();
            }
            self.was_paused = true;
            return false;
        }
        if self.was_paused {
            self.was_paused = false;
            self.looked = None;
        }
        if let Some(inputs) = inputs {
            self.sync_ui_fields(&inputs);
            let check_disk = self.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY);
            let force_paint = std::mem::take(&mut self.dirty);
            if check_disk {
                self.looked = Some(Instant::now());
            }
            if force_paint || check_disk {
                self.enqueue_job(&inputs, check_disk, force_paint);
            }
        }
        std::mem::take(&mut self.fresh)
    }

    /// Immediately schedules a worker render (for user taps on the companion deck) without blocking the GL thread.
    pub fn schedule_now(&mut self, inputs: CompanionInputs<'_>, check_disk: bool) {
        // A tap supersedes any queued paint, including an older armed question.
        self.epoch = self.epoch.wrapping_add(1);
        self.sync_ui_fields(&inputs);
        self.dirty = false;
        if check_disk {
            self.looked = Some(Instant::now());
        }
        self.enqueue_job(&inputs, check_disk, true);
    }

    fn sync_ui_fields(&mut self, inputs: &CompanionInputs<'_>) {
        if inputs.fast_forward != self.model.fast_forward
            || inputs.muted != self.model.muted
            || inputs.no_states != self.model.no_states.as_deref()
            || inputs.title != self.model.title
        {
            self.model.fast_forward = inputs.fast_forward;
            self.model.muted = inputs.muted;
            self.model.no_states = inputs.no_states.map(str::to_string);
            self.model.title = inputs.title.to_string();
            self.dirty = true;
        }
        if self.model.armed.is_some_and(|a| !a.live(self.now_ms())) {
            self.model.armed = None;
            self.dirty = true;
        }
        if self.said_at.is_some_and(|t| t.elapsed() >= SAID_FOR) {
            self.said_at = None;
            self.model.message.clear();
            self.dirty = true;
        }
    }

    fn enqueue_job(&mut self, inputs: &CompanionInputs<'_>, check_disk: bool, force_paint: bool) {
        let reset_print = std::mem::take(&mut self.reset_print);
        let req = WorkRequest {
            epoch: self.epoch,
            ui: UiModelFields {
                page: self.model.page,
                title: self.model.title.clone(),
                fast_forward: self.model.fast_forward,
                muted: self.model.muted,
                no_states: self.model.no_states.clone(),
                armed: self.model.armed,
                message: self.model.message.clone(),
                reading: self.model.reading,
                trophy_top: self.model.trophy_top,
                reset_print,
            },
            base: inputs.base.to_path_buf(),
            trophies_file: inputs.trophies_file.clone(),
            size: self.size,
            ppi: self.ppi,
            dpi: self.dpi,
            look: LookSnapshot::capture(self.ppi),
            now_ms: self.now_ms(),
            check_disk,
            force_paint,
        };
        self.worker.enqueue(req);
    }

    #[cfg(test)]
    pub fn force_look_due(&mut self) {
        self.looked = None;
    }

    #[cfg(test)]
    pub fn wait_worker_idle(&self) {
        self.worker.wait_idle();
    }

    #[cfg(test)]
    pub fn worker_paint_count(&self) -> u64 {
        self.worker.paint_count()
    }

    #[cfg(test)]
    pub fn last_worker_thread(&self) -> Option<ThreadId> {
        self.last_worker_thread
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Complete visual state rendered onto the second display of a split DS/3DS/GBA game (`present_lower`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowerPresentKey {
    /// Monotonic counter bumped whenever the core delivers a new frame or a loaded state swaps the preview.
    pub picture_gen: u64,
    /// Which half of the stacked frame is shown on the lower display (None clears to black).
    pub half: Option<Half>,
    /// Active picture shader/scaling variant.
    pub variant: Variant,
    /// Active Pixel Transparency strength preset.
    pub pt_strength: PtStrength,
    /// Whether upscaled 3D scanline geometry is active.
    pub upscaled_3d: bool,
    /// Whether `Graphics` currently holds a drawn game picture.
    pub has_last: bool,
    /// Active lower EGL window generation and pixel dimensions.
    pub surface: Option<(u64, (i32, i32))>,
}

/// Guards `present_lower` against redundant EGL surface switches and GPU draws on 120 Hz rest refreshes (`ticks == 0`)
/// and duplicate frames (`video_refresh(NULL)`), while immediately redrawing on any picture, layout, shader, or surface
/// state change.
#[derive(Default, Debug)]
pub struct LowerPresentTracker {
    last_drawn: Option<LowerPresentKey>,
    draws: u64,
    skipped_idle: u64,
}

impl LowerPresentTracker {
    /// Returns `true` when `present_lower` must execute `on_lower` + `draw_lower` on this refresh.
    ///
    /// - Always returns `true` when `surface_needs_draw` is set (first draw on a newly attached surface, retry after
    ///   EGL refusal backoff, or disappeared surface while `shown.is_some()` so `wake()` fires).
    /// - Returns `false` when no lower surface is active (`key.surface.is_none()`) and `!surface_needs_draw`.
    /// - Returns `false` when `key` matches the last successfully drawn frame (zero redraws on `emulated_ticks == 0`
    ///   idle refreshes and duplicate frames when nothing on the lower display changed).
    pub fn should_draw(&self, emulated_ticks: u32, key: LowerPresentKey, surface_needs_draw: bool) -> bool {
        if surface_needs_draw {
            return true;
        }
        if key.surface.is_none() {
            return false;
        }
        if self.last_drawn != Some(key) {
            return true;
        }
        // `last_drawn == Some(key)`: even when `emulated_ticks == 0` (120 Hz rest refresh) or `emulated_ticks > 0`
        // with a duplicate frame (`picture_gen` unchanged), the lower display already holds the exact same image.
        let _ = emulated_ticks;
        false
    }

    pub fn record_result(&mut self, key: LowerPresentKey, drawn: bool) {
        if drawn {
            self.last_drawn = Some(key);
            self.draws = self.draws.saturating_add(1);
        } else {
            self.last_drawn = None;
        }
    }

    pub fn record_skipped(&mut self) {
        self.skipped_idle = self.skipped_idle.saturating_add(1);
    }

    #[allow(dead_code)]
    pub fn draws(&self) -> u64 {
        self.draws
    }

    #[allow(dead_code)]
    pub fn skipped_idle(&self) -> u64 {
        self.skipped_idle
    }
}
