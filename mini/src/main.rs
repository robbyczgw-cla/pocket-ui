//! pocket-ui mini: pocket-ui's shelf for the Miyoo Mini family, as an app in Allium's Apps (mini/README.md). One
//! process that paints only when a button changed something and becomes the emulator when a game starts.
//!
//!   pocket-mini                               on the device: the shelf on /dev/fb0, buttons from /dev/input/event0
//!   pocket-mini snapshot OUT.png [--keys K] [--size 640x480]
//!                                             the screen after the keys (A,B,X,Y,L,R,Left,Right,Menu, step) as PNG
//!   pocket-mini bench [--moves N] [--keys K]  shelf moves: paint + present times, heap; for the measurements
//!   pocket-mini boxart                        box art for the card's games without it (only while Wi-Fi is up)
//!   pocket-mini probe | pattern [S] | keys [S] | plan [--all]   a new handheld's questions (probe.rs)
//!
//! `--sd DIR` is the card (default $ALLIUM_SD_ROOT or /mnt/SDCARD); the data (favourites, recents, colours) is in
//! `<card>/.pocket-mini` unless $POCKET_MINI_DATA says otherwise. Everything the device may need changed is read from
//! the environment (config.rs); the app's launch.sh sets it from its config.sh.

mod alliumdb;
mod art;
mod battery;
mod boxart;
mod cards;
mod companion;
mod config;
/// The built-in player (`pocket-mini --play`, Settings > Games > Built-in player).
mod core;
mod core_registry;
mod core_rewind;
pub mod core_video;
mod coverload;
mod downloads;
mod fb;
mod gamecheck;
mod home;
mod input;
mod insert;
mod justplay;
mod knows;
mod guides;
mod launch;
mod library;
mod marks;
mod meta;
mod memory;
mod net;
mod os;
mod parity;
mod patina;
mod preload;
mod probe;
mod pocket_sync;
mod pocket_sync_ui;
mod romm;
mod savecare;
mod scraper;
mod settings;
mod shots;
mod sound;
mod space;
mod system;
mod theme;
mod tiles;
mod timing;
mod ui;
mod update;
mod updui;
mod whereami;
mod wifi_ui;
mod words;

use std::sync::atomic::AtomicBool;

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use input::Key;
use ui::{App, H, W};

/// The picture's size for the host's commands: `--size WxH` or $POCKET_MINI_SIZE, else the layout's own 750 x 560.
fn size_of(args: &[String]) -> (u32, u32) {
    let v = arg(args, "--size").or_else(|| std::env::var("POCKET_MINI_SIZE").ok()).unwrap_or_default();
    let n: Vec<u32> = v.split('x').filter_map(|n| n.parse().ok()).collect();
    match n[..] {
        [w, h] if (160..=2048).contains(&w) && (120..=2048).contains(&h) => (w, h),
        _ => (W, H),
    }
}

/// The heap as the program sees it: live and peak bytes (the measurements; costs two atomic adds per allocation).
struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(now, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        LIVE.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = System.realloc(p, l, new);
        if !q.is_null() {
            if new > l.size() {
                let now = LIVE.fetch_add(new - l.size(), Relaxed) + new - l.size();
                PEAK.fetch_max(now, Relaxed);
            } else {
                LIVE.fetch_sub(l.size() - new, Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// A line in the log (stderr; launch.sh sends it to `<card>/.pocket-mini/log/pocket-mini.log`), seconds since start
/// in front.
/// The tests that set Allium's environment variables (ALLIUM_BASE_DIR and the like), and those that read them: one at a
/// time.
#[cfg(test)]
pub static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn log(msg: &str) {
    let t = T0.get_or_init(Instant::now).elapsed();
    eprintln!("[{:8.3}] {msg}", t.as_secs_f64());
}

/// Set by the signal handlers, read by the loop (a signal also ends the poll that waits for buttons).
static RESUMED: AtomicBool = AtomicBool::new(false);
static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_cont(_: libc::c_int) {
    RESUMED.store(true, Relaxed);
}

extern "C" fn on_term(_: libc::c_int) {
    QUIT.store(true, Relaxed);
}

fn handle(sig: libc::c_int, f: extern "C" fn(libc::c_int)) {
    // SAFETY: a handler that only stores an atomic; no SA_RESTART, so poll() returns at once.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = f as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(sig, &sa, std::ptr::null_mut());
    }
}

/// Free heap pages back to the kernel (glibc keeps them for later otherwise): before the insert scene, whose pictures
/// come on top of what browsing left, so its peak is what the scene needs and not that plus what was freed before.
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only gives free pages back; it touches nothing in use.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn mib(b: usize) -> f64 {
    b as f64 / 1048576.0
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn parse_key(k: &str) -> Option<Key> {
    Some(match k.to_ascii_lowercase().as_str() {
        "a" => Key::A,
        "b" => Key::B,
        "x" => Key::X,
        "y" => Key::Y,
        "l" => Key::L,
        "r" => Key::R,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "menu" => Key::Menu,
        "start" => Key::Start,
        "select" => Key::Select,
        "l2" => Key::L2,
        "r2" => Key::R2,
        _ => return None,
    })
}

/// Thread CPU time: what the painter costs, whatever else the machine does.
fn cpu_now() -> Duration {
    // SAFETY: clock_gettime into a local timespec.
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

fn proc_status(field: &str) -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with(field)).map(|l| l.split_whitespace().nth(1).unwrap_or("?").to_string()))
        .unwrap_or_else(|| "?".into())
}

/// The card: `--sd`, else $ALLIUM_SD_ROOT, else /mnt/SDCARD (without a trailing slash, so paths match Allium's).
fn sd_of(args: &[String]) -> PathBuf {
    let s = arg(args, "--sd").or_else(|| std::env::var("ALLIUM_SD_ROOT").ok()).unwrap_or_else(|| "/mnt/SDCARD".into());
    let t = s.trim_end_matches('/');
    PathBuf::from(if t.is_empty() { "/" } else { t })
}

fn data_dir(sd: &std::path::Path) -> PathBuf {
    std::env::var_os("POCKET_MINI_DATA").filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| sd.join(".pocket-mini"))
}

fn migration_notice(sd: &std::path::Path, data: &std::path::Path, buf: &mut [u32], w: u32, h: u32) -> bool {
    if savecare::on_card(sd, data) { return false; }
    let mut look = core::menu::Look::new(w, h, Default::default());
    look.move_data(&mut pocket_ui::gfx::Canvas::new(buf, w, h));
    true
}

fn host_menu_available(sd: &std::path::Path) -> bool {
    os::detect(sd) != os::Os::Unknown
        || std::env::var_os("POCKET_MINI_APP").is_some()
        || std::env::var_os("POCKET_MINI_HOME").is_some()
}

fn app_for(args: &[String]) -> App {
    let sd = sd_of(args);
    let data = data_dir(&sd);
    let systems = library::scan(&sd.join("Roms"));
    let mut app = App::on_card(systems, &data, Some(&sd));
    let (w, h) = size_of(args);
    app.set_screen(w, h);
    app.wifi = net::has_chip();
    // RomM only where there is Wi-Fi (never on the Mini v4): read from the card, nothing goes online yet.
    if app.wifi {
        app.romm = romm::Romm::load(&app.data_dir);
        app.romm.saves_on.store(app.settings.romm_saves, Relaxed);
    }
    if let Some(seed) = std::env::var("POCKET_MINI_SEED").ok().and_then(|s| s.parse().ok()) {
        app.jp_seed = seed;
    }
    // An app in Allium's or OnionOS's Apps (launch.sh): MENU on Home (and Settings > Allium / OnionOS menu) ends us
    // and hands back to the host menu. Without a detected host OS or launcher env, hide the host-menu entry cleanly.
    let detected_os = os::detect(&sd);
    app.onion = detected_os == os::Os::Onion;
    app.allium_list = host_menu_available(&sd);
    app.updates = Some(updui::Updates::new(&sd, &app.data_dir));
    let base = ui::allium_base(&sd);
    if home::available(&base) {
        app.home = Some(base.clone());
    }
    // The screen's light (Settings > Brightness): the level chosen there comes back after power on (`system`).
    app.pwm = system::duty_file();
    if let Some(pwm) = app.pwm.clone() {
        let tmp = PathBuf::from(std::env::var("POCKET_MINI_TMP").unwrap_or_else(|_| "/tmp".into()));
        match system::after_power_on(app.settings.light, &base, &pwm, &tmp.join("pocket-mini-light")) {
            (Some(l), _) => log(&format!("brightness {l} set again after power on")),
            (None, false) => {
                log("brightness: Allium's own level is newer (MENU with Up or Down), the one chosen here goes");
                app.settings.light = None;
                app.settings.save();
            }
            _ => {}
        }
    }
    app
}

/// ScreenScraper's way: the server, or the answers of `POCKET_MINI_SCREENSCRAPER_REPLAY` (the sims).
fn scraper_net() -> Box<dyn pocket_ui::romm_net::Net> {
    match std::env::var_os("POCKET_MINI_SCREENSCRAPER_REPLAY") {
        Some(d) => Box::new(scraper::Replay(PathBuf::from(d))),
        None => Box::new(scraper::Https::new()),
    }
}

/// The device's zone as Allium keeps it (`.allium/state/timezone`, which Allium's boot script exports as TZ): set here
/// too when we were started without it, so the clock is the local one.
fn zone_from_allium(sd: &std::path::Path) {
    if std::env::var_os("TZ").is_some() {
        return;
    }
    if let Ok(z) = std::fs::read_to_string(ui::allium_base(sd).join("state/timezone")) {
        let z = z.trim();
        if !z.is_empty() {
            std::env::set_var("TZ", z);
        }
    }
}

fn apply_keys(app: &mut App, keys: &str) {
    for k in keys.split(',').filter(|k| !k.is_empty()) {
        if k == "step" {
            app.step();
        } else if let Some(key) = parse_key(k) {
            app.key(key);
        }
    }
}

fn save_png(path: &str, px: &[u32], w: u32, h: u32) -> std::io::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(std::io::Error::other)?;
    let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    wr.write_image_data(&rgb).map_err(std::io::Error::other)
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(sound::PLAYER_ARG) {
        let dsp = std::env::args().nth(2).unwrap_or_else(|| "/dev/dsp".into());
        std::process::exit(sound::player_process(&dsp));
    }
    // glibc: big buffers (covers, console pictures, the scene's backdrop) straight from and back to the kernel, so the
    // RSS falls back after a scene instead of keeping the peak; one arena for every thread (the save reader, box art),
    // so a thread's freed memory is the next allocation's and not a pool of its own.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt before any thread is started.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 64 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
    let args: Vec<String> = std::env::args().collect();
    // A starter that preloads libpadsp into us (older ones did; OnionOS does for every app): it ended pocket-mini at the
    // first sound on the Mini Flip.
    // Started once more without it; the sound player (`sound`) gets its own preload.
    if std::env::var_os("LD_PRELOAD").is_some() && args.get(1).map(String::as_str) != Some(sound::PLAYER_ARG) {
        use std::os::unix::process::CommandExt;
        std::env::set_var("POCKET_MINI_HAD_PRELOAD", std::env::var_os("LD_PRELOAD").unwrap_or_default());
        std::env::remove_var("LD_PRELOAD");
        if let Ok(exe) = std::env::current_exe() {
            let e = std::process::Command::new(exe).args(&args[1..]).exec();
            log(&format!("could not start again without LD_PRELOAD: {e}"));
        }
    }
    zone_from_allium(&sd_of(&args));
    if args.get(1).map(String::as_str) == Some(core::PLAY_ARG) {
        core::play::main(&args);
    }
    let (w, h) = size_of(&args);
    let mut buf = vec![0u32; (w * h) as usize];
    match args.get(1).map(String::as_str) {
        Some("snapshot") => {
            let out = args.get(2).cloned().unwrap_or_else(|| "shelf.png".into());
            let sd = sd_of(&args);
            if migration_notice(&sd, &data_dir(&sd), &mut buf, w, h) {
                if let Err(e) = save_png(&out, &buf, w, h) { log(&e.to_string()); }
                return;
            }
            let mut app = app_for(&args);
            let allium = launch::Allium::new(&sd);
            allium.read_index();
            app.index_read(allium.index.clone(), &alliumdb::last_sessions(&allium.db).unwrap_or_default());
            // `--at MS`: the insert scene that long after A.
            app.clock = arg(&args, "--at").and_then(|m| m.parse().ok()).map(Duration::from_millis);
            // RomM as at a start with Wi-Fi up: its list read and the saves synced before the keys (the sims' server).
            let systems = app.systems.clone();
            if let Err(e) = savecare::recover(&sd, &app.data_dir) { log(&e); return; }
            app.romm.tick(app.wifi, &app.data_dir.clone(), &sd, &systems, &net::up, |c| Box::new(romm::Https::new(c)));
            let t0 = Instant::now();
            while app.romm.busy() && t0.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(50));
            }
            app.romm_fresh();
            apply_keys(&mut app, &arg(&args, "--keys").unwrap_or_default());
            // `--back ROM --at MS`: the way back from that game, that long after it began.
            if let Some(rom) = arg(&args, "--back").map(PathBuf::from) {
                let system = app.systems.iter().find(|s| s.games.iter().any(|g| g.path == rom)).map(|s| s.name.clone()).unwrap_or_default();
                if app.eject_to(&system, &rom).is_none() {
                    eprintln!("{}: not on the card", rom.display());
                }
                let at = app.clock;
                app.clock = Some(Duration::ZERO);
                app.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, w, h));
                app.clock = at;
                if app.clock.is_some_and(|t| t >= ui::EJECT) {
                    app.step();
                }
            }
            app.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, w, h));
            // What the case knows comes from its thread: the picture once it has answered (painted again even when the
            // answer came while the first picture was being painted).
            if let Some(k) = &app.knows {
                k.settle(5000);
                app.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, w, h));
            }
            if let Err(e) = save_png(&out, &buf, w, h) {
                eprintln!("{out}: {e}");
                std::process::exit(1);
            }
        }
        Some("clip") => clip(&args, &mut buf),
        // Box art for the card's games as the shelf fetches it (Wi-Fi as `net` sees it; POCKET_MINI_WIFI=up on a host).
        Some("boxart") => {
            let mut app = app_for(&args);
            app.tick_boxart(&net::up, || Box::new(boxart::Https::new()));
            while app.boxart.busy() {
                std::thread::sleep(Duration::from_millis(200));
            }
            app.take_boxart();
            println!("box art: {:?} (Wi-Fi {:?}, runs {}), heap peak {:.2} MiB, VmHWM {} kB", app.boxart.status(), net::state(), app.boxart.runs, mib(PEAK.load(Relaxed)), proc_status("VmHWM:"));
        }
        Some("bench") if args.iter().any(|a| a == "--video") => bench_video(&args),
        Some("bench") if args.iter().any(|a| a == "--core") => bench_core(&args),
        // The built-in player's low-battery notice over a game picture, as the player paints it (`core::play`).
        Some("pill") => pill_shot(&args),
        // The pause menu over a game picture as the player paints it, with the game's "Where was I?" line (`--rom`), or
        // its keyboard (`--keyboard`).
        Some("pause") => pause_shot(&args),
        Some("bench") if args.iter().any(|a| a == "--insert") => bench_insert(&args, &mut buf),
        Some("bench") if args.iter().any(|a| a == "--eject") => bench_eject(&args, &mut buf),
        Some("bench") => bench(&args, &mut buf),
        Some("probe") => probe::probe(&config::Config::from_env(), &sd_of(&args)),
        Some("plan") => probe::plan(&config::Config::from_env(), &sd_of(&args), args.iter().any(|a| a == "--all")),
        Some(cmd @ ("pattern" | "keys")) => {
            let cfg = config::Config::from_env();
            let secs = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
            let r = if cmd == "pattern" { probe::pattern(&cfg, secs) } else { probe::keys(&cfg, secs) };
            if let Err(e) = r {
                eprintln!("pocket-mini {cmd}: {e}");
                std::process::exit(1);
            }
        }
        Some("--version" | "version") => println!("pocket-mini {} ({})", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev")),
        _ => {
            drop(buf);
            run(&args)
        }
    }
}

