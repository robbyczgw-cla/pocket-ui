//! Part of the pocket-ui binary: the charge screen (`pocket_ui::charge_screen` has the rules and the story). Like safe
//! mode (`app_rescue`) it is its own small event loop before anything else is read or started: no game list, no
//! covers, no theme, no Wi-Fi, no sound, no game. The battery, its percentage and one line, on the dark page.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::charge_screen::{self as charge, Charge, Reading, Step};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::palette::pal;
use pocket_ui::text::{Face, Text};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use super::UserEvent;

/// The fill of a charging battery (the Battery page's graph green, `battery::CHARGE`).
const GREEN: u32 = 0x6fbf8a;
/// Under this the fill is in the alert colour.
const LOW: u8 = 15;
/// Where the Wi-Fi radios are (`POCKETUI_RFKILL` for tests).
fn rfkill_dir() -> PathBuf {
    std::env::var_os("POCKETUI_RFKILL").map_or_else(|| PathBuf::from("/sys/class/rfkill"), PathBuf::from)
}
fn wifi_note() -> PathBuf {
    std::env::var_os("POCKETUI_CHARGE_WIFI_NOTE").map_or_else(|| PathBuf::from(charge::WIFI_NOTE), PathBuf::from)
}
fn done_mark() -> PathBuf {
    std::env::var_os("POCKETUI_CHARGE_DONE").map_or_else(|| PathBuf::from(charge::DONE_MARK), PathBuf::from)
}
fn screen_flag() -> PathBuf {
    std::env::var_os("POCKETUI_CHARGE_FILE").map_or_else(|| PathBuf::from(charge::SCREEN_FLAG), PathBuf::from)
}
/// How long "Starting…" may wait for its frame before the screen ends anyway (the first frame was noted long before).
const START_FRAME_WAIT: Duration = Duration::from_millis(500);

/// The page: the battery in the middle, the figure under it, the line under that, the way on at the bottom.
fn paint(c: &mut Canvas, text: &mut Text, state: &Charge, now: Instant) {
    pocket_ui::palette::set_blend(0);
    c.clear(pal().void);
    let s = c.h as f32 / 1080.0;
    let px = |v: f32| (v * s).round() as i32;
    let (bw, bh, t, r) = (px(360.0), px(170.0), px(10.0).max(2), px(26.0));
    let (bx, by) = ((c.w - bw) / 2, c.h / 2 - px(150.0) - bh / 2);
    // The body: a rounded outline, its nub on the right.
    c.round_rect(bx, by, bw, bh, r, pal().chalk);
    c.round_rect(bx + t, by + t, bw - 2 * t, bh - 2 * t, (r - t).max(1), pal().void);
    c.round_rect(bx + bw + px(6.0), by + bh / 2 - px(34.0), px(18.0), px(68.0), px(6.0), pal().chalk);
    // The fill, as much of the inside as is charged (a sliver at 1 %, nothing without a reading).
    let reading = state.reading;
    if let Some(rd) = reading {
        let gap = px(10.0);
        let inner = bw - 2 * (t + gap);
        let w = (inner as f32 * rd.percent.min(100) as f32 / 100.0).round() as i32;
        let colour = if rd.percent < LOW { pal().alert } else { GREEN };
        if w > 0 {
            c.round_rect(bx + t + gap, by + t + gap, w.max(px(8.0)), bh - 2 * (t + gap), (r - t - gap).max(1), colour);
        }
    }
    // The figure, large.
    let figure = charge::percent_label(reading.as_ref());
    let fs = (110.0 * s) as u32;
    let fw = text.width(Face::Title, fs, &figure);
    let fy = by + bh + px(150.0);
    text.draw(c, Face::Title, fs, (c.w - fw) / 2, fy, pal().chalk, &figure);
    // The line under it: what the battery does, or what happens now.
    let line = match state.leaving {
        Some(Step::Start) => "Starting\u{2026}",
        Some(Step::PowerOff) => "Switching off\u{2026}",
        _ => charge::status_line(reading.as_ref()),
    };
    let ls = (40.0 * s) as u32;
    let lw = text.width(Face::Body, ls, line);
    text.draw(c, Face::Body, ls, (c.w - lw) / 2, fy + px(80.0), pal().quiet, line);
    // The way on, at the bottom; while Power is held, a bar fills toward the start.
    if state.leaving.is_none() {
        let hint = "Hold Power to start";
        let hs = (32.0 * s) as u32;
        let hw = text.width(Face::Body, hs, hint);
        let hy = c.h - px(90.0);
        text.draw(c, Face::Body, hs, (c.w - hw) / 2, hy, pal().dust, hint);
        if let Some(held) = state.held_for(now) {
            let k = (held.as_secs_f32() / charge::HOLD_TO_START.as_secs_f32()).min(1.0);
            let (lx, lw2, ly) = ((c.w - hw) / 2, hw, hy + px(24.0));
            c.round_rect(lx, ly, lw2, px(6.0), px(3.0), pal().pill);
            c.round_rect(lx, ly, ((lw2 as f32 * k) as i32).max(px(6.0)), px(6.0), px(3.0), pal().chalk);
        }
    }
}

