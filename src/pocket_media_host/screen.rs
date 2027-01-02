//! The film's window: the picture with its look, and the texts over it at the screen's own resolution.
//!
//! With a GPU of its own this process draws both. On the Brick `pocket-fb` does: it gets the picture in the window's buffer and
//! the rest over its IPC (`brick_picture`). Music needs no window at all ([`NoScreen`]).

use super::clock::now_us;
use super::engine::Engine;
use super::overlay::{Layer, Texts};
use super::session::{Drawn, Picture, Screen};
use crate::libretro::PIXEL_XRGB8888;
use crate::pocket_media::desk::Look;
use crate::video::{Renderer, VideoSettings};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{Fullscreen, Window, WindowId};

const TITLE: &str = crate::control::MEDIA_APP_ID;
/// A window that doesn't come up in this time never will.
const OPENS_WITHIN: Duration = Duration::from_secs(8);

/// How the picture is to be shown now; the desk changes it at any time.
pub type Shown = Arc<Mutex<Look>>;

/// The Picture settings a look stands for.
fn values(look: Look) -> BTreeMap<String, String> {
    let effect = if matches!(look, Look::Crt | Look::Tv43) { "crt" } else { "none" };
    [("scaling", "aspect"), ("sharpness", "soft"), ("effect", effect), ("frame", "none")].map(|(k, v)| (k.to_string(), v.to_string())).into()
}

/// Whether the screen draws a picture smaller than itself large. A TrimUI's display server does once it has
/// agreed to draw the film's pictures; until then, and when it can't, they are copied at whole-number scales only.
pub(super) static SCALES: AtomicBool = AtomicBool::new(false);

/// The columns of a `w` by `h` picture a look shows, from where on and how many: the middle, 4:3, of a wide film.
fn columns(look: Look, w: u32, h: u32, sar: (u32, u32)) -> (u32, u32) {
    if !matches!(look, Look::Cut43 | Look::Tv43) {
        return (0, w);
    }
    let keep = u64::from(h) * 4 * u64::from(sar.1) / (3 * u64::from(sar.0.max(1)));
    // An even start and an even width keep every look's sampling the same.
    let keep = (keep as u32 & !1).clamp(2.min(w), w);
    ((w - keep) / 2 & !1, keep)
}

/// Music: nothing to see, and nothing that would have to be taken away.
pub struct NoScreen;

impl<D> Screen<D> for NoScreen {
    fn next(&mut self) -> (i64, i64) {
        (now_us() + 20_000, 20_000)
    }
    fn show(&mut self, _: &D, _: &Picture) -> bool {
        true
    }
    fn clear(&mut self) -> bool {
        true
    }
    fn texts(&mut self, _: &Texts) -> Drawn {
        Drawn::Yes
    }
}

/// What the events of the window lead to.
struct Events<'a, G> {
    open: Option<&'a mut dyn FnMut(&ActiveEventLoop) -> Result<G, String>>,
    made: Option<Result<G, String>>,
    closed: bool,
}

impl<G> ApplicationHandler for Events<'_, G> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Some(open) = self.open.take() {
            self.made = Some(open(el));
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        self.closed |= matches!(event, WindowEvent::CloseRequested);
    }
}

struct Loop {
    events: EventLoop<()>,
    /// Told once when somebody closes the window.
    on_close: Option<Box<dyn FnOnce()>>,
}

impl Loop {
    fn open<G>(on_close: Box<dyn FnOnce()>, mut open: impl FnMut(&ActiveEventLoop) -> Result<G, String>) -> Result<(Loop, G), String> {
        let mut events = EventLoop::new().map_err(|e| format!("no display: {e}"))?;
        let mut handler = Events { open: Some(&mut open), made: None, closed: false };
        let until = std::time::Instant::now() + OPENS_WITHIN;
        while handler.made.is_none() && std::time::Instant::now() < until {
            if let PumpStatus::Exit(_) = events.pump_app_events(Some(Duration::from_millis(20)), &mut handler) {
                break;
            }
        }
        let made = handler.made.ok_or("the window didn't open")??;
        Ok((Loop { events, on_close: Some(on_close) }, made))
    }

    fn pump(&mut self) {
        let mut handler = Events::<()> { open: None, made: None, closed: false };
        let status = self.events.pump_app_events(Some(Duration::ZERO), &mut handler);
        if handler.closed || matches!(status, PumpStatus::Exit(_)) {
            if let Some(tell) = self.on_close.take() {
                tell();
            }
        }
    }
}

/// How long a refresh of the window's screen lasts.
fn refresh_us(window: &Window) -> i64 {
    let mhz = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).filter(|r| *r >= 20_000).unwrap_or(60_000);
    1_000_000_000 / i64::from(mhz)
}

