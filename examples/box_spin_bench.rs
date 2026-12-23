//! What one frame of the 3D box costs, part by part, as it turns and as it starts from rest (docs/LATENCY.md, "The 3D box's
//! first turn"). Run it on the handheld: `box_spin_bench [rounds] [rest_ms]`. No window, no sound, no files.
//!
//! Every round rests `rest_ms` (2500: the CPU's clock falls, the caches go to others), then turns the box for 40 frames at
//! 60 Hz as `App::paint_inspect_partial` does on a 1024x768 panel: the page put back behind the box, the box, the copy into
//! the window's buffer, the changed rows' hashes. Frames 1 to 6 are told apart from the steady turn (frames 21 to 40).
//!
//! "rows" copies only the rows of the last two frames into the window's buffer, which the app does not do (`scaled_layout`).

use std::time::{Duration, Instant};

use pocket_ui::box_spin::{self, Detail, Faces, Tex};
use pocket_ui::damage::{RowHashes, Rows};
use pocket_ui::gfx::Canvas;

const W: i32 = 1024;
const H: i32 = 768;
const PARTS: [&str; 4] = ["page", "box", "copy", "hash"];

fn clock_khz() -> u32 {
    std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// A printed side with detail everywhere and, for a case's front, clear rounded corners.
fn print(w: i32, h: i32, clear_corners: bool) -> Tex {
    let px = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let corner = clear_corners && (x < 4 || x >= w - 4) && (y < 4 || y >= h - 4);
            let a = if corner { 0 } else { 0xff00_0000u32 };
            a | (((x * 5) & 0xff) as u32) << 16 | (((y * 3) & 0xff) as u32) << 8 | ((x ^ y) & 0xff) as u32
        })
        .collect();
    Tex::new(w, h, px)
}