struct ChargeApp {
    window: Option<Rc<Window>>,
    surface: pocket_ui::frame::Presenter<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    text: Text,
    state: Charge,
    screen: pocket_ui::sleep::Screen,
    battery: PathBuf,
    data_dir: PathBuf,
    next_read: Instant,
    drew_first: bool,
    /// The frame that says "Starting…" is on screen: the loop may end.
    drew_leaving: bool,
    /// When Start was told: the loop ends `START_FRAME_WAIT` later even without that frame.
    started_at: Option<Instant>,
    /// The power-off command failed or got no answer (set by its thread).
    power_off_failed: Arc<AtomicBool>,
    /// `charge-keep-wifi`: the radios are left alone.
    keep_wifi: bool,
    /// The input device whose Power press started the hold: when it goes away the hold ends, never a start
    /// (its release never comes, so the hold would reach its length and open the shelf).
    power_source: Option<usize>,
    exit_code: i32,
}

impl ChargeApp {
    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn step(&mut self, el: &ActiveEventLoop, step: Step) {
        match step {
            Step::Nothing => {}
            Step::Repaint => self.redraw(),
            Step::ScreenOn => {
                self.screen.on();
                self.redraw();
            }
            Step::ScreenOff => {
                println!("charge: screen off");
                self.screen.off();
            }
            Step::Start => {
                println!("charge: Power held: pocket-ui starts as usual");
                let back = charge::radio_back(&rfkill_dir(), &wifi_note());
                println!("charge: Wi-Fi radios back on: {back:?}");
                if let Err(e) = std::fs::write(done_mark(), b"") {
                    eprintln!("charge: couldn't leave {}: {e}", done_mark().display());
                }
                let _ = std::fs::remove_file(screen_flag());
                self.screen.on();
                self.drew_leaving = false;
                self.started_at = Some(Instant::now());
                self.redraw();
            }
            Step::PowerOff => self.power_off(el),
        }
    }

    /// The charger is gone: the radios as they were (so nothing saved at shutdown remembers them off), then off.
    fn power_off(&mut self, _el: &ActiveEventLoop) {
        let back = charge::radio_back(&rfkill_dir(), &wifi_note());
        println!("charge: charger unplugged, Wi-Fi radios back on {back:?}, switching off");
        self.screen.on();
        self.redraw();
        let cmd = std::env::var("POCKETUI_POWEROFF_CMD").unwrap_or_else(|_| "systemctl poweroff".into());
        // Like every other way to power off: no wake alarm left armed (`auto_off::disarm_before_power_off`).
        let rtc = pocket_ui::auto_off::Rtc::from_env();
        pocket_ui::auto_off::disarm_before_power_off(&rtc, &self.data_dir, "charge screen unplugged");
        pocket_ui::shutdown_log::event(&self.data_dir, &format!("charge screen, charger unplugged: running `{cmd}`"));
        // On a thread, under the power commands' time limit: a logind that doesn't answer (RG556 29.11.2026) must not
        // leave "Switching off…" on screen for ever with every key ignored.
        let (failed, data_dir) = (self.power_off_failed.clone(), self.data_dir.clone());
        std::thread::spawn(move || {
            let (ok, how) = pocket_ui::shutdown_log::run_and_describe(&cmd);
            pocket_ui::shutdown_log::event(&data_dir, &format!("charge screen: `{cmd}` {how}"));
            if !ok {
                rtc.reopen();
                pocket_ui::logs::unmark_clean(&data_dir);
                eprintln!("charge: couldn't power off ({how}); back to the charge screen");
                failed.store(true, Ordering::SeqCst);
            }
        });
    }

    fn button(&mut self, el: &ActiveEventLoop, button: Button, pressed: bool) {
        let now = Instant::now();
        let step = match (button, pressed) {
            (Button::Power, true) => {
                let s = self.state.power_pressed(now);
                // The bar under the hint starts to fill (only while lit: a dark screen lights at the release).
                if self.state.lit() {
                    self.redraw();
                }
                s
            }
            (Button::Power, false) => {
                let s = self.state.power_released(now);
                self.redraw();
                s
            }
            (_, true) => self.state.button(now),
            (_, false) => Step::Nothing,
        };
        self.step(el, step);
    }

