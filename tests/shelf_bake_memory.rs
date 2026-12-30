//! What the shelf's helper threads cost in memory (`shelf_bake::all`): at most 6 MiB over the same work on one thread, and
//! nothing once they are gone. Every byte of this process is counted, so this file has one test and no other thread.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use pocket_ui::cabinet_art::Look;
use pocket_ui::case_patina::PatinaTier;
use pocket_ui::case_stickers::CaseStickers;
use pocket_ui::media::{self, Medium};
use pocket_ui::shelf_bake::{self, Dress, Job, SpineJob};
use pocket_ui::shrink_wrap;
use pocket_ui::text::{Text, FALLBACK_BYTES};

include!("common/root.rs");

struct Counted;
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

fn count(by: isize) {
    let now = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    if by > 0 {
        PEAK.fetch_max(now, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        System.alloc_zeroed(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        count(size as isize - l.size() as isize);
        System.realloc(p, l, size)
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

const MIB: isize = 1 << 20;

/// (the most over what was there before, what is left of it), both with the pictures let go.
fn cost(jobs: &[Job], helpers: usize) -> (isize, isize) {
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    {
        let mut text = Text::new();
        let (made, shared) = shelf_bake::all(&mut text, jobs, helpers);
        assert_eq!((made.len(), shared.helpers), (jobs.len(), helpers));
        println!("  {helpers} helpers made {} of {}", shared.by_helpers, jobs.len());
        assert!(helpers == 0 || shared.by_helpers * 4 > jobs.len(), "{helpers} helpers made only {} of {}: nothing is measured", shared.by_helpers, jobs.len());
    }
    // This thread's own films stay for the next frame, as ever.
    shrink_wrap::forget_films();
    (PEAK.load(Ordering::Relaxed) - before, LIVE.load(Ordering::Relaxed) - before)
}

#[test]
fn helpers_stay_within_their_share_and_leave_nothing() {
    std::env::set_var("POCKETUI_FONTS_DIR", std::path::Path::new(&ROOT).join("assets/fonts"));
    // A hard shelf: the same many Chinese names again and again, so that every thread draws most of their letters, and
    // the same many films.
    let ideographs: Vec<char> = (0..2400u32).map(|i| char::from_u32(0x4e00 + i * 3).unwrap()).collect();
    let mut names: Vec<Job> = Vec::new();
    let mut films: Vec<Job> = Vec::new();
    let look = Look { color: 0x3a2a6a, band: 0x7a6cb0, plastic: 0x9c99a2, tape: false };
    let job = |medium, title: String, sealed, case_seed| {
        Job::Spine(SpineJob { medium, look, title, dress: Dress { patina: PatinaTier::None, patina_seed: 0, case: CaseStickers::default(), sealed, case_seed }, ajar: None })
    };
    for _ in 0..8 {
        names.extend(ideographs.chunks(20).map(|c| job(Medium::Snes, c.iter().collect(), false, 0)));
        films.extend((0..76).map(|i| job([Medium::Ps2, Medium::Ps1, Medium::Wii, Medium::Umd][i % 4], String::new(), true, i as u64)));
    }
    for (what, jobs, scale) in [("names", &names, 2.5), ("films", &films, 5.0)] {
        media::with_shelf_scale(scale, || {
            // What is read once and kept (fonts, templates) is there before anything is counted.
            cost(jobs, 0);
            cost(jobs, 3);
            let (alone, _) = cost(jobs, 0);
            let (shared, left) = cost(jobs, 3);
            println!("{what}: {:.2} MiB alone, {:.2} MiB with three helpers, {left} bytes left", alone as f64 / MIB as f64, shared as f64 / MIB as f64);
            assert!(shared - alone <= 6 * MIB, "{what}: {} KiB over one thread", (shared - alone) >> 10);
            assert_eq!(left, 0, "{what}: the helpers left something behind");
        });
    }
    // Each name's letters were too many for one helper's share: without a share of its own it would have kept them all.
    assert!(FALLBACK_BYTES > 3 * pocket_ui::text::HELPER_FALLBACK_BYTES);
}