/// A scripted take for the demo video: `pocket-mini clip OUT --sd CARD --script "1500,Right,300,A,…"` (a number waits
/// that many ms, a key is pressed). Every frame at 30 a second goes to OUT.rgb (raw RGB24, the picture's size), the app's own
/// sounds at the moments they would play to OUT.wav (48 kHz stereo, the device's level, `sound::GAIN`). Covers come
/// at once (no deferring); the insert scene and the case turn run on the clip's clock. The take ends `--tail` ms
/// (default 600) after the script, or when a game would start.
fn clip(args: &[String], buf: &mut [u32]) {
    use std::io::Write;
    let out = args.get(2).cloned().unwrap_or_else(|| "clip".into());
    let mut app = app_for(args);
    let allium = launch::Allium::new(&sd_of(args));
    allium.read_index();
    app.index_read(allium.index.clone(), &alliumdb::last_sessions(&allium.db).unwrap_or_default());
    app.sounds = sound::Sounds::recording();
    let frame = Duration::from_nanos(1_000_000_000 / 30);
    let mut steps: std::collections::VecDeque<String> = arg(args, "--script").unwrap_or_default().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let tail = Duration::from_millis(arg(args, "--tail").and_then(|t| t.parse().ok()).unwrap_or(600));
    let mut file = std::io::BufWriter::new(std::fs::File::create(format!("{out}.rgb")).expect("clip file"));
    let (mut t, mut next_at) = (Duration::ZERO, Duration::ZERO);
    let mut anim_from: Option<Duration> = None;
    let mut last_flip = Duration::ZERO;
    let mut end: Option<Duration> = None;
    let mut frames = 0u32;
    loop {
        app.sounds.now.set(t);
        while t >= next_at && !app.animating() {
            let Some(s) = steps.pop_front() else {
                end.get_or_insert(t + tail);
                break;
            };
            if let Ok(ms) = s.parse::<u64>() {
                next_at = t + Duration::from_millis(ms);
            } else if let Some(k) = parse_key(&s) {
                app.key(k);
                if app.knows.as_ref().is_some_and(|k| k.busy()) {
                    app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
                    app.knows.as_ref().unwrap().settle(5000);
                }
            }
        }
        if app.animating() {
            let from = *anim_from.get_or_insert(t);
            match app.screen {
                ui::Screen::Insert(_) | ui::Screen::Back(..) => {
                    app.clock = Some(t - from);
                    app.step();
                }
                _ if t - last_flip >= Duration::from_millis(80) => {
                    last_flip = t;
                    app.step();
                }
                _ => {}
            }
        } else {
            anim_from = None;
            app.clock = None;
        }
        app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
        if let Some(k) = &app.knows {
            k.settle(5000);
            if k.take_fresh() {
                app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
            }
        }
        let rgb: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        file.write_all(&rgb).expect("clip frame");
        frames += 1;
        t += frame;
        if app.start.take().is_some() {
            // The game would come now: a few black frames, then the end.
            end = Some(end.map_or(t + tail, |e| e.min(t + tail)));
        }
        if end.is_some_and(|e| t >= e) || frames > 30 * 120 {
            break;
        }
    }
    drop(file);
    // The sound track: each sound at its moment, mixed.
    let len = (t.as_secs_f64() * 48_000.0) as usize + 1;
    let mut mix = vec![0f32; len];
    for (s, at) in app.sounds.record.as_ref().unwrap().borrow().iter() {
        let pcm = pocket_ui::ui_sound::synth_at(*s, 48_000);
        let at = (at.as_secs_f64() * 48_000.0) as usize;
        for (i, v) in pcm.iter().enumerate() {
            if let Some(m) = mix.get_mut(at + i) {
                *m += *v as f32 * sound::GAIN;
            }
        }
    }
    let mut wav = Vec::with_capacity(44 + len * 4);
    let data = (len * 4) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for m in mix {
        let v = (m.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes();
        wav.extend_from_slice(&[v[0], v[1], v[0], v[1]]);
    }
    std::fs::write(format!("{out}.wav"), wav).expect("clip sound");
    let n = app.sounds.record.as_ref().unwrap().borrow().len();
    println!("clip frames={frames} seconds={:.2} sounds={n} size={}x{}", t.as_secs_f64(), app.w, app.h);
}

/// Paints the screen after `--keys`, then `--moves` presses of Right (or `--key`), each painted and presented into a
/// framebuffer file as on the device; prints the times and the heap. `--rest S` waits S seconds before and after the
/// moves (the RSS is read from outside then).
fn bench(args: &[String], buf: &mut [u32]) {
    let moves: usize = arg(args, "--moves").and_then(|m| m.parse().ok()).unwrap_or(60);
    let rest: u64 = arg(args, "--rest").and_then(|m| m.parse().ok()).unwrap_or(0);
    let key = arg(args, "--key").and_then(|k| parse_key(&k)).unwrap_or(Key::Right);
    // `--defer`: the moves as while a button is held (covers not decoded); `--arrive`: each move followed by the paint
    // that brings its cover, measured on its own; `--preload`: enables the background neighbor preloader and waits
    // `--settle-ms` (default 250) between steps like human single-stepping.
    let (defer, arrive, preload) = (args.iter().any(|a| a == "--defer"), args.iter().any(|a| a == "--arrive"), args.iter().any(|a| a == "--preload"));
    let settle_ms: u64 = arg(args, "--settle-ms").and_then(|m| m.parse().ok()).unwrap_or(250);
    let fb_path = std::env::temp_dir().join(format!("pocket-mini-fb-{}", std::process::id()));
    let t0 = cpu_now();
    let mut app = app_for(args);
    app.knows_delay = Duration::from_millis(180);
    let mut fb = fb::Framebuffer::file(&fb_path, app.w as u32, app.h as u32, 2, true).expect("framebuffer file");
    let scan = cpu_now() - t0;
    // The keys before the measured moves are painted one by one, as on the device (what they showed is in the caches).
    for k in arg(args, "--keys").unwrap_or_default().split(',').filter(|k| !k.is_empty()) {
        apply_keys(&mut app, k);
        app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
    }
    let t1 = cpu_now();
    let mut sent = tiles::Changed::default();
    let rects = app.paint_dirty(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32), false);
    let _ = send(&mut fb, &mut sent, buf, &app, rects, false);
    let first = cpu_now() - t1;
    let mut canvas_valid = true;
    let games: usize = app.systems.iter().map(|s| s.games.len()).sum();
    eprintln!("MARK rest-start live={:.2}MiB peak={:.2}MiB VmRSS={}kB", mib(LIVE.load(Relaxed)), mib(PEAK.load(Relaxed)), proc_status("VmRSS:"));
    std::thread::sleep(Duration::from_secs(rest));
    let (mut paint, mut present, mut arrived) = (Vec::new(), Vec::new(), Vec::new());
    let mut pending_steps = 0usize;
    if preload {
        app.schedule_preload();
        app.preload.settle(settle_ms.max(1500));
        app.drain_preload();
    }
    let decoded0 = app.art.decoded;
    for _ in 0..moves {
        app.defer = defer || arrive || preload;
        let a = cpu_now();
        let changed = app.key(key);
        let rects = app.paint_dirty(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32), canvas_valid && changed);
        let b = cpu_now();
        let _ = send(&mut fb, &mut sent, buf, &app, rects, canvas_valid && changed);
        let c = cpu_now();
        canvas_valid = true;
        paint.push(b - a);
        present.push(c - b);
        if app.pending {
            pending_steps += 1;
        }
        if (arrive || preload) && app.pending {
            let d = cpu_now();
            app.defer = false;
            let rects = app.paint_dirty(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32), canvas_valid);
            let _ = send(&mut fb, &mut sent, buf, &app, rects, canvas_valid);
            arrived.push(cpu_now() - d);
        }
        if preload {
            app.schedule_preload();
            app.preload.settle(settle_ms);
            app.drain_preload();
        }
    }
    if preload {
        app.preload.stop();
    }
    eprintln!("MARK moves-done live={:.2}MiB peak={:.2}MiB VmRSS={}kB VmHWM={}kB", mib(LIVE.load(Relaxed)), mib(PEAK.load(Relaxed)), proc_status("VmRSS:"), proc_status("VmHWM:"));
    std::thread::sleep(Duration::from_secs(rest));
    let ms = |v: &mut Vec<Duration>, q: f64| {
        v.sort();
        v.get(((v.len() as f64 - 1.0) * q).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    };
    println!(
        "arrive_p50_ms={:.2} pending_steps={pending_steps} games={games} systems={} scan_ms={:.1} first_paint_ms={:.1} moves={moves} paint_p50_ms={:.2} paint_p95_ms={:.2} paint_max_ms={:.2} present_p50_ms={:.2} covers_decoded={} colours_known={} spines_cached={} ({:.2}MiB) fronts_cached={} ({:.2}MiB) heap_live={:.2}MiB heap_peak={:.2}MiB VmHWM={}kB",
        ms(&mut arrived, 0.5),
        app.systems.len(),
        scan.as_secs_f64() * 1000.0,
        first.as_secs_f64() * 1000.0,
        ms(&mut paint, 0.5),
        ms(&mut paint, 0.95),
        ms(&mut paint, 1.0),
        ms(&mut present, 0.5),
        app.art.decoded - decoded0,
        app.art.colour_entries(),
        app.art.spines.len(),
        mib(app.art.spines.bytes()),
        app.art.fronts.len(),
        mib(app.art.fronts.bytes()),
        mib(LIVE.load(Relaxed)),
        mib(PEAK.load(Relaxed)),
        proc_status("VmHWM:"),
    );
    let _ = std::fs::remove_file(&fb_path);
}