    fn draw(&mut self) {
        let Some(window) = self.window.clone() else { return };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        let mut surface = std::mem::replace(&mut self.surface, pocket_ui::frame::Presenter::empty());
        let now = Instant::now();
        let drawn = surface.draw_scaled_as(pocket_ui::scaled_layout::Paint::Scaled, w, h, &mut |c| paint(c, &mut self.text, &self.state, now));
        self.surface = surface;
        if drawn && !self.drew_first {
            self.drew_first = true;
            // The launcher's black screen guard: this start shows a picture.
            pocket_ui::rescue::note_first_frame();
            println!("charge: on screen");
        }
        if drawn && self.state.leaving.is_some() {
            self.drew_leaving = true;
        }
    }
}

impl ApplicationHandler<UserEvent> for ChargeApp {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes().with_title("pocket-ui (charging)").with_fullscreen(Some(Fullscreen::Borderless(None)));
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs.with_name(pocket_ui::control::OWN_APP_ID, pocket_ui::control::OWN_APP_ID)
        };
        let window = match el.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("charge: couldn't create the window: {e}");
                self.exit_code = 1;
                el.exit();
                return;
            }
        };
        let for_surface = window.clone();
        self.surface.set_factory(move || {
            let context = softbuffer::Context::new(for_surface.clone()).map_err(|e| pocket_ui::frame::FrameError(format!("context: {e}")))?;
            softbuffer::Surface::new(&context, for_surface.clone()).map_err(|e| pocket_ui::frame::FrameError(format!("surface: {e}")))
        });
        self.window = Some(window);
        self.redraw();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Pad(PadEvent::Button { source, button, pressed }) => {
                if button == Button::Power {
                    self.power_source = pressed.then_some(source);
                }
                self.button(el, button, pressed)
            }
            UserEvent::Pad(PadEvent::Disconnected { source }) if self.power_source == Some(source) => {
                self.power_source = None;
                self.state.power_lost();
                self.redraw();
            }
            UserEvent::Touch(_) => {
                let step = self.state.button(Instant::now());
                self.step(el, step);
            }
            // The command FIFO's quit: as Power held (tests and `dev.sh`).
            UserEvent::Quit => {
                let now = Instant::now();
                self.state.power_pressed(now);
                let step = self.state.power_released(now + charge::HOLD_TO_START);
                self.step(el, step);
            }
            _ => {}
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(_) => self.redraw(),
            WindowEvent::RedrawRequested => self.draw(),
            // A keyboard (the computer's window): P is Power, any other key a button.
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key: PhysicalKey::Code(code), state, repeat: false, .. }, .. } => {
                let button = if code == KeyCode::KeyP { Button::Power } else { Button::East };
                self.button(el, button, state == ElementState::Pressed);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if self.state.leaving == Some(Step::Start) {
            let due = self.started_at.map_or(now, |t| t + START_FRAME_WAIT);
            if self.drew_leaving || now >= due {
                self.exit_code = pocket_ui::rescue::RESTART_CODE;
                el.exit();
                return;
            }
            let mut wake = due;
            if let Some(at) = self.surface.retry_at() {
                wake = wake.min(at);
                self.redraw();
            }
            el.set_control_flow(ControlFlow::WaitUntil(wake));
            return;
        }
        if self.power_off_failed.swap(false, Ordering::SeqCst) {
            self.state.power_off_failed(now);
            self.screen.on();
            self.redraw();
        }
        if now >= self.next_read {
            self.next_read = now + charge::POLL;
            // A Wi-Fi driver that came up after the start (its firmware loads late) goes off too.
            if !self.keep_wifi && self.state.leaving.is_none() {
                let off = charge::radio_off(&rfkill_dir(), &wifi_note());
                if !off.is_empty() {
                    println!("charge: Wi-Fi radios off (came up late): {off:?}");
                }
            }
            let reading = charge::read_battery(&self.battery);
            let step = self.state.read(now, reading);
            self.step(el, step);
        }
        let step = self.state.tick(now);
        self.step(el, step);
        // While Power is held on a lit screen the bar fills: a frame every 50 ms.
        let held = self.state.lit() && self.state.held_for(now).is_some() && self.state.leaving.is_none();
        if held {
            self.redraw();
        }
        let mut wake = self.next_read;
        if let Some(d) = self.state.next_deadline() {
            wake = wake.min(d);
        }
        if held {
            wake = wake.min(now + std::time::Duration::from_millis(50));
        }
        if let Some(at) = self.surface.retry_at() {
            wake = wake.min(at);
            self.redraw();
        }
        el.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}

/// Wi-Fi stays as it is with `<data>/charge-keep-wifi` (device tests over the network) or `POCKETUI_CHARGE_KEEP_WIFI`.
fn keep_wifi(data_dir: &Path) -> bool {
    data_dir.join("charge-keep-wifi").exists() || std::env::var_os("POCKETUI_CHARGE_KEEP_WIFI").is_some()
}