/// The picture shown last.
#[derive(Default)]
struct Last {
    w: u32,
    h: u32,
    sar: (u32, u32),
    /// Without gaps, as the engine gave it.
    pixels: Vec<u8>,
    there: bool,
}

impl Last {
    fn take(&mut self, engine: &Engine, p: &Picture) -> bool {
        // A copy that fails leaves the size and the pixels of different pictures.
        self.there = engine.copy(p, &mut self.pixels);
        (self.w, self.h, self.sar) = (p.w, p.h, p.sar);
        self.there
    }

    /// The part a look shows: its first byte, its width, and its shape on the screen.
    fn part(&self, look: Look) -> (usize, u32, f32) {
        let (from, w) = columns(look, self.w, self.h, self.sar);
        let aspect = w as f32 * self.sar.0 as f32 / (self.h.max(1) as f32 * self.sar.1.max(1) as f32);
        (from as usize * 4, w, aspect)
    }
}

#[cfg(not(feature = "brick"))]
pub use gpu::open;

#[cfg(not(feature = "brick"))]
mod gpu {
    use super::*;
    use glow::HasContext;
    use glutin::config::ConfigTemplateBuilder;
    use glutin::context::{NotCurrentGlContext, PossiblyCurrentContext};
    use glutin::display::{GetGlDisplay, GlDisplay};
    use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
    use glutin_winit::{DisplayBuilder, GlWindow};
    use raw_window_handle::HasWindowHandle;
    use std::num::NonZeroU32;

    struct Gfx {
        surface: Surface<WindowSurface>,
        context: PossiblyCurrentContext,
        size: (u32, u32),
        renderer: Renderer,
        layer: Option<Layer>,
        window: Window,
    }

    pub struct Gpu {
        events: Loop,
        gfx: Gfx,
        tick_us: i64,
        shown: Shown,
        look: Look,
        last: Last,
        /// The texts for the next picture, those in the one on the screen, and when that was handed over.
        texts: Texts,
        drawn: Option<Texts>,
        swapped_us: i64,
    }

    /// The window and everything that draws into it; `on_close` when somebody closes it.
    pub fn open(shown: Shown, on_close: Box<dyn FnOnce()>) -> Result<Box<dyn Screen<Engine>>, String> {
        let (events, gfx) = Loop::open(on_close, gfx)?;
        let mut gpu = Gpu { tick_us: refresh_us(&gfx.window), events, gfx, shown, look: Look::Whole, last: Last::default(), texts: Texts::default(), drawn: None, swapped_us: 0 };
        for look in [Look::Whole, Look::Crt] {
            // Compiled now: later it would hold up the film.
            gpu.gfx.renderer.warm(&VideoSettings::from_values(&values(look)));
        }
        Ok(Box::new(gpu))
    }