/// The box alone, frame after frame without a pause (the clock goes up and stays), turning all the way round; then its
/// first frame after a rest on one thread and on three (each its own band of rows: an experiment, the app paints on one).
fn kernel(name: &str, faces: &Faces, room: (i32, i32, i32, i32), extent: (f32, f32), page: &[u32]) {
    let mut px = page.to_vec();
    for detail in [Detail::Half, Detail::Full] {
        let mut ms = Vec::new();
        for f in 0..150u32 {
            let at = Instant::now();
            box_spin::paint_at_extent(&mut Canvas::new(&mut px, W as u32, H as u32), faces, room, f as f32 * 0.0419, 0.0, detail, extent);
            if f >= 40 { ms.push(at.elapsed().as_secs_f64() * 1000.0) }
        }
        println!("{name} box alone {detail:?}, no pauses: {:6.2} ms at {} kHz", median(&mut ms), clock_khz());
    }
    for bands in [1i32, 3, 1, 3] {
        let mut ms = Vec::new();
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(1500));
            let at = Instant::now();
            let per = (room.3 + bands - 1) / bands;
            let area = &mut px[(room.1 * W) as usize..((room.1 + room.3) * W) as usize];
            std::thread::scope(|s| {
                for (i, rows) in area.chunks_mut((per * W) as usize).enumerate() {
                    let mut work = move || {
                        let h = rows.len() as u32 / W as u32;
                        box_spin::paint_at_extent(&mut Canvas::new(rows, W as u32, h), faces, (room.0, -(i as i32) * per, room.2, room.3), 0.1, 0.0, Detail::Half, extent);
                    };
                    if i as i32 == bands - 1 { work() } else { s.spawn(work); }
                }
            });
            ms.push(at.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{name} box alone from rest, {bands} thread(s): {:6.2} ms", median(&mut ms));
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn main() {
    let arg = |i: usize, d: u64| std::env::args().nth(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (rounds, rest) = (arg(1, 8), Duration::from_millis(arg(2, 2500)));
    let (room, _) = box_spin::layout(W, pocket_ui::kit::hint_bar_top(H), 68, 120);
    let case_h = (room.3 as f32 * 0.82) as i32;
    // The whole window copied, or only the rows of the last two frames.
    for (name, wide, whole_copy) in [("tall", 0.71f32, true), ("tall, rows", 0.71, false), ("wide", 1.37, true), ("wide, rows", 1.37, false)] {
        let case_w = (case_h as f32 * wide) as i32;
        let faces = Faces { front: print(case_w, case_h, true), spine: print(case_h / 9, case_h, false), back: print(case_w, case_h, false), edge: 0x302820, size: (case_w as f32, case_h as f32, case_h as f32 / 9.0) };
        let extent = box_spin::fit_extent(faces.size);
        let page: Vec<u32> = (0..W * H).map(|i| 0x16_1412 + ((i / W) as u32 & 7)).collect();
        let (mut kept, mut out) = (page.clone(), page.clone());
        let mut hashes = RowHashes::default();
        hashes.changed(&out, W as u32, H as u32);
        let mut last = room;
        let mut rows_before = Rows::none();
        let mut first = vec![[(); 4].map(|_| Vec::<f64>::new()); 6];
        let (mut steady, mut clocks) = ([(); 4].map(|_| Vec::<f64>::new()), Vec::new());
        for _ in 0..rounds {
            std::thread::sleep(rest);
            let begun = Instant::now();
            for f in 0..40u32 {
                let mut at = [Instant::now(); 5];
                let yaw = f as f32 * 0.05;
                let before = last;
                let mut c = Canvas::new(&mut kept, W as u32, H as u32);
                for y in before.1.max(0)..(before.1 + before.3).min(H) {
                    let (a, b) = ((y * W + before.0.max(0)) as usize, (y * W + (before.0 + before.2).min(W)) as usize);
                    c.pixels_mut()[a..b].copy_from_slice(&page[a..b]);
                }
                at[1] = Instant::now();
                last = box_spin::paint_at_extent(&mut c, &faces, room, yaw, 0.0, Detail::Half, extent);
                at[2] = Instant::now();
                let mut rows = Rows::none();
                for r in [before, last] {
                    rows.add(r.1.max(0) as u32, (r.1 + r.3).clamp(0, H) as u32);
                }
                if whole_copy {
                    out.copy_from_slice(&kept);
                } else {
                    let mut two = rows.clone();
                    two.union(&rows_before);
                    for (a, b) in two.spans(H as u32) {
                        let at = a as usize * W as usize..b as usize * W as usize;
                        out[at.clone()].copy_from_slice(&kept[at]);
                    }
                    rows_before = rows.clone();
                }
                at[3] = Instant::now();
                std::hint::black_box(hashes.update_rows(&out, W as u32, H as u32, &rows));
                at[4] = Instant::now();
                for k in 0..4 {
                    let ms = (at[k + 1] - at[k]).as_secs_f64() * 1000.0;
                    if f < 6 { first[f as usize][k].push(ms) } else if f >= 20 { steady[k].push(ms) }
                }
                if f == 0 { clocks.push(clock_khz()) }
                std::thread::sleep((begun + Duration::from_micros(16_667) * (f + 1)).saturating_duration_since(Instant::now()));
            }
        }
        let line = |label: String, v: &mut [Vec<f64>; 4]| {
            let m: Vec<f64> = v.iter_mut().map(|v| median(v)).collect();
            let parts: Vec<String> = PARTS.iter().zip(&m).map(|(n, m)| format!("{n} {m:5.2}")).collect();
            println!("{name} {label}: {:6.2} ms  {}", m.iter().sum::<f64>(), parts.join("  "));
        };
        for (i, v) in first.iter_mut().enumerate() {
            line(format!("frame {} from rest", i + 1), v);
        }
        if whole_copy {
            kernel(name, &faces, room, extent, &page);
        }
        // The frame it comes to rest in, whole.
        let mut whole: Vec<f64> = (0..15)
            .map(|_| {
                let at = Instant::now();
                box_spin::paint_at_extent(&mut Canvas::new(&mut kept, W as u32, H as u32), &faces, room, 1.95, 0.0, Detail::Full, extent);
                at.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        println!("{name} at rest, the box whole: {:6.2} ms", median(&mut whole));
        line("steady          ".into(), &mut steady);
        println!("{name} clock right after frame 1, kHz: {clocks:?}");
    }
}