fn new_app(data_dir: PathBuf, battery: PathBuf, keep_wifi: bool) -> ChargeApp {
    let now = Instant::now();
    let reading = charge::read_battery(&battery);
    ChargeApp {
        window: None,
        surface: pocket_ui::frame::Presenter::empty(),
        text: Text::builtin(),
        state: Charge::new(now, reading),
        screen: pocket_ui::sleep::Screen::from_env(),
        battery,
        data_dir,
        next_read: now + charge::POLL,
        drew_first: false,
        drew_leaving: false,
        started_at: None,
        power_off_failed: Arc::new(AtomicBool::new(false)),
        keep_wifi,
        power_source: None,
        exit_code: pocket_ui::rescue::RESTART_CODE,
    }
}

/// The charge screen until Power held starts pocket-ui (exit 0: the launcher starts it again, past the charge screen) or
/// the charger goes (the device switches off).
pub(crate) fn run(data_dir: PathBuf, suspend_session: Option<pocket_ui::sleep::SuspendSession>) -> ! {
    println!("charge: the bootloader started for the charger ({}): charge screen", charge::CHARGER_ARG);
    pocket_ui::crash::install("pocket-ui", data_dir.clone(), None);
    let battery = pocket_ui::battery::dir();
    // For the launcher: this run is the charge screen (no `known-good` from it).
    let _ = std::fs::write(screen_flag(), b"");
    let keep = keep_wifi(&data_dir);
    if keep {
        println!("charge: Wi-Fi kept on (charge-keep-wifi)");
    } else {
        let off = charge::radio_off(&rfkill_dir(), &wifi_note());
        println!("charge: Wi-Fi radios off for the charge screen: {off:?}");
    }
    // The power key is ours, not logind's (which would suspend or switch off on it).
    let _power_key = pocket_ui::sleep::hold_power_key();
    // The screen as a pocket-ui that ended dark may have left it.
    pocket_ui::sleep::Screen::from_env().on();
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            eprintln!("charge: no event loop: {e}");
            std::process::exit(1);
        }
    };
    #[cfg(target_os = "linux")]
    {
        let proxy: winit::event_loop::EventLoopProxy<UserEvent> = event_loop.create_proxy();
        std::thread::spawn(move || {
            {
                let proxy = proxy.clone();
                pocket_ui::pad::linux::supervise_ui(move |e| {
                    !matches!(e, PadEvent::Button { .. } | PadEvent::Disconnected { .. }) || proxy.send_event(UserEvent::Pad(e)).is_ok()
                });
            }
            super::spawn_command_fifo(proxy.clone());
            if let Some((_, dev)) = pocket_ui::touch::linux::open() {
                pocket_ui::touch::linux::pump(dev, true, move |t| proxy.send_event(UserEvent::Touch(t)).is_ok());
            }
        });
    }
    let mut app = new_app(data_dir, battery, keep);
    let result = event_loop.run_app(&mut app);
    let _ = std::fs::remove_file(screen_flag());
    if let Err(e) = result {
        eprintln!("charge: {e}");
        std::process::exit(1);
    }
    drop(suspend_session);
    std::process::exit(app.exit_code);
}

/// `pocket-ui --snapshot charge[:<percent>|:unknown][:full|:unplugged|:starting|:off|:held] out.png`: the charge
/// screen with a made-up reading.
pub(crate) fn snapshot(args: &[String]) {
    let (Some(state), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: pocket-ui --snapshot charge[:<percent>|:unknown][:full|:unplugged|:starting|:off|:held] <out.png>");
        return;
    };
    let parts: Vec<&str> = state.split(':').skip(1).collect();
    let percent = parts.iter().find_map(|p| p.parse::<u8>().ok()).unwrap_or(64);
    let has = |w: &str| parts.contains(&w);
    let reading = (!has("unknown")).then_some(Reading {
        percent: if has("full") { 100 } else { percent },
        plugged: Some(!has("unplugged")),
        full: has("full"),
    });
    let now = Instant::now();
    let mut state = Charge::new(now, reading);
    if has("starting") {
        state.leaving = Some(Step::Start);
    } else if has("off") {
        state.leaving = Some(Step::PowerOff);
    } else if has("held") {
        state.power_pressed(now - charge::HOLD_TO_START / 2);
    }
    let (w, h) = super::snapshot_dims();
    let mut buf = vec![0u32; (w * h) as usize];
    let mut text = Text::new();
    paint(&mut Canvas::new(&mut buf, w, h), &mut text, &state, now);
    super::write_png(&buf, w, h, out);
}