    fn gfx(el: &ActiveEventLoop) -> Result<Gfx, String> {
        let attrs = Window::default_attributes().with_title(TITLE).with_fullscreen(Some(Fullscreen::Borderless(None)));
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs.with_name(TITLE, TITLE)
        };
        let (window, config) = DisplayBuilder::new().with_window_attributes(Some(attrs))
            .build(el, ConfigTemplateBuilder::new().with_alpha_size(0), |mut configs| match configs.next() {
                Some(config) => config,
                None => {
                    // The builder has no way to say no; nothing was loaded yet and nothing is played.
                    eprintln!("pocket media: no EGL configuration");
                    std::process::exit(1)
                }
            }).map_err(|e| format!("display: {e}"))?;
        let window = window.ok_or("no window")?;
        let display = config.display();
        let attrs = crate::hw_render::main_context_attributes(window.window_handle().ok().map(|h| h.as_raw()));
        // SAFETY: the window outlives the surface and the context, which are dropped before it (`Gfx`).
        let context = unsafe { display.create_context(&config, &attrs) }.map_err(|e| format!("GLES 3 context: {e}"))?;
        let attrs = window.build_surface_attributes(Default::default()).map_err(|e| format!("surface attributes: {e}"))?;
        // SAFETY: as above.
        let surface = unsafe { display.create_window_surface(&config, &attrs) }.map_err(|e| format!("window surface: {e}"))?;
        let context = context.make_current(&surface).map_err(|e| format!("make current: {e}"))?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        // SAFETY: the context is current on this thread, the only one that draws.
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let renderer = Renderer::new(gl).map_err(|e| format!("video shaders: {e}"))?;
        let layer = Layer::new(renderer.gl()).map_err(|e| eprintln!("pocket media: no texts over the film: {e}")).ok();
        let size = window.inner_size();
        Ok(Gfx { surface, context, size: (size.width.max(1), size.height.max(1)), renderer, layer, window })
    }

    impl Gpu {
        fn upload(&mut self) {
            let (from, w, _) = self.last.part(self.look);
            if self.last.there {
                self.gfx.renderer.upload_pixels(w, self.last.h, self.last.w as usize * 4, PIXEL_XRGB8888, &self.last.pixels[from..]);
            }
        }

        /// Paints the last picture, or black, with the texts of `self.texts`. False: it isn't on the screen.
        fn present(&mut self) -> bool {
            let gfx = &mut self.gfx;
            let now = gfx.window.inner_size();
            let now = (now.width.max(1), now.height.max(1));
            if now != gfx.size {
                gfx.surface.resize(&gfx.context, NonZeroU32::new(now.0).unwrap_or(NonZeroU32::MIN), NonZeroU32::new(now.1).unwrap_or(NonZeroU32::MIN));
                gfx.size = now;
            }
            let (w, h) = gfx.size;
            if self.last.there {
                let settings = VideoSettings::from_values(&values(self.look));
                let aspect = self.last.part(self.look).2;
                let lines = gfx.renderer.film_lines(w, h, aspect, &settings);
                gfx.renderer.set_lines(lines);
                gfx.renderer.draw(w, h, aspect, &settings);
            } else {
                // SAFETY: the context is current.
                unsafe {
                    let gl = gfx.renderer.gl();
                    gl.viewport(0, 0, w as i32, h as i32);
                    gl.clear_color(0.0, 0.0, 0.0, 1.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                }
            }
            if let Some(layer) = &mut gfx.layer {
                layer.show(self.texts.clone());
                layer.draw(gfx.renderer.gl(), w, h);
            }
            let swapped = gfx.surface.swap_buffers(&gfx.context);
            self.swapped_us = now_us();
            if let Err(e) = &swapped {
                eprintln!("pocket media: the picture didn't get to the screen: {e}");
            }
            self.drawn = swapped.is_ok().then(|| self.texts.clone());
            swapped.is_ok()
        }
    }

    impl Screen<Engine> for Gpu {
        fn width(&self) -> u32 {
            self.gfx.size.0
        }

        fn next(&mut self) -> (i64, i64) {
            self.events.pump();
            let look = *self.shown.lock().unwrap_or_else(|e| e.into_inner());
            let size = self.gfx.window.inner_size();
            if look != self.look {
                self.look = look;
                self.upload();
                self.present();
            } else if (size.width.max(1), size.height.max(1)) != self.gfx.size {
                // A paused film has no next picture to bring the new size along (a TV plugged in or out).
                self.present();
            }
            // Drawn now, a picture is seen with the refresh after this one.
            (now_us() + self.tick_us, self.tick_us)
        }

        fn show(&mut self, engine: &Engine, picture: &Picture) -> bool {
            if !self.last.take(engine, picture) {
                return false;
            }
            self.upload();
            self.present()
        }

        fn clear(&mut self) -> bool {
            self.last.there = false;
            self.present()
        }

        fn texts(&mut self, texts: &Texts) -> Drawn {
            if self.gfx.layer.is_none() {
                return Drawn::No;
            }
            if self.drawn.as_ref() == Some(texts) {
                return Drawn::Yes;
            }
            self.texts = texts.clone();
            if now_us() - self.swapped_us < self.tick_us / 2 {
                // A picture went out just now. The next one brings the texts along, or the next call without one.
                return Drawn::Later;
            }
            if self.present() { Drawn::Yes } else { Drawn::Later }
        }
    }
}

#[cfg(feature = "brick")]
pub use bridge::open;

#[cfg(feature = "brick")]
mod bridge {
    use super::*;
    use crate::brick_picture::{self, Answer, MediaSender, Patience, Request};
    use crate::libretro::Frame;
    use crate::soft_screen::SoftScreen;

    pub struct Bridge {
        events: Loop,
        soft: SoftScreen,
        tick_us: i64,
        shown: Shown,
        look: Look,
        last: Last,
        /// What the bridge has agreed to; None after a no: then the picture goes out as a plain copy, without a look.
        agreed: Option<String>,
        native: bool,
        patience: Patience,
        texts: MediaSender,
        /// It has shown a text once, so a later no leaves open what is on the screen.
        wrote: bool,
    }

    pub fn open(shown: Shown, on_close: Box<dyn FnOnce()>) -> Result<Box<dyn Screen<Engine>>, String> {
        let (events, soft) = Loop::open(on_close, SoftScreen::new)?;
        let tick_us = refresh_us(&soft.window());
        let mut b = Bridge {
            events, soft, tick_us, shown, look: Look::Whole, last: Last::default(), agreed: None, native: true, patience: Patience::default(), texts: MediaSender::new(), wrote: false,
        };
        // Its shaders are built before the film runs: with an empty cache that takes seconds.
        for look in [Look::Crt, Look::Whole] {
            b.agree(b.request(look, 1280, 720, 16.0 / 9.0));
        }
        Ok(Box::new(b))
    }