/// The built-in player's picture, every look on a GBA (240x160) and a SNES (256x224) frame scaled to the screen
/// (fit Aspect): `--frames N` frames each (default 300), the time from the core's frame to the picture in the page, as
/// the player sends it now (`present_rows`: row by row into the page) and as it did before (`--legacy` too: scaled
/// into the 750 x 560 canvas, then the canvas's rectangle copied into the page). `--fb /dev/fb0`: into the device's
/// page that is not on screen, never panned to (nothing changes on the screen; stop the app that draws first);
/// default a framebuffer file in the temp folder. One line per look: p50, p95 and max in ms.
/// `pocket-mini pill OUT --sd CARD --size WxH [--percent N] [--urgent]`: a GBA picture (a calm made-up scene, 240 x 160)
/// scaled by the player's own plan for the card's Default picture and look, the low-battery notice laid over it by the
/// player's own `overlay_pill`, in the card's letters, size and colours. For the proof sheets.
fn pill_shot(args: &[String]) {
    let out = args.get(2).cloned().unwrap_or_else(|| "pill.png".into());
    let (pw, ph) = size_of(args);
    let sd = sd_of(args);
    let data = data_dir(&sd);
    let settings = settings::Settings::load(&data);
    words::set(settings.lang.unwrap_or(pocket_ui::i18n::Lang::En));
    let percent: u8 = arg(args, "--percent").and_then(|n| n.parse().ok()).unwrap_or(10);
    let urgent = args.iter().any(|a| a == "--urgent");
    let prefs = core::Prefs::load_for(&data, "gba");
    let (mut canvas, r) = sample_game(&prefs, pw, ph);
    let mut menu_look = core::menu::Look::new(pw, ph, settings);
    let pill = menu_look.battery_pill(percent, urgent);
    let (rx, ry) = (r.x as usize, r.y as usize);
    let margin = (ph as usize / 40).max(6);
    core::play::overlay_pill(&pill, r.w as usize, r.h as usize, margin, &mut |dy, x, row| {
        let at = (ry + dy) * pw as usize + rx + x;
        canvas[at..at + row.len()].copy_from_slice(row);
    });
    if let Err(e) = save_png(&out, &canvas, pw, ph) {
        eprintln!("{out}: {e}");
        std::process::exit(1);
    }
    println!("pill {}x{} at {pw}x{ph}, game {}x{} at {},{}", pill.w, pill.h, r.w, r.h, r.x, r.y);
}

/// A game picture as the player shows it at `pw` x `ph` (a sky, hills and bricks at 240 x 160, the player's fit and
/// look for the GBA): the canvas and where the game is.
fn sample_game(prefs: &core::Prefs, pw: u32, ph: u32) -> (Vec<u32>, core_video::Rect) {
    use core_video::{BlitPlan, PixelFormat};
    let (sw, sh) = (240u32, 160u32);
    let mut frame = Vec::with_capacity((sw * sh * 2) as usize);
    for y in 0..sh {
        for x in 0..sw {
            let hill = 112 + ((x as f32 / 23.0).sin() * 9.0) as u32;
            let (r, g, b) = if y < hill {
                (40 + y / 4, 90 + y / 3, 200 - y / 3)
            } else if y < hill + 6 {
                (60, 170, 70)
            } else {
                let brick = ((x / 16) + (y / 8)) % 2;
                (150 + brick * 20, 95 + brick * 10, 60)
            };
            let c = ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3);
            frame.extend_from_slice(&c.to_le_bytes());
        }
    }
    let look = prefs.look.for_system_id("gba");
    let plan = BlitPlan::prepare(sw, sh, 1.5, pw, ph, prefs.fit.scale_mode(), look.core_look_for_system("gba", prefs.pt_strength), look.gba_lcd_colours_for_system("gba"));
    let mut canvas = vec![core_video::BLACK; (pw * ph) as usize];
    plan.blit_to_xrgb8888(&frame, sw as usize * 2, PixelFormat::Rgb565, &mut canvas, pw as usize);
    (canvas, plan.rect())
}

fn picture_arg(args: &[String], default: core::video::PictureLook) -> core::video::PictureLook {
    match arg(args, "--look").as_deref() {
        Some("sharp") => core::video::PictureLook::Sharp,
        Some("lcd") => core::video::PictureLook::Lcd,
        Some("lcdgba" | "lcd_gba") => core::video::PictureLook::LcdGba,
        Some("pt" | "pixeltrans" | "pixel_transparency") => core::video::PictureLook::PixelTransparency,
        Some("scanlines") => core::video::PictureLook::Scanlines,
        Some("clean") => core::video::PictureLook::Clean,
        _ => default,
    }
}

fn pt_strength_arg(args: &[String], default: core_video::PtStrength) -> core_video::PtStrength {
    match arg(args, "--pt-strength").as_deref() {
        Some("subtle") => core_video::PtStrength::Subtle,
        Some("authentic") => core_video::PtStrength::Authentic,
        Some("strong") => core_video::PtStrength::Strong,
        _ => default,
    }
}

fn pause_shot(args: &[String]) {
    let out = args.get(2).cloned().unwrap_or_else(|| "pause.png".into());
    let (pw, ph) = size_of(args);
    let sd = sd_of(args);
    let data = data_dir(&sd);
    let settings = settings::Settings::load(&data);
    words::set(settings.lang.unwrap_or(pocket_ui::i18n::Lang::En));
    let title = arg(args, "--title").unwrap_or_else(|| "Golden Sun".into());
    let line = arg(args, "--rom").and_then(|r| whereami::read(&data, std::path::Path::new(&r)));
    let mut prefs = core::Prefs::load_for(&data, "gba");
    prefs.look = picture_arg(args, prefs.look);
    prefs.pt_strength = pt_strength_arg(args, prefs.pt_strength);
    let (mut canvas, _) = sample_game(&prefs, pw, ph);
    let look_clock = settings.clock;
    let mut look = core::menu::Look::new(pw, ph, settings);
    core::menu::dim(&mut canvas, &look.pal());
    let mut c = pocket_ui::gfx::Canvas::new(&mut canvas, pw, ph);
    if args.iter().any(|a| a == "--keyboard") {
        let mut kb = whereami::keyboard(line.as_deref());
        kb.row = 2;
        kb.col = 3;
        look.note_keyboard(&mut c, &title, &kb);
    } else {
        let mut pause = core::menu::Pause::new(Vec::new());
        pause.where_line = line;
        if arg(args, "--pt-strength").is_some() {
            pause.view = core::menu::View::Main(5);
        } else if arg(args, "--look").is_some() {
            pause.view = core::menu::View::Main(4);
        }
        // The time as the player shows it, in Settings > Look & sound > Clock's format (14:55 unless pinned).
        let clock = if std::env::var_os("POCKET_MINI_CLOCK").is_some() { settings::clock_text(look_clock) } else { settings::clock_words(look_clock, 14, 55) };
        let status = core::menu::Status { battery: Some(battery::Charge { percent: 82, charging: false }), clock, brightness: Some(6) };
        core::menu::paint(&mut look, &mut c, &pause, &title, prefs.fit, prefs.look, prefs.pt_strength, core::video::LookScope::Gba, 1, 12, &status);
    }
    if let Err(e) = save_png(&out, &canvas, pw, ph) {
        eprintln!("{out}: {e}");
        std::process::exit(1);
    }
}