    impl Bridge {
        fn request(&self, look: Look, w: u32, h: u32, aspect: f32) -> Request {
            let values = values(look);
            let view = self.soft.window().inner_size();
            let view = (view.width.max(1), view.height.max(1));
            let rect = VideoSettings::from_values(&values).placing("").rect(view.0, view.1, w, h, aspect);
            Request { system: String::new(), aspect, turns: 0, frames_dirs: Vec::new(), values }.with_lines(Some(crate::video::film_lines(rect, view, false)))
        }

        /// Whether the bridge shows the next picture this way.
        fn agree(&mut self, request: Request) -> bool {
            let command = request.command();
            if !self.native || self.agreed.as_ref() == Some(&command) {
                return true;
            }
            let Some(timeout) = self.patience.next(std::time::Instant::now()) else { return false };
            let answer = brick_picture::send(&request, timeout);
            self.patience.heard(answer, std::time::Instant::now());
            match answer {
                Answer::Yes => self.agreed = Some(command),
                Answer::No => (self.native, self.agreed) = (false, None),
                Answer::Late => return false,
            }
            super::SCALES.store(self.native, std::sync::atomic::Ordering::Relaxed);
            self.soft.set_native(self.native);
            true
        }

        fn present(&mut self) -> bool {
            let look = if self.native { self.look } else { Look::Whole };
            let (from, w, aspect) = self.last.part(look);
            if !self.agree(self.request(look, w, self.last.h, aspect)) {
                return false;
            }
            let whole = std::mem::take(&mut self.last.pixels);
            let mut frame = Frame { width: w, height: self.last.h, pitch: self.last.w as usize * 4, format: PIXEL_XRGB8888, data: Vec::new() };
            let shown = if from == 0 {
                frame.data = whole;
                let shown = self.soft.show(&frame, None);
                self.last.pixels = frame.data;
                shown
            } else {
                frame.data = whole[from..].to_vec();
                self.last.pixels = whole;
                self.soft.show(&frame, None)
            };
            shown.is_some()
        }
    }

    impl Screen<Engine> for Bridge {
        fn width(&self) -> u32 {
            self.soft.window().inner_size().width
        }

        fn next(&mut self) -> (i64, i64) {
            self.events.pump();
            let look = *self.shown.lock().unwrap_or_else(|e| e.into_inner());
            if look != self.look {
                self.look = look;
                if self.last.there {
                    self.present();
                }
            }
            (now_us() + self.tick_us, self.tick_us)
        }

        fn show(&mut self, engine: &Engine, picture: &Picture) -> bool {
            self.last.take(engine, picture) && self.present()
        }

        fn clear(&mut self) -> bool {
            self.last.there = false;
            let black = Frame { width: 16, height: 16, pitch: 64, format: PIXEL_XRGB8888, data: vec![0; 1024] };
            self.soft.show(&black, None).is_some()
        }

        fn texts(&mut self, texts: &Texts) -> Drawn {
            match self.texts.send(texts) {
                Answer::Yes => {
                    self.wrote = true;
                    Drawn::Yes
                }
                Answer::No if !self.wrote => Drawn::No,
                _ => Drawn::Later,
            }
        }
    }

    impl Drop for Bridge {
        fn drop(&mut self) {
            brick_picture::send_off();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_is_the_middle_of_a_wide_film_and_never_more_than_there_is() {
        assert_eq!(columns(Look::Whole, 1280, 720, (1, 1)), (0, 1280));
        assert_eq!(columns(Look::Crt, 1280, 720, (1, 1)), (0, 1280));
        assert_eq!(columns(Look::Cut43, 1280, 720, (1, 1)), (160, 960));
        assert_eq!(columns(Look::Tv43, 1920, 800, (1, 1)), (426, 1066));
        assert_eq!(columns(Look::Cut43, 640, 480, (1, 1)), (0, 640));
        // Pixels that are wider than high: 720 of them are 16:9.
        assert_eq!(columns(Look::Cut43, 720, 576, (64, 45)), (90, 540));
        assert_eq!(columns(Look::Cut43, 1, 9, (1, 1)), (0, 1));
        let last = Last { w: 720, h: 576, sar: (64, 45), ..Last::default() };
        assert!((last.part(Look::Cut43).2 - 4.0 / 3.0).abs() < 0.01 && (last.part(Look::Whole).2 - 16.0 / 9.0).abs() < 0.01);
    }
}