fn bench_video(args: &[String]) {
    use core_video::{BlitPlan, PixelFormat};
    if let Err(e) = core_video::verify_neon_parity() {
        eprintln!("NEON parity check FAILED: {e}");
        std::process::exit(2);
    }
    println!("neon_hw={} neon_parity=OK", core_video::has_arm_neon());
    let frames: usize = arg(args, "--frames").and_then(|n| n.parse().ok()).unwrap_or(300);
    let legacy = args.iter().any(|a| a == "--legacy");
    let scale_mode = match arg(args, "--fit").as_deref() {
        Some("integer") => core_video::ScaleMode::Integer,
        Some("full") => core_video::ScaleMode::Full,
        _ => core_video::ScaleMode::Aspect,
    };
    // `--pill`: the low-battery notice laid over every frame, as the player does while it shows (its cost per frame).
    let pill = args.iter().any(|a| a == "--pill").then(|| {
        let (fw, fh) = (752u32, 560u32);
        let (pw, ph) = ui::picture_for(fw, fh);
        core::menu::Look::new(pw, ph, settings::Settings::default()).battery_pill(9, false)
    });
    let cfg = config::Config::from_env();
    let file = std::env::temp_dir().join(format!("pocket-mini-fb-video-{}", std::process::id()));
    let mut fb = match arg(args, "--fb") {
        Some(dev) => {
            let mut fb = fb::Framebuffer::open(&dev, probe::setup(&cfg)).expect("framebuffer");
            fb.hidden = true;
            fb
        }
        None => {
            let (sw, sh) = if arg(args, "--size").is_some() || std::env::var_os("POCKET_MINI_SIZE").is_some() {
                size_of(args)
            } else {
                (752, 560)
            };
            fb::Framebuffer::file_with(&file, sw, sh, 3, probe::setup(&cfg)).expect("framebuffer file")
        }
    };
    let (fw, fh) = fb.size();
    let (pw, ph) = ui::picture_for(fw, fh);
    println!("video bench: {} ({fw}x{fh}, {} pages, picture {pw}x{ph}, fit {scale_mode:?}), {frames} frames each", fb.id, fb.pages);
    let mut canvas = vec![core_video::BLACK; (pw * ph) as usize];
    let q = |v: &mut Vec<f64>, p: f64| {
        v.sort_by(|a, b| a.total_cmp(b));
        v[((v.len() - 1) as f64 * p).round() as usize]
    };
    for (name, sys, sw, sh, aspect) in [
        ("GB 160x144", "gb", 160u32, 144u32, 10.0f32 / 9.0),
        ("GBC 160x144", "gbc", 160, 144, 10.0 / 9.0),
        ("GBA 240x160", "gba", 240, 160, 1.5),
        ("SNES 256x224", "snes", 256, 224, 4.0 / 3.0),
    ] {
        // Four different frames in turn (game-like: 8x8 tiles of a few hundred colours, a moving gradient).
        let pitch = sw as usize * 2;
        let src: Vec<Vec<u8>> = (0..4u32)
            .map(|f| {
                let mut v = Vec::with_capacity(pitch * sh as usize);
                for y in 0..sh {
                    for x in 0..sw {
                        let tile = ((x / 8) * 31 + (y / 8) * 17 + f * 5) % 61;
                        let c = (tile * 1031 + ((x + f * 3) & 7) * 3) as u16 ^ ((y as u16) << 5);
                        v.extend_from_slice(&c.to_le_bytes());
                    }
                }
                v
            })
            .collect();
        let scope = core::video::LookScope::of(sys);
        let pt_strength = pt_strength_arg(args, core_video::PtStrength::Authentic);
        for &look in core::video::PictureLook::choices_for(scope) {
            let plan = BlitPlan::prepare(
                sw,
                sh,
                aspect,
                pw,
                ph,
                scale_mode,
                look.core_look_for_system(sys, pt_strength),
                look.gba_lcd_colours_for_system(sys),
            );
            let r = plan.rect();
            let rect = (r.x as usize, r.y as usize, r.w as usize, r.h as usize);
            let mut now_ms = Vec::with_capacity(frames);
            let mut old_ms = Vec::with_capacity(frames);
            for i in 0..frames + 10 {
                let frame = &src[i % 4];
                let t = Instant::now();
                fb.present_rows(pw, ph, rect, |rows| {
                    let shared = &*rows;
                    // SAFETY: `blit_rows_shared` hands each picture row to exactly one thread, once.
                    plan.blit_rows_shared(frame, pitch, PixelFormat::Rgb565, &|dy, x, row| unsafe { shared.put_shared(dy, x, row) });
                    if let Some(p) = &pill {
                        core::play::overlay_pill(p, rect.2, rect.3, (ph as usize / 40).max(6), &mut |dy, x, row| rows.put(dy, x, row));
                    }
                });
                if i >= 10 {
                    now_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                }
            }
            if legacy {
                plan.clear_borders(&mut canvas, pw as usize);
                for i in 0..frames + 10 {
                    let frame = &src[i % 4];
                    let t = Instant::now();
                    plan.blit_to_xrgb8888(frame, pitch, PixelFormat::Rgb565, &mut canvas, pw as usize);
                    fb.present_dirty(&canvas, pw, ph, Some(&[(rect.0 as i32, rect.1 as i32, rect.2 as i32, rect.3 as i32)]));
                    if i >= 10 {
                        old_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
            let before = if legacy { format!(", before (canvas + copy) p50 {:.2} p95 {:.2} ms", q(&mut old_ms, 0.5), q(&mut old_ms, 0.95)) } else { String::new() };
            println!(
                "video {name:<12} -> {}x{} {:<18}: p50 {:.2} p95 {:.2} max {:.2} ms{before}",
                r.w,
                r.h,
                look.name(),
                q(&mut now_ms, 0.5),
                q(&mut now_ms, 0.95),
                q(&mut now_ms, 1.0)
            );
        }
    }
    let _ = std::fs::remove_file(&file);
}

/// Silent, RAM-isolated real-core benchmark: loads `--core-so <so>` and `--rom <rom>` with `--system <gb|gbc|gba>`,
/// runs `--warmup` + `--frames` frames with zero audio FDs and zero SD-card writes, measures core/blit/present/FPS
/// and optionally dumps the rendered picture to `--shot <out.png>`.
fn bench_core(args: &[String]) {
    use core_video::BlitPlan;
    if let Err(e) = core_video::verify_neon_parity() {
        eprintln!("NEON parity check FAILED: {e}");
        std::process::exit(2);
    }
    let core_so = PathBuf::from(arg(args, "--core-so").expect("--core-so required"));
    let rom = PathBuf::from(arg(args, "--rom").expect("--rom required"));
    let sys = arg(args, "--system").unwrap_or_else(|| "gba".into());
    let look = picture_arg(args, core::video::PictureLook::Clean).for_system_id(&sys);
    let pt_strength = pt_strength_arg(args, core_video::PtStrength::Authentic);
    let scale_mode = match arg(args, "--fit").as_deref() {
        Some("integer") => core_video::ScaleMode::Integer,
        Some("full") => core_video::ScaleMode::Full,
        _ => core_video::ScaleMode::Aspect,
    };
    let warmup: usize = arg(args, "--warmup").and_then(|n| n.parse().ok()).unwrap_or(120);
    let frames: usize = arg(args, "--frames").and_then(|n| n.parse().ok()).unwrap_or(300);
    let do_pan = args.iter().any(|a| a == "--pan");
    let shot = arg(args, "--shot");

    let tmp_root = std::env::temp_dir().join(format!("pocket-mini-cbench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_root);
    let save_dir = tmp_root.join("saves");
    let unpack_dir = tmp_root.join("tmp");
    let _ = std::fs::create_dir_all(&save_dir);
    let _ = std::fs::create_dir_all(&unpack_dir);
    let bios_dir = arg(args, "--bios").map(PathBuf::from).unwrap_or_else(|| tmp_root.join("bios"));
    let _ = std::fs::create_dir_all(&bios_dir);

    let mut core = core::host::Core::open(&core_so).expect("open core");
    let core_name = core_registry::normalize_core_name(&core_so.to_string_lossy());
    let options = core_registry::CoreOptionsMap::new(&core_name, &sys);
    let dirs = core::host::Dirs { system: bios_dir, save: save_dir, unpack: unpack_dir, options };
    let mut av = core.load(&rom, dirs).expect("load rom");

    let cfg = config::Config::from_env();
    let fb_file = tmp_root.join("fb.raw");
    let mut fb = match arg(args, "--fb") {
        Some(dev) => {
            let mut fb = fb::Framebuffer::open(&dev, probe::setup(&cfg)).expect("framebuffer");
            fb.vsync = fb::Vsync::Off;
            fb.hidden = !do_pan;
            fb
        }
        None => {
            let (sw, sh) = if arg(args, "--size").is_some() || std::env::var_os("POCKET_MINI_SIZE").is_some() {
                size_of(args)
            } else {
                (752, 560)
            };
            let mut fb = fb::Framebuffer::file_with(&fb_file, sw, sh, 3, probe::setup(&cfg)).expect("fb file");
            fb.vsync = fb::Vsync::Off;
            fb
        }
    };
    let (fw, fh) = fb.size();
    let (pw, ph) = ui::picture_for(fw, fh);
    let mut plan: Option<BlitPlan> = None;
    let mut rect = (0usize, 0usize, pw as usize, ph as usize);

    let mut core_us = Vec::with_capacity(frames);
    let mut blit_us = Vec::with_capacity(frames);
    let mut present_us = Vec::with_capacity(frames);
    let mut frame_us = Vec::with_capacity(frames);

    // Optional button tap during warmup to get past title screens (only if --press-start is set).
    let press_start = args.iter().any(|a| a == "--press-start");
    let start_bit = 1u16 << core::host::pad::START;
    let a_bit = 1u16 << core::host::pad::A;

    println!("neon_hw={} neon_parity=OK", core_video::has_arm_neon());
    let mut clock = core::clock::GameClock::device();
    let live_pan = do_pan && arg(args, "--fb").as_deref() == Some("/dev/fb0");
    if live_pan {
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            handle(sig, on_term);
        }
        clock.play(core::video::LookScope::of(&sys), look);
    }
    let mut wall_start = Instant::now();
    let mut cpu_start = cpu_now();
    let mut sample = None;
    for i in 0..warmup + frames {
        if QUIT.load(Relaxed) {
            drop(clock);
            core.close();
            let _ = std::fs::remove_dir_all(&tmp_root);
            std::process::exit(1);
        }
        if i == warmup {
            if live_pan {
                sample = clock.sample();
            }
            wall_start = Instant::now();
            cpu_start = cpu_now();
        }
        let pad = if press_start && i < warmup && (i % 60 >= 5 && i % 60 < 12) {
            if (i / 60) % 2 == 0 { start_bit } else { a_bit }
        } else {
            0
        };
        let t0 = Instant::now();
        core.run(pad, true);
        let t1 = Instant::now();
        let (fresh, changed, fw_src, fh_src, fmt, rot) = core::host::with(|s| {
            let ch = std::mem::take(&mut s.av_changed);
            if ch {
                av = s.av;
            }
            (s.fresh, ch, s.raw.w, s.raw.h, s.raw.pixel_format(), s.raw.rotation_enum())
        });
        let _ = changed;
        let mut this_blit = Duration::ZERO;
        if fresh && fw_src > 0 && fh_src > 0 {
            let raw_aspect = av.geometry.aspect_ratio;
            let eff_aspect = if rot.swaps_axes() && raw_aspect > 0.01 { 1.0 / raw_aspect } else { raw_aspect };
            let core_look = look.core_look_for_system(&sys, pt_strength);
            let gba_lcd = look.gba_lcd_colours_for_system(&sys);
            if !plan.as_ref().is_some_and(|p| p.matches(fw_src, fh_src, eff_aspect, pw, ph, scale_mode, core_look, gba_lcd, rot)) {
                let p = BlitPlan::prepare_rotated(fw_src, fh_src, eff_aspect, pw, ph, scale_mode, core_look, gba_lcd, rot);
                let r = p.rect();
                rect = (r.x as usize, r.y as usize, r.w as usize, r.h as usize);
                plan = Some(p);
            }
            if let Some(p) = plan.as_ref() {
                core::host::with(|s| {
                    fb.present_rows(pw, ph, rect, |rows| {
                        let tb0 = Instant::now();
                        let shared = &*rows;
                        // SAFETY: `blit_rows_shared` hands each picture row to exactly one thread, once.
                        p.blit_rows_shared(&s.raw.bytes, s.raw.pitch, fmt, &|dy, x, row| unsafe { shared.put_shared(dy, x, row) });
                        this_blit = tb0.elapsed();
                    });
                });
            }
        }
        let t2 = Instant::now();
        if i >= warmup {
            core_us.push((t1 - t0).as_secs_f64() * 1e6);
            blit_us.push(this_blit.as_secs_f64() * 1e6);
            present_us.push((t2 - t1).as_secs_f64() * 1e6);
            frame_us.push((t2 - t0).as_secs_f64() * 1e6);
        }
    }
    let wall = wall_start.elapsed();
    let cpu = cpu_now().saturating_sub(cpu_start);
    drop(clock);
    if let Some(sample) = sample {
        println!("{sample}");
    }

    if let Some(path) = shot {
        if let Some(p) = plan.as_ref() {
            let mut buf = vec![core_video::BLACK; (pw * ph) as usize];
            core::host::with(|s| {
                if s.raw.w > 0 && s.raw.h > 0 {
                    p.blit_to_xrgb8888(&s.raw.bytes, s.raw.pitch, s.raw.pixel_format(), &mut buf, pw as usize);
                }
            });
            save_png(&path, &buf, pw, ph).expect("save shot");
        }
    }

    let q = |v: &mut Vec<f64>, p: f64| {
        if v.is_empty() { return 0.0; }
        v.sort_by(|a, b| a.total_cmp(b));
        v[((v.len() - 1) as f64 * p).round() as usize]
    };
    let avg = |v: &[f64]| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
    let target_fps = if av.timing.fps > 10.0 { av.timing.fps } else { 60.0 };
    let budget_us = 1e6 / target_fps;
    // When pan waits for VBlank (~16.76 ms), count frames exceeding budget + 2 ms as late; unpaced: > budget_us.
    let late_thresh = if do_pan { budget_us + 2000.0 } else { budget_us };
    let late = frame_us.iter().filter(|&&us| us > late_thresh).count();
    let active_us_avg = avg(&core_us) + avg(&blit_us);
    let wall_fps = frames as f64 / wall.as_secs_f64().max(1e-6);
    let max_fps = 1e6 / active_us_avg.max(1.0);
    let cpu_pct = 100.0 * cpu.as_secs_f64() / wall.as_secs_f64().max(1e-6);
    println!(
        "core_bench sys={sys} core={} look={} fit={scale_mode:?} mode={} dst={}x{} rect={}x{} frames={frames} target_fps={target_fps:.2} wall_fps={wall_fps:.2} max_fps={max_fps:.1} core_avg_us={:.0} core_p95_us={:.0} blit_avg_us={:.0} blit_p50_us={:.0} blit_p95_us={:.0} present_p50_us={:.0} frame_p95_us={:.0} late={late} cpu_pct={cpu_pct:.1} VmRSS={}kB VmHWM={}kB",
        core.info.name,
        look.name(),
        if do_pan { "pan" } else { "unpaced" },
        pw,
        ph,
        rect.2,
        rect.3,
        avg(&core_us),
        q(&mut core_us, 0.95),
        avg(&blit_us),
        q(&mut blit_us.clone(), 0.50),
        q(&mut blit_us, 0.95),
        q(&mut present_us, 0.50),
        q(&mut frame_us, 0.95),
        proc_status("VmRSS:"),
        proc_status("VmHWM:"),
    );
    core.close();
    let _ = std::fs::remove_dir_all(&tmp_root);
}

/// The insert scene after `--keys` (which end on the game card): A, then every frame until the game would start,
/// painted and presented; prints the frame times and the heap, MARK lines around the frames (`insns1.sh`). Without
/// `--paced` the scene's clock steps 33 ms per frame (every frame of the scene, its CPU time). With `--paced` it runs as
/// on the device: on the real clock, each frame at its deadline (`timing::Pacer`, the device's timer), and the wall
/// time between frame starts is what is reported (the frame rate the player sees, frames skipped when painting is slow).
fn bench_insert(args: &[String], buf: &mut [u32]) {
    let paced = args.iter().any(|a| a == "--paced");
    let period = Duration::from_millis(config::Config::from_env().scene_ms);
    let (pacer, timer_note) = timing::probe();
    let fb_path = std::env::temp_dir().join(format!("pocket-mini-fb-{}", std::process::id()));
    let mut app = app_for(args);
    app.knows_delay = Duration::from_millis(180);
    let mut fb = fb::Framebuffer::file(&fb_path, app.w as u32, app.h as u32, 2, true).expect("framebuffer file");
    for k in arg(args, "--keys").unwrap_or_default().split(',').filter(|k| !k.is_empty()) {
        apply_keys(&mut app, k);
        app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
    }
    let rest: u64 = arg(args, "--rest").and_then(|m| m.parse().ok()).unwrap_or(0);
    let live0 = LIVE.load(Relaxed);
    eprintln!("MARK rest-start live={:.2}MiB peak={:.2}MiB", mib(live0), mib(PEAK.load(Relaxed)));
    std::thread::sleep(Duration::from_secs(rest));
    app.key(Key::A);
    let mut frames = Vec::new();
    let mut sent = tiles::Changed::default();
    let mut split: Vec<(Duration, Duration)> = Vec::new();
    let mut gaps = Vec::new();
    let mut first = Duration::ZERO;
    let mut t = Duration::ZERO;
    let t0 = Instant::now();
    let mut last_start: Option<Instant> = None;
    loop {
        let start = Instant::now();
        if let Some(l) = last_start {
            gaps.push(start - l);
        }
        last_start = Some(start);
        app.clock = if paced { None } else { Some(t) };
        let a = cpu_now();
        // As the device's loop paints a scene frame: `paint_dirty` (the scene says what of the screen it changed).
        let kept = !frames.is_empty() || !first.is_zero();
        let rects = app.paint_dirty(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32), kept);
        let b = cpu_now();
        let _ = send(&mut fb, &mut sent, buf, &app, rects, kept);
        let d = cpu_now() - a;
        // `--dump DIR`: every frame as it stands on the framebuffer's page on screen, DIR/frame-NNN.ppm.
        if let Some(dir) = arg(args, "--dump") {
            let (sw, sh) = fb.size();
            let mut ppm = format!("P6 {sw} {sh} 255\n").into_bytes();
            ppm.extend(fb.shown_picture().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(format!("{dir}/frame-{:03}.ppm", frames.len() + usize::from(!first.is_zero() || !frames.is_empty())), ppm);
        }
        if frames.is_empty() && first.is_zero() {
            first = d;
            if paced {
                app.mark_insert_presented();
            }
            eprintln!("MARK first-done");
        } else {
            frames.push(d);
            split.push((b - a, d - (b - a)));
        }
        if !app.step() {
            break;
        }
        if paced {
            pacer.until(start + period);
        }
        t += period;
    }
    let wall = t0.elapsed();
    eprintln!("MARK moves-done live={:.2}MiB peak={:.2}MiB", mib(LIVE.load(Relaxed)), mib(PEAK.load(Relaxed)));
    std::thread::sleep(Duration::from_secs(rest));
    let live_after = LIVE.load(Relaxed);
    let q = |v: &mut Vec<Duration>, p: f64| {
        v.sort();
        v.get(((v.len() as f64 - 1.0) * p).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    };
    let n_frames = frames.len() + 1;
    // `--per-frame`: every frame after the first, paint + present in µs (where in the scene the time goes).
    if args.iter().any(|a| a == "--per-frame") {
        let list: Vec<String> = split.iter().map(|(p, q)| format!("{}+{}", p.as_micros(), q.as_micros())).collect();
        eprintln!("per_frame_us={}", list.join(","));
    }
    let paint_sum: Duration = split.iter().map(|s| s.0).sum();
    let present_sum: Duration = split.iter().map(|s| s.1).sum();
    let paced_part = if paced {
        let over = gaps.iter().filter(|g| g.as_secs_f64() > period.as_secs_f64() + 0.0005).count();
        let n = gaps.len();
        format!(
            " paced: wall_ms={} fps={:.1} gap_p50_ms={:.2} gap_p95_ms={:.2} gap_max_ms={:.2} over_period={over}/{n} ({timer_note})",
            wall.as_millis(),
            n_frames as f64 / wall.as_secs_f64(),
            q(&mut gaps, 0.5),
            q(&mut gaps, 0.95),
            q(&mut gaps, 1.0),
        )
    } else {
        String::new()
    };
    println!(
        "insert frames={} scene_ms={} first_frame_ms={:.1} frame_p50_ms={:.2} frame_p95_ms={:.2} frame_max_ms={:.2} paint_mean_ms={:.2} present_mean_ms={:.2} heap_before={:.2}MiB heap_after={:.2}MiB heap_peak={:.2}MiB VmHWM={}kB started={}{paced_part}",
        n_frames,
        if paced { wall.as_millis() } else { t.as_millis() },
        first.as_secs_f64() * 1000.0,
        q(&mut frames, 0.5),
        q(&mut frames, 0.95),
        q(&mut frames, 1.0),
        paint_sum.as_secs_f64() * 1000.0 / split.len().max(1) as f64,
        present_sum.as_secs_f64() * 1000.0 / split.len().max(1) as f64,
        mib(live0),
        mib(live_after),
        mib(PEAK.load(Relaxed)),
        proc_status("VmHWM:"),
        app.start.as_ref().map_or("-".into(), |i| i.title.clone()),
    );
    let _ = std::fs::remove_file(&fb_path);
}

/// Benchmarks the post-game eject animation for `--rom <path>` (or the first game of the first system on the card),
/// paced in real time with `timing::Pacer` so real-device frame count, wall duration, and gaps can be measured without
/// touching `/dev/fb0`.
fn bench_eject(args: &[String], buf: &mut [u32]) {
    let paced = args.iter().any(|a| a == "--paced");
    let period = Duration::from_millis(config::Config::from_env().scene_ms);
    let (pacer, timer_note) = timing::probe();
    let fb_path = std::env::temp_dir().join(format!("pocket-mini-fb-eject-{}", std::process::id()));
    let mut app = app_for(args);
    app.knows_delay = Duration::from_millis(180);
    let mut fb = fb::Framebuffer::file(&fb_path, app.w as u32, app.h as u32, 2, true).expect("framebuffer file");
    let (sys, rom) = if let Some(r) = arg(args, "--rom").map(PathBuf::from) {
        let s = app.systems.iter().find(|s| s.games.iter().any(|g| g.path == r)).map(|s| s.name.clone()).unwrap_or_default();
        (s, r)
    } else {
        let s = app.systems.first().expect("at least one system");
        let g = s.games.first().expect("at least one game");
        (s.name.clone(), g.path.clone())
    };
    app.eject_to(&sys, &rom).expect("game on card");
    let mut frames = Vec::new();
    let mut gaps = Vec::new();
    let mut first = Duration::ZERO;
    let mut t = Duration::ZERO;
    let mut t_presented: Option<Instant> = None;
    let mut last_start: Option<Instant> = None;
    loop {
        let start = Instant::now();
        if let Some(l) = last_start {
            gaps.push(start - l);
        }
        last_start = Some(start);
        app.clock = if paced { None } else { Some(t) };
        let a = cpu_now();
        app.paint(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32));
        fb.present(buf, app.w as u32, app.h as u32);
        let d = cpu_now() - a;
        if frames.is_empty() && first.is_zero() {
            first = d;
            if paced {
                app.mark_eject_presented();
                t_presented = Some(Instant::now());
            }
        } else {
            frames.push(d);
        }
        if !app.step() {
            break;
        }
        if paced {
            pacer.until(start + period);
        }
        t += period;
    }
    let wall = t_presented.map_or(t, |t0| t0.elapsed());
    let q = |v: &mut Vec<Duration>, p: f64| {
        v.sort();
        v.get(((v.len() as f64 - 1.0) * p).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    };
    let n_frames = frames.len() + 1;
    println!(
        "eject frames={n_frames} wall_ms={} fps={:.1} first_frame_ms={:.1} frame_p50_ms={:.2} frame_p95_ms={:.2} frame_max_ms={:.2} gap_p50_ms={:.2} gap_p95_ms={:.2} gap_max_ms={:.2} VmHWM={}kB ({timer_note})",
        wall.as_millis(),
        n_frames as f64 / wall.as_secs_f64().max(0.001),
        first.as_secs_f64() * 1000.0,
        q(&mut frames, 0.5),
        q(&mut frames, 0.95),
        q(&mut frames, 1.0),
        q(&mut gaps, 0.5),
        q(&mut gaps, 0.95),
        q(&mut gaps, 1.0),
        proc_status("VmHWM:"),
    );
    let _ = std::fs::remove_file(&fb_path);
}

/// A painted frame to the framebuffer, as `paint_dirty` gave its rectangles (`None`: the whole picture). A shelf's
/// moves repaint their band (header, cases, board: three quarters of the screen at a page shift) though only about half
/// of it changes: there only the tiles that differ from the frame before go out (`tiles::Changed`; `kept` is
/// `paint_dirty`'s `prev_valid`). Everything else goes out as painted: the insert scene's rectangles are its changed
/// tiles already, and hashing a whole repainted page cost more than it saved (on the Mini's A7 under qemu a full hash
/// took as long as sending the page). Gives back what went out.
fn send(fb: &mut fb::Framebuffer, sent: &mut tiles::Changed, buf: &[u32], app: &ui::App, rects: Option<Vec<(i32, i32, i32, i32)>>, kept: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
    let (w, h) = (app.w as u32, app.h as u32);
    let rects = match (rects, app.screen) {
        (Some(r), ui::Screen::Shelf(_)) => sent.refine(buf, w as usize, h as usize, Some(&r), kept),
        (r, _) => {
            sent.forget();
            r
        }
    };
    fb.present_dirty(buf, w, h, rects.as_deref());
    rects
}

/// The game we started, kept on the card until we run again (then it has ended): our own play time for Recent.
#[derive(serde::Serialize, serde::Deserialize)]
struct Playing {
    system: String,
    title: String,
    path: PathBuf,
    start: u64,
}

fn playing_file(app: &App) -> PathBuf {
    app.data_dir.join("playing.json")
}

/// The seconds a game ran, as far as we can tell: the time from its start to now only when we were started again right
/// after it (`right_after`: alliumd starts the home screen's wrapper as the game ends), and at most 12 hours (a clock
/// that jumped or a night switched off counts nothing). Started from Allium's or OnionOS's Apps, the system's own menu
/// comes back after the game and we may be opened hours later: that wait is no play time (None: nothing counted).
fn session_secs(now: u64, start: u64, right_after: bool) -> Option<u64> {
    let secs = now.saturating_sub(start);
    (right_after && secs <= 12 * 3600).then_some(secs)
}

/// Started straight after a game: by the home screen's wrapper (`pak/home/allium-launcher.sh` sets `POCKET_MINI_HOME`),
/// which alliumd runs as the game ends. Never on OnionOS, whose own menu comes back after a game.
fn started_right_after_game(os: os::Os) -> bool {
    // The built-in player starts us itself as its game ends (`core::play::back_to_shelf`), on every system.
    if std::env::var_os(core::play::BACK_ENV).is_some() {
        std::env::remove_var(core::play::BACK_ENV);
        return true;
    }
    os != os::Os::Onion && std::env::var_os("POCKET_MINI_HOME").is_some()
}

/// Back from a game: its session into Recent (`session_secs`), and the way back to it on the shelf
/// (`ui::Screen::Eject`).
fn back_from_game(app: &mut App, right_after: bool) {
    let f = playing_file(app);
    let Some(p) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Playing>(&b).ok()) else { return };
    match session_secs(pocket_ui::play_time::now_secs(), p.start, right_after) {
        Some(secs) => {
            log(&format!("back from {} after {secs} s", p.path.display()));
            app.recents.record(&p.system, &p.title, &p.path, secs);
        }
        // Already in Recent from its start (with the time it started): only no time is added.
        None => log(&format!("back from {}: not started right after it, its time is not counted", p.path.display())),
    }
    let _ = std::fs::remove_file(&f);
    match app.eject_to(&p.system, &p.path) {
        Some(s) => log(&format!("eject: {} back to {s:?}", p.title)),
        None => log(&format!("eject: {} is not on the card, Home", p.path.display())),
    }
}

/// The log (launch.sh's stdout and stderr, `POCKET_MINI_LOG`) kept under 256 KiB: past that it becomes `.1` (the one
/// before is dropped) and this run writes a new one. Done here, not in launch.sh, so a start forks nothing.
fn rotate_log() {
    let Some(log) = std::env::var_os("POCKET_MINI_LOG").map(PathBuf::from) else { return };
    if std::fs::metadata(&log).map_or(true, |m| m.len() <= 256 * 1024) {
        return;
    }
    let mut old = log.clone().into_os_string();
    old.push(".1");
    if std::fs::rename(&log, &old).is_err() {
        return;
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
        use std::os::fd::AsRawFd;
        // SAFETY: stdout and stderr onto the new file; `f` is closed after, the copies stay.
        unsafe {
            libc::dup2(f.as_raw_fd(), 1);
            libc::dup2(f.as_raw_fd(), 2);
        }
    }
}

/// Paint and present times of the last frames, in the log every 30 frames with the memory.
#[derive(Default)]
struct Frames {
    paint: Vec<Duration>,
    present: Vec<Duration>,
    /// Wall time from the start of one painted frame to the next one's (only frames that follow within a second:
    /// moves and scenes, not the wait for a button).
    gap: Vec<Duration>,
    last: Option<Instant>,
    /// `POCKET_MINI_FRAMES_CSV=<file>`: every frame as a line (start ms, paint µs, present µs, gap µs or empty), for the
    /// device measurements' exact median and p95 over a minute of use. Written every 30 frames.
    csv: Option<(std::fs::File, String, Instant)>,
}

impl Frames {
    fn add(&mut self, at: Instant, paint: Duration, present: Duration) {
        let mut gap = None;
        if let Some(l) = self.last {
            let g = at - l;
            if g < Duration::from_secs(1) {
                self.gap.push(g);
                gap = Some(g);
            }
        }
        if let Some((_, line, t0)) = &mut self.csv {
            use std::fmt::Write as _;
            let _ = writeln!(line, "{},{},{},{}", (at - *t0).as_millis(), paint.as_micros(), present.as_micros(), gap.map(|g| g.as_micros().to_string()).unwrap_or_default());
        }
        self.last = Some(at);
        self.paint.push(paint);
        self.present.push(present);
        if self.paint.len() >= 30 {
            let q = |v: &mut Vec<Duration>, p: f64| {
                v.sort();
                v[((v.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1000.0
            };
            let slow = self.gap.iter().filter(|g| g.as_secs_f64() > 1.0 / 30.0 + 0.0005).count();
            let gaps = if self.gap.is_empty() {
                "no frame gaps".to_string()
            } else {
                let n = self.gap.len();
                format!("gap p50 {:.1} p95 {:.1} max {:.1} ms wall, {slow}/{n} over 33.3 ms", q(&mut self.gap, 0.5), q(&mut self.gap, 0.95), q(&mut self.gap, 1.0))
            };
            log(&format!(
                "frames: {} paint p50 {:.1} p95 {:.1} max {:.1} ms, present p50 {:.1} max {:.1} ms (thread CPU); {gaps}; VmRSS {} kB VmHWM {} kB; heap {:.1} MiB peak {:.1}",
                self.paint.len(),
                q(&mut self.paint, 0.5),
                q(&mut self.paint, 0.95),
                q(&mut self.paint, 1.0),
                q(&mut self.present, 0.5),
                q(&mut self.present, 1.0),
                proc_status("VmRSS:"),
                proc_status("VmHWM:"),
                mib(LIVE.load(Relaxed)),
                mib(PEAK.load(Relaxed)),
            ));
            self.paint.clear();
            self.present.clear();
            self.gap.clear();
            if let Some((f, line, _)) = &mut self.csv {
                use std::io::Write as _;
                let _ = f.write_all(line.as_bytes());
                line.clear();
            }
        }
    }
}

/// Whether the background cover/spine preloader should pause for the current screen: only during the insert scene or
/// case flip (never during ScreenScraper, box art, or RomM network tasks, nor during Eject Phase 1 spine warmup).
pub fn should_pause_preload(screen: ui::Screen) -> bool {
    matches!(screen, ui::Screen::Insert(_) | ui::Screen::Back(_, 0 | 1))
}

/// Computes the exact `poll()` timeout in milliseconds while idle: wakes only for the earliest real deadline
/// (pending deferred cover, debounced `case_knows` settle, OSD repaint, active background workers, 5-second good-start
/// mark, update check, battery poll, network retry, or the next clock minute boundary), or `-1` (block until input)
/// when nothing timed is pending.
#[allow(clippy::too_many_arguments)]
pub fn idle_timeout_ms(
    now: Instant,
    dirty: bool,
    pending: bool,
    repaint_at: Option<Instant>,
    knows_due: Option<Instant>,
    preload_busy: bool,
    knows_busy: bool,
    updates_busy: bool,
    battery_reading: bool,
    romm_busy: bool,
    art_worker_busy: bool,
    good_at: Option<Instant>,
    look_at: Option<Instant>,
    battery_due: Option<Instant>,
    net_due: Option<Instant>,
    secs_to_next_minute: Option<u64>,
) -> i32 {
    // Background results arrive after paint. Drain queued input but never sleep with a frame ready.
    if dirty || (pending && !preload_busy) {
        return 0;
    }
    let mut best_ms: Option<u64> = None;
    let mut cap = |ms: u64| {
        best_ms = Some(best_ms.map_or(ms, |b| b.min(ms)));
    };
    if pending && preload_busy {
        cap(12);
    } else if preload_busy {
        cap(30);
    }
    if knows_busy {
        cap(80);
    }
    if battery_reading {
        cap(100);
    }
    if updates_busy {
        cap(250);
    }
    if romm_busy || art_worker_busy {
        cap(500);
    }
    for deadline in [repaint_at, knows_due, good_at, look_at, battery_due, net_due].into_iter().flatten() {
        let ms = deadline.saturating_duration_since(now).as_millis().min(i32::MAX as u128) as u64;
        cap(ms);
    }
    if let Some(secs) = secs_to_next_minute {
        cap(secs.max(1).saturating_mul(1000));
    }
    best_ms.map_or(-1, |ms| ms.min(i32::MAX as u64) as i32)
}

/// The device: paint, wait for buttons, paint again; the insert scene's frames ~30 ms apart; then the game.
fn run(args: &[String]) {
    let started_at = Instant::now();
    let started_wall = std::time::SystemTime::now();
    let _ = T0.set(started_at);
    rotate_log();
    let cfg = config::Config::from_env();
    log(&format!("pocket-mini {} ({}) starting, pid {}, {}", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev"), std::process::id(), launch::now_rfc3339()));
    log(&cfg.describe());
    handle(libc::SIGCONT, on_cont);
    handle(libc::SIGTERM, on_term);
    handle(libc::SIGINT, on_term);
    let sd = sd_of(args);
    let mut fb = match fb::Framebuffer::open(&cfg.fb, probe::setup(&cfg)) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("framebuffer {}: {e}", cfg.fb));
            std::process::exit(2);
        }
    };
    log(&fb.info());
    let fb_id = fb.id.clone();
    let vsync = fb::vsync_choice(cfg.vsync, cfg.vsync_on, &fb_id, || fb.vsync_offered());
    fb.vsync = vsync;
    // The picture as big as the screen allows: 750 x 560 on the Mini Flip and the Mini v4 (a 752-wide mode leaves two
    // columns black), 640 x 480 on the Mini Plus. $POCKET_MINI_SIZE (the host's simulation) says otherwise.
    let (fw, fh) = fb.size();
    let (pw, ph) = if std::env::var_os("POCKET_MINI_SIZE").is_some() { size_of(args) } else { ui::picture_for(fw, fh) };
    log(&format!("picture {pw}x{ph} on the {fw}x{fh} screen"));
    let mut picture = vec![0u32; (pw * ph) as usize];
    let buf = &mut picture[..];
    let mut buttons = match input::Buttons::open(&cfg.inputs, input::Keymap::new(&cfg.keys), cfg.menu_on_release) {
        Ok(b) => b,
        Err(e) => {
            log(&format!("buttons {:?}: {e}", cfg.inputs));
            std::process::exit(3);
        }
    };
    buttons.trace = cfg.trace;
    log(&format!("buttons: {}", buttons.names().join(", ")));
    // Explain the move before opening a database or writing any settings
    // in the old folder. Direct play returns here for the same instructions.
    if migration_notice(&sd, &data_dir(&sd), buf, pw, ph) {
        fb.present(buf, pw, ph);
        while !QUIT.load(Relaxed) {
            if buttons.wait(500).iter().any(|k| matches!(k, input::Key::B | input::Key::Menu)) { break; }
            if RESUMED.swap(false, Relaxed) { fb.present(buf, pw, ph); }
        }
        return;
    }
    // The system on the card (os.rs): on OnionOS games start through its runtime (`start_on_onion`).
    let os = os::detect(&sd);
    let mut app = app_for(args);
    app.set_screen(pw, ph);
    // A restore a stop left half done is finished (or rolled back) before any game or sync (`savecare`).
    match savecare::recover(&sd, &app.data_dir) {
        Ok(Some(what)) => log(&format!("save care: an unfinished restore was {what}")),
        Ok(None) => {}
        Err(e) => log(&format!("save care: {e}")),
    }
    if app.home_is_on() {
        log(&format!("home screen: pocket-ui mini{}", if std::env::var_os("POCKET_MINI_HOME").is_some() { " (started by alliumd)" } else { "" }));
        if buttons.held().contains(&input::Key::Menu) {
            // MENU held while we start: Allium's own list, before anything is painted (the way out that needs no picture).
            log("MENU held at the start: Allium's list");
            home::ask_for_allium();
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            fb.settle();
            std::process::exit(0);
        }
    }
    app.battery = battery::Battery::polling();
    if let Some(updates) = &app.updates {
        log(&format!("updates: {} on the card, channel {}{}", updates.current, updates.url, match updates.get() {
            updui::State::RolledBack(v) => format!("; {v} did not start, launch.sh took it back"),
            _ => String::new(),
        }));
    }
    log(&format!("wi-fi: {:?} ({}), box art {}", net::state(), probe::model(), if !app.wifi { "not shown" } else if app.settings.box_art { "on" } else { "off" }));
    let mut look_at: Option<Instant> = None;
    let games: usize = app.systems.iter().map(|s| s.games.len()).sum();
    log(&format!("card {}: {} systems, {games} games, scan + shelf {} ms", sd.display(), app.systems.len(), started_at.elapsed().as_millis()));
    back_from_game(&mut app, started_right_after_game(os));
    if let Ok(reason) = std::env::var("POCKET_MINI_FAILURE") {
        std::env::remove_var("POCKET_MINI_FAILURE");
        buttons.flush();
        fb.clear_and_settle();
        fb.invalidate();
        // The game it was about comes along (`core::play::back_failed`): the page and its A are for that game alone.
        let game = ui::FailedGame::take_env();
        app.recover(reason, game);
    } else if let (Some(path), Ok(core)) = (std::env::var_os("POCKET_MINI_NEXT"), std::env::var("POCKET_MINI_NEXT_CORE")) {
        std::env::remove_var("POCKET_MINI_NEXT");
        std::env::remove_var("POCKET_MINI_NEXT_CORE");
        app.choose_game(std::path::Path::new(&path), core);
    }
    // A card never set up here: the short guide first (language and look, companion, built-in player), once.
    if app.offer_setup() {
        log("first start: the setup guide");
    }
    app.defer = true;
    app.knows_delay = Duration::from_millis(180);
    let fixed_clock = std::env::var_os("POCKET_MINI_CLOCK").is_some();
    let mut dirty = true;
    let mut canvas_valid = false;
    let mut sent = tiles::Changed::default();
    let mut last_minute = pocket_ui::play_time::now_secs() / 60;
    let mut first = true;
    let mut post_start_done = false;
    let mut pacer: Option<timing::Pacer> = None;
    let mut allium: Option<launch::Allium> = None;
    let mut good = cfg.starts_file.is_none();
    let mut frames = Frames::default();
    if let Some(p) = std::env::var_os("POCKET_MINI_FRAMES_CSV") {
        match std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            Ok(f) => frames.csv = Some((f, String::new(), Instant::now())),
            Err(e) => log(&format!("frames csv {}: {e}", std::path::Path::new(&p).display())),
        }
    }
    let mut frame_at = Instant::now();
    // When Allium's volume/brightness bar has gone (it shows for 1 s after the last change): paint once over it.
    let mut repaint_at: Option<Instant> = None;
    let mut index_read = false;
    let mut confirmed = false;
    loop {
        if QUIT.load(Relaxed) {
            // Asked to stop (power off): a clean end, not a failed start.
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            log("asked to stop");
            fb.settle();
            std::process::exit(0);
        }
        if RESUMED.swap(false, Relaxed) {
            // Allium stopped us for sleep or the closed lid and let us go on: what was pressed meanwhile is dropped,
            // the screen painted again (the panel was off; another program may have drawn).
            log("continued after a stop: repaint");
            buttons.flush();
            canvas_valid = false;
            fb.invalidate();
            app.invalidate_canvas();
            dirty = true;
        }
        if !good && (started_at.elapsed() > Duration::from_secs(5)) {
            // This start is good: launch.sh's count of starts that went wrong begins again.
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            good = true;
        }
        if good && !confirmed {
            confirmed = true;
            if let Some(u) = &app.updates {
                if let Some(v) = update::confirm(&u.pak, &app.data_dir, started_wall) {
                    log(&format!("update {v} confirmed: it came up (the version before stays as .prev)"));
                }
            }
        }
        if dirty {
            frame_at = Instant::now();
            let a = cpu_now();
            let rects = app.paint_dirty(&mut pocket_ui::gfx::Canvas::new(buf, app.w as u32, app.h as u32), canvas_valid);
            let b = cpu_now();
            let _ = send(&mut fb, &mut sent, buf, &app, rects, canvas_valid);
            if matches!(app.screen, ui::Screen::Eject(_)) && app.eject_frames == 1 {
                app.mark_eject_presented();
            } else if matches!(app.screen, ui::Screen::Insert(_)) && app.insert_frames == 1 {
                app.mark_insert_presented();
            }
            canvas_valid = app.keeps_canvas();
            if cfg.frames {
                frames.add(frame_at, b - a, cpu_now() - b);
            }
            dirty = false;
            if first {
                log(&format!("first frame after {} ms (paint {:.1} ms CPU)", started_at.elapsed().as_millis(), (b - a).as_secs_f64() * 1000.0));
                first = false;
            }
            if !app.animating() {
                app.schedule_preload();
            }
        }
        if !first && !post_start_done && !app.animating() {
            // Non-essential startup probes, logging, sound player fork, and Allium config parsing happen after frame 1
            // so the user sees the shelf immediately at power on.
            post_start_done = true;
            for l in probe::device_lines() {
                log(&l);
            }
            if pacer.is_none() {
                let (p, timer_note) = timing::probe();
                log(&timer_note);
                pacer = Some(p);
            }
            log(&fb.vsync_probe());
            log(&os::describe(&sd));
            let a = allium.get_or_insert_with(|| launch::Allium::new(&sd));
            log(&a.describe());
            log(&launch::launcher_state(&a.base));
            let dsp = std::env::var("POCKET_MINI_DSP").unwrap_or_else(|_| "/dev/dsp".into());
            let setting = std::env::var("POCKET_MINI_SOUND_PRELOAD").ok();
            let has_fifo = dsp == "/dev/dsp" && sound::has_audio_fifo(std::path::Path::new(sound::AUDIO_FIFO_DIR));
            let ways = sound::ways_for(setting.as_deref(), has_fifo, sound::has_padsp(&sd));
            log(&format!(
                "sound: {} ({dsp}), player ways {ways:?} (POCKET_MINI_SOUND_PRELOAD {setting:?}, {}){}",
                if app.settings.sounds { "on" } else { "off" },
                probe::model(),
                std::env::var("POCKET_MINI_HAD_PRELOAD").map(|p| format!("; started again without the starter's LD_PRELOAD={p}")).unwrap_or_default()
            ));
            std::env::remove_var("POCKET_MINI_HAD_PRELOAD");
            app.sounds = sound::Sounds::start(app.settings.sounds, sound::PlayerCmd::this_program(&dsp, ways));
        }
        if app.boxart.take_fresh() {
            // A new cover makes its case again; a changed count on Settings is painted.
            dirty |= app.take_boxart() || matches!(app.screen, ui::Screen::Settings(..));
        }
        if app.scraper.take_fresh() {
            // A new spine or cover makes its case again.
            dirty |= app.take_scraper() || matches!(app.screen, ui::Screen::Settings(..));
        }
        app.battery.poll();
        if app.battery.take_fresh() {
            dirty = true;
        }
        if app.romm_fresh() {
            dirty = true;
        }
        if app.wifi_fresh() {
            app.invalidate_canvas();
            dirty = true;
        }
        if app.pocket_sync_fresh() {
            app.invalidate_canvas();
            dirty = true;
        }
        let romm_downloading = app.romm.download.as_ref().is_some_and(|d| d.result.lock().unwrap().is_none());
        if romm_downloading {
            // Wi-Fi gone in the middle: the download stops cleanly (its part stays for the next try).
            if !net::up() {
                app.romm.stop_download();
            }
            // Its progress on the page, twice a second.
            if matches!(app.screen, ui::Screen::Romm(_)) && frame_at.elapsed() >= Duration::from_millis(500) {
                app.invalidate_canvas();
                dirty = true;
            }
        }
        if app.updates.as_ref().is_some_and(|u| u.take_fresh()) {
            app.invalidate_canvas();
            dirty = true;
        }
        if let Some(u) = &app.updates {
            if let updui::State::Restarting(v) = u.get() {
                if !dirty {
                    // The new version is in place: the app's launch.sh again, in this process (alliumd still sees its
                    // app running), which starts it; launch.sh takes it back if it does not come up.
                    log(&format!("update {v} in place: restarting (VmHWM {} kB, heap peak {:.1} MiB)", proc_status("VmHWM:"), mib(PEAK.load(Relaxed))));
                    app.preload.stop();
                    app.boxart.stop();
                    app.scraper.stop();
                    app.romm.before_game();
                    app.sounds.close();
                    fb.settle();
                    if let Some(f) = &cfg.starts_file {
                        let _ = std::fs::remove_file(f);
                    }
                    let launch = u.pak.join("launch.sh");
                    if launch.is_file() {
                        use std::os::unix::process::CommandExt;
                        launch::restore_stdio(cfg.orig_fd);
                        let e = std::process::Command::new("/bin/sh").arg(&launch).current_dir(&u.pak).exec();
                        log(&format!("{}: {e}", launch.display()));
                    }
                    std::process::exit(0);
                }
            }
        }
        if !first && look_at.is_none() {
            // An update file on the card is installed at once; else a quiet look at the channel a little later.
            let card = app.updates.as_ref().is_some_and(|u| u.from_card());
            look_at = Some(if card { Instant::now() + Duration::from_secs(86_400) } else { Instant::now() + Duration::from_secs(8) });
        }
        if look_at.is_some_and(|t| Instant::now() >= t) {
            look_at = Some(Instant::now() + Duration::from_secs(update::EVERY));
            if let Some(u) = &app.updates {
                u.check(true);
            }
        }
        if !first && index_read {
            // Serialize background network workers (RomM -> box art -> ScreenScraper) so TLS/HTTP buffers never overlap
            // in RAM on the 128 MB handheld.
            if !app.animating() && !app.boxart.busy() && !app.scraper.busy() && app.romm.is_due(app.wifi) && !savecare::pending(&app.data_dir) {
                let (data, systems) = (app.data_dir.clone(), app.systems.clone());
                app.romm.tick(app.wifi, &data, &sd, &systems, &net::up, |c| Box::new(romm::Https::new(c)));
            }
            app.boxart.pause.store(app.animating(), Relaxed);
            app.tick_boxart(&net::up, || Box::new(boxart::Https::new()));
            app.scraper.pause.store(app.animating(), Relaxed);
            app.tick_scraper(&net::up, scraper_net);
        }
        let preload_paused = should_pause_preload(app.screen);
        app.preload.set_paused(preload_paused);
        if !preload_paused && app.drain_preload() && app.pending {
            dirty = true;
        }
        if !first && !index_read && !app.animating() {
            // Allium's index once, after the first picture (and after any startup eject animation), in one DB open.
            index_read = true;
            let a = allium.get_or_insert_with(|| launch::Allium::new(&sd));
            let (note, sessions) = a.read_index_and_sessions();
            log(&note);
            let visible_change = app.index_read(a.index.clone(), &sessions);
            // SQLite's reading is done: what it freed goes back.
            trim_heap();
            if visible_change {
                dirty = true;
                continue;
            }
        }
        if repaint_at.is_some_and(|t| Instant::now() >= t) {
            repaint_at = None;
            canvas_valid = false;
            fb.invalidate();
            app.invalidate_canvas();
            dirty = true;
            continue;
        }
        if app.animating() {
            // The scenes and the case turn run on the clock, a frame per period. Where the flips keep to the panel's
            // blank (fb.rs `Vsync`; on the Mini's "MStar FB0" the pan itself waits for it) the flip is the pacing:
            // a frame that is ready in time is shown at the next blank, the next one painted right after. Without it
            // (or a driver that reports a blank without waiting for it) `timing::Pacer` keeps to the scene's period.
            let wall_scene = matches!(app.screen, ui::Screen::Insert(_) | ui::Screen::Eject(_) | ui::Screen::Back(_, 0 | 1));
            if !(wall_scene && fb.vsync.paced()) || frame_at.elapsed() < Duration::from_millis(4) {
                let p = pacer.get_or_insert_with(|| {
                    let (p, timer_note) = timing::probe();
                    log(&timer_note);
                    p
                });
                p.until(frame_at + Duration::from_millis(cfg.scene_ms.max(1)));
            }
            let ejecting = matches!(app.screen, ui::Screen::Eject(_));
            let eject_ms = if ejecting { app.eject_elapsed().as_millis() } else { 0 };
            if ejecting {
                // Any button ends the way back at once (only that: the rest of what came is dropped).
                let keys = buttons.wait(0);
                if let Some(k) = keys.first() {
                    app.key(*k);
                    log(&format!("eject: ended by a button after {} frames", app.eject_frames));
                    dirty = true;
                    continue;
                }
            }
            app.step();
            if ejecting && !matches!(app.screen, ui::Screen::Eject(_)) {
                log(&format!("eject: done, {} frames in {} ms", app.eject_frames, eject_ms.max(ui::EJECT.as_millis())));
            }
            dirty = true;
            if let Some(it) = app.start.take() {
                // An unfinished restore whose copies do not read: no game starts until it is resolved.
                if let Err(e) = app.romm.prepare_launch(&sd, &app.data_dir) {
                    log(&format!("save care: {e}: {} not started", it.path.display()));
                    app.block(e);
                    continue;
                }
                let system = std::mem::take(&mut app.system_once);
                if !system && app.settings.builtin_player && start_in_player(&mut app, &it, &sd, os, &cfg, &mut fb, allium.as_ref(), args) {
                    continue;
                }
                if app.transfer.take().is_some() && app.settings.builtin_player {
                    app.recover("Game could not start".into(), Some(ui::FailedGame::of(&it)));
                    continue;
                }
                if os == os::Os::Onion {
                    start_on_onion(&mut app, &it, &sd, &cfg, &mut fb);
                    continue;
                }
                let a = allium.get_or_insert_with(|| launch::Allium::new(&sd));
                match a.plan(&it.title, &it.path, it.cover.as_deref(), &launch::now_rfc3339()) {
                    Ok(info) => {
                        if !cfg.dry {
                            if let Some(note) = a.ensure_indexed(&info, cfg.handover) {
                                log(&format!("{note} (VmHWM {} kB)", proc_status("VmHWM:")));
                            }
                        }
                        let way = a.way(&info, cfg.handover);
                        if !cfg.dry {
                            app.recents.record(&it.system, &it.title, &it.path, 0);
                            let p = Playing { system: it.system.clone(), title: it.title.clone(), path: it.path.clone(), start: pocket_ui::play_time::now_secs() };
                            let _ = std::fs::write(playing_file(&app), serde_json::to_vec(&p).unwrap_or_default());
                        }
                        app.preload.stop();
                        app.boxart.stop();
                        app.scraper.stop();
                        // No save is written from here on (a RomM sync under way finishes its write first).
                        app.romm.before_game();
                        app.sounds.close();
                        fb.clear_and_settle();
                        let e = a.start(&info, &way, cfg.dry, cfg.orig_fd);
                        log(&format!("could not start {}: {e}", it.path.display()));
                        app.romm.after_no_game();
                        let _ = std::fs::remove_file(playing_file(&app));
                        if !cfg.dry {
                            app.start_failed(&it, "Allium could not start the game");
                        }
                    }
                    Err(reason) => {
                        log(&format!("not started {}: {reason}", it.path.display()));
                        // Said on the screen at once, with what the Game check finds missing (never only in the log).
                        app.start_failed(&it, reason);
                    }
                }
            }
            continue;
        }
        // Sleep in poll() until input arrives or the exact earliest timed event is due: zero idle polling.
        let now = Instant::now();
        let good_at = (!good).then(|| started_at + Duration::from_secs(5));
        let boxart_on = app.wifi && app.settings.box_art && !app.romm.busy() && !app.scraper.busy();
        let scraper_on = app.wifi && app.screenscraper_built && app.settings.screenscraper && !app.romm.busy() && !app.boxart.busy();
        let net_due = match (app.boxart.next_due(boxart_on), app.scraper.next_due(scraper_on)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let secs_to_min = (!fixed_clock).then(|| 60 - (pocket_ui::play_time::now_secs() % 60));
        let wait_ms = idle_timeout_ms(
            now,
            dirty,
            app.pending,
            repaint_at,
            app.knows_due(),
            app.preload.busy(),
            app.knows.as_ref().is_some_and(|k| k.busy()),
            app.updates.as_ref().is_some_and(|u| u.busy()) || app.wifi_busy() || app.pocket_sync_busy(),
            app.battery.reading(),
            app.romm.busy() || romm_downloading,
            app.boxart.busy() || app.scraper.busy(),
            good_at,
            look_at,
            app.battery.next_due(),
            net_due,
            secs_to_min,
        );
        let keys = buttons.wait_presses(wait_ms);
        if keys.is_empty() && !app.animating() {
            app.tick_knows(Instant::now());
        }
        if app.knows.as_ref().is_some_and(|k| k.take_fresh()) && keys.is_empty() {
            app.invalidate_canvas();
            dirty = true;
        }
        if buttons.take_osd() {
            repaint_at = Some(Instant::now() + Duration::from_millis(1300));
        }
        if keys.is_empty() && app.pending {
            // Never flip `defer = false` on the main thread during interactive browsing: let the background
            // preloader decode covers/spines off-thread and trigger a fast non-blocking repaint when ready.
            if !should_pause_preload(app.screen) && app.drain_preload() {
                dirty = true;
                continue;
            }
            if !app.preload.busy() {
                app.schedule_preload();
                if !app.preload.busy() {
                    app.pending = false;
                }
            }
            continue;
        }
        if !keys.is_empty() && !good {
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            good = true;
        }
        if !keys.is_empty() {
            dirty |= app.press_batch(&keys);
        }
        if app.to_allium {
            log("MENU: back to Allium (we end, alliumd starts its list)");
            if app.home_is_on() {
                // The home screen's wrapper would start us again: it starts Allium's list this once.
                home::ask_for_allium();
            }
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            app.preload.stop();
            app.boxart.stop();
            app.scraper.stop();
            app.romm.before_game();
            app.sounds.close();
            fb.settle();
            std::process::exit(0);
        }
        // The clock: once a minute (skipped when POCKET_MINI_CLOCK pins it).
        if !fixed_clock {
            let minute = pocket_ui::play_time::now_secs() / 60;
            if minute != last_minute {
                last_minute = minute;
                dirty = true;
            }
        }
    }
}

/// A game in the built-in player (`core`), when Settings > Games > Built-in player is on and the system plays the
/// game with a RetroArch core whose file is on the card: what a start does before any game (Recent, playing.json, the
/// threads stopped, the sound player ended), then this program again as the player, in our place. False: not started
/// (no such core, or the start failed), and the game starts the system's way as with the player off.
#[allow(clippy::too_many_arguments)]
fn start_in_player(app: &mut App, it: &art::Item, sd: &std::path::Path, os: os::Os, cfg: &config::Config, fb: &mut fb::Framebuffer, allium: Option<&launch::Allium>, args: &[String]) -> bool {
    // A game whose file is gone is "Game not found" on this way too, as on the system's (`launch::Allium::plan`):
    // never handed to the player, which could only come back with "Game could not start".
    if !it.path.is_file() {
        log(&format!("built-in player: not started {}: Game not found", it.path.display()));
        app.start_failed(it, "Game not found");
        return true;
    }
    let core = match core::core_for_system(os, sd, &it.system, &it.path, allium) {
        Ok(c) => c,
        Err(e) => {
            log(&format!("built-in player: {e}: the system starts {}", it.path.display()));
            return false;
        }
    };
    if app
        .transfer
        .as_ref()
        .is_some_and(|name| *name != core_registry::normalize_core_name(&core.to_string_lossy()))
    {
        app.recover("Selected core changed".into(), Some(ui::FailedGame::of(it)));
        return true;
    }
    let req = core::play::Request {
        core,
        rom: it.path.clone(),
        title: it.title.clone(),
        system: it.system.clone(),
        cover: it.cover.clone(),
        sd: arg(args, "--sd"),
    };
    log(&format!("built-in player: {} with {} (VmHWM {} kB)", it.path.display(), req.core.display(), proc_status("VmHWM:")));
    if cfg.dry {
        log(&format!("built-in player: POCKET_MINI_DRY=1: not started ({:?})", req.args()));
        return false;
    }
    app.recents.record(&it.system, &it.title, &it.path, 0);
    let p = Playing { system: it.system.clone(), title: it.title.clone(), path: it.path.clone(), start: pocket_ui::play_time::now_secs() };
    let _ = std::fs::write(playing_file(app), serde_json::to_vec(&p).unwrap_or_default());
    app.preload.stop();
    app.boxart.stop();
    app.scraper.stop();
    app.romm.before_game();
    app.sounds.close();
    fb.clear_and_settle();
    if let Some(f) = &cfg.starts_file {
        let _ = std::fs::remove_file(f);
    }
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/proc/self/exe"));
    let mut launch = std::process::Command::new(exe);
    if app.transfer.is_some() {
        launch.env("POCKET_MINI_TRANSFER", "1");
    }
    let e = launch.args(req.args()).exec();
    log(&format!("built-in player: could not start ({e}): the system starts {}", it.path.display()));
    app.romm.after_no_game();
    let _ = std::fs::remove_file(playing_file(app));
    false
}

/// A game on OnionOS (`launch::Onion`): what a start on Allium does before the game (Recent, playing.json, the threads
/// stopped, the sound player ended), then the game left for OnionOS's runtime, which starts it once we have ended.
fn start_on_onion(app: &mut App, it: &art::Item, sd: &std::path::Path, cfg: &config::Config, fb: &mut fb::Framebuffer) {
    let onion = launch::Onion::new(sd);
    log(&onion.describe());
    if let Err(e) = onion.command(&it.path) {
        log(&format!("could not start {}: {e}", it.path.display()));
        app.start_failed(it, onion.refusal(&it.path));
        return;
    }
    if !cfg.dry {
        app.recents.record(&it.system, &it.title, &it.path, 0);
        let p = Playing { system: it.system.clone(), title: it.title.clone(), path: it.path.clone(), start: pocket_ui::play_time::now_secs() };
        let _ = std::fs::write(playing_file(app), serde_json::to_vec(&p).unwrap_or_default());
    }
    app.preload.stop();
    app.boxart.stop();
    app.scraper.stop();
    app.romm.before_game();
    app.sounds.close();
    fb.clear_and_settle();
    match onion.start(&it.path, cfg.dry) {
        Ok(()) => {
            log(&format!("OnionOS starts {} after us: ending (VmHWM {} kB)", it.path.display(), proc_status("VmHWM:")));
            if let Some(f) = &cfg.starts_file {
                let _ = std::fs::remove_file(f);
            }
            std::process::exit(0);
        }
        Err(e) => {
            log(&format!("could not start {}: {e}", it.path.display()));
            app.romm.after_no_game();
            let _ = std::fs::remove_file(playing_file(app));
            app.start_failed(it, "OnionOS could not start the game");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc3_external_data_shows_the_move_before_opening_a_card() {
        let root = std::env::temp_dir().join(format!("mini-move-{}", std::process::id()));
        let sd = root.join("card");
        let data = root.join("external");
        std::fs::create_dir_all(&sd).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("keep"), b"original").unwrap();
        let mut pixels = vec![0; 640 * 480];
        assert!(!migration_notice(&sd, &sd.join("nested/data"), &mut pixels, 640, 480));
        assert!(migration_notice(&sd, &data, &mut pixels, 640, 480));
        let ink = settings::Settings::default().colours.palette().text;
        for band in pixels[100 * 640..392 * 640].chunks_exact(47 * 640) {
            assert!(band.iter().filter(|&&c| c == ink).count() > 50);
        }
        assert!(savecare::ready(&sd, &data).is_err());
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 1);
        assert_eq!(std::fs::read(data.join("keep")).unwrap(), b"original");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// pocket-mini started again after a game (its playing.json there): the session goes into Recent and the way back
    /// to that game starts; without it, Home.
    #[test]
    fn back_from_a_game_the_way_back_starts_on_its_shelf() {
        let d = std::env::temp_dir().join(format!("mini-main-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Metroid Fusion (USA).gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let game = pocket_ui::library::Game { name: "Metroid Fusion".into(), path: rom.clone() };
        let sys = pocket_ui::library::System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![game] };
        let mut app = App::new(vec![sys], &d.join("data"));
        back_from_game(&mut app, true);
        assert_eq!(app.screen, ui::Screen::Home, "no game played: Home");
        let p = Playing { system: "gba".into(), title: "Metroid Fusion".into(), path: rom.clone(), start: pocket_ui::play_time::now_secs() - 60 };
        std::fs::write(playing_file(&app), serde_json::to_vec(&p).unwrap()).unwrap();
        back_from_game(&mut app, true);
        assert_eq!(app.screen, ui::Screen::Eject(ui::Shelf::System(0)));
        assert_eq!(app.recents.list.first().map(|r| r.path.clone()), Some(rom.clone()));
        assert!((60..=70).contains(&app.recents.list[0].play_secs), "{}", app.recents.list[0].play_secs);
        assert!(!playing_file(&app).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Started from Allium's or OnionOS's Apps, the system's own menu comes back after a game: opened again three hours
    /// later, those hours are no play time. The game was put into Recent at its start; the shelf still lands on it.
    #[test]
    fn opened_later_from_the_apps_the_wait_is_no_play_time() {
        assert_eq!(session_secs(10_000, 9_400, true), Some(600), "home screen: started right after the game");
        assert_eq!(session_secs(10_000 + 13 * 3600, 10_000, true), None, "a night switched off counts nothing");
        assert_eq!(session_secs(10_000 + 3 * 3600, 10_000, false), None, "opened from the Apps three hours later");
        let d = std::env::temp_dir().join(format!("mini-main-later-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Metroid Fusion (USA).gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let game = pocket_ui::library::Game { name: "Metroid Fusion".into(), path: rom.clone() };
        let sys = pocket_ui::library::System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![game] };
        let mut app = App::new(vec![sys], &d.join("data"));
        let start = pocket_ui::play_time::now_secs() - 3 * 3600;
        app.recents.record("gba", "Metroid Fusion", &rom, 0);
        let p = Playing { system: "gba".into(), title: "Metroid Fusion".into(), path: rom.clone(), start };
        std::fs::write(playing_file(&app), serde_json::to_vec(&p).unwrap()).unwrap();
        back_from_game(&mut app, false);
        assert_eq!(app.recents.list[0].play_secs, 0, "three hours in the system's menu are no play time");
        assert_eq!(app.screen, ui::Screen::Eject(ui::Shelf::System(0)), "the shelf still lands on the game");
        assert!(!playing_file(&app).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The built-in player on and the game's file gone (its core there): "Game not found" at once, with the file the
    /// Game check misses and no A that would start it again; nothing is handed to the player.
    /// (Revert-proof: without the file check before the player the start goes on to the player, which could only come
    /// back with "Game could not start".)
    #[test]
    fn a_missing_game_with_the_builtin_player_on_is_game_not_found() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = std::env::temp_dir().join(format!("mini-main-missing-player-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("RetroArch/.retroarch/cores")).unwrap();
        std::fs::write(d.join("RetroArch/.retroarch/cores/gpsp_libretro.so"), b"core").unwrap();
        let gone = d.join("Roms/GBA/QA Missing Game (USA).gba");
        std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
        assert!(core::core_for_system(os::Os::Allium, &d, "gba", &gone, None).is_ok(), "the player has a core for it");
        let game = pocket_ui::library::Game { name: "QA Missing Game".into(), path: gone.clone() };
        let sys = pocket_ui::library::System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![game] };
        let mut app = App::on_card(vec![sys], &d.join("data"), Some(&d));
        app.settings.builtin_player = true;
        let it = app.items(ui::Shelf::System(0))[0].clone();
        let mut cfg = config::Config::from(|_| None);
        cfg.dry = true;
        let mut fb = fb::Framebuffer::file(&d.join("fb"), app.w as u32, app.h as u32, 2, true).unwrap();
        assert!(start_in_player(&mut app, &it, &d, os::Os::Allium, &cfg, &mut fb, None, &[]), "answered here, not by the player");
        let help = app.shown_start_help().expect("the page says why at once");
        assert_eq!(help.reason, "Game not found");
        assert!(help.lines.iter().any(|(_, l)| l.contains("QA Missing Game (USA).gba")), "{:?}", help.lines);
        assert!(!help.way_on_a && help.way.is_none(), "no A for a game that is gone: {help:?}");
        assert!(app.recents.list.is_empty(), "nothing recorded for a game that never started");
        assert!(!playing_file(&app).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn idle_timeout_sleeps_until_exact_deadline_with_zero_polling() {
        let now = Instant::now();
        // Fully idle with fixed clock and no pending timers: blocks indefinitely (-1, zero wakeups/s).
        assert_eq!(idle_timeout_ms(now, false, false, None, None, false, false, false, false, false, false, None, None, None, None, None), -1);
        // A worker can finish after paint, clearing its busy flag and leaving no other reason to wake.
        // Present its result without waiting for a button, the clock or another background task.
        let bat = Some(now + Duration::from_secs(30));
        for (scanning, preloading, battery) in [(false, false, None), (false, false, bat), (true, false, bat), (false, true, bat)] {
            let wait = idle_timeout_ms(now, true, false, None, None, preloading, false, scanning, false, false, false, None, None, battery, None, None);
            assert_eq!(wait, 0, "a ready frame must not wait for input");
        }
        // Real clock 42 s before next minute, battery due in 30 s: sleeps 30 s (never wakes every 1 s).
        let ms = idle_timeout_ms(now, false, false, None, None, false, false, false, false, false, false, None, None, bat, None, Some(42));
        assert_eq!(ms, 30_000);
        // Next minute boundary is sooner (12 s) than battery (30 s): wakes at 12 s.
        let ms = idle_timeout_ms(now, false, false, None, None, false, false, false, false, false, false, None, None, bat, None, Some(12));
        assert_eq!(ms, 12_000);
        // Debounced case_knows deadline in 180 ms wins over 30 s battery.
        let knows_due = Some(now + Duration::from_millis(180));
        let ms = idle_timeout_ms(now, false, false, None, knows_due, false, false, false, false, false, false, None, None, bat, None, Some(42));
        assert_eq!(ms, 180);
        // Pending deferred cover wakes immediately (0 ms).
        assert_eq!(idle_timeout_ms(now, false, true, None, None, false, false, false, false, false, false, None, None, bat, None, Some(42)), 0);
        // Active preloader wakes promptly (30 ms) to drain ready neighbor covers into Art's LRU, then goes back to zero polling.
        assert_eq!(idle_timeout_ms(now, false, false, None, None, true, false, false, false, false, false, None, None, bat, None, Some(42)), 30);
        // Active case-knows thread wakes at 80 ms.
        assert_eq!(idle_timeout_ms(now, false, false, None, None, false, true, false, false, false, false, None, None, bat, None, Some(42)), 80);
        // OSD repaint deadline in 450 ms wins over 30 s battery.
        let osd = Some(now + Duration::from_millis(450));
        assert_eq!(idle_timeout_ms(now, false, false, osd, None, false, false, false, false, false, false, None, None, bat, None, Some(42)), 450);
    }

    #[test]
    fn preloader_only_pauses_during_insert_or_case_flip_never_for_shelf_or_eject() {
        assert!(!should_pause_preload(ui::Screen::Home));
        assert!(!should_pause_preload(ui::Screen::Shelf(ui::Shelf::System(0))));
        assert!(!should_pause_preload(ui::Screen::Eject(ui::Shelf::System(0))));
        assert!(should_pause_preload(ui::Screen::Insert(ui::Shelf::System(0))));
        assert!(should_pause_preload(ui::Screen::Back(ui::Shelf::System(0), 0)));
        assert!(should_pause_preload(ui::Screen::Back(ui::Shelf::System(0), 1)));
        assert!(!should_pause_preload(ui::Screen::Back(ui::Shelf::System(0), 2)));
    }

    #[test]
    fn host_menu_detection_hides_missing_host_and_shows_allium_or_onion() {
        let _env = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved_app = std::env::var_os("POCKET_MINI_APP");
        let saved_home = std::env::var_os("POCKET_MINI_HOME");
        std::env::remove_var("POCKET_MINI_APP");
        std::env::remove_var("POCKET_MINI_HOME");

        let d = std::env::temp_dir().join(format!("mini-host-menu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(!host_menu_available(&d), "plain card with no host OS hides host menu");

        std::env::set_var("POCKET_MINI_APP", "1");
        assert!(host_menu_available(&d), "launched from host Apps shows host menu");
        std::env::remove_var("POCKET_MINI_APP");

        std::fs::create_dir_all(d.join(".allium")).unwrap();
        assert!(host_menu_available(&d), "Allium card shows host menu");
        std::fs::remove_dir_all(d.join(".allium")).unwrap();

        std::fs::create_dir_all(d.join(".tmp_update/onionVersion")).unwrap();
        assert!(host_menu_available(&d), "OnionOS card shows host menu");

        std::fs::remove_dir_all(&d).unwrap();
        if let Some(v) = saved_app { std::env::set_var("POCKET_MINI_APP", v); }
        if let Some(v) = saved_home { std::env::set_var("POCKET_MINI_HOME", v); }
    }
}
