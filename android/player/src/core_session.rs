//! The game's core with the graphics context it draws in: how it starts, what it leaves on the card, and how it goes.
use super::hw_render;
use pocket_ui::libretro::{Calm, Core, StartError, VulkanNote};
use pocket_ui::save_trouble::Trouble;

// Dereferencing the core makes its isolated context current for every entry point,
// including save/load, options and destruction; composition explicitly restores the Activity.
pub(super) enum DeliveredPicture {
    Shared(hw_render::Picture),
    Cpu(pocket_ui::libretro::Frame),
}

pub(super) struct CoreSession {
    pub(super) core: std::mem::ManuallyDrop<Core>,
    pub(super) hw: Option<hw_render::HwContext>,
    /// Taken down already (`again`): `core` is empty.
    gone: bool,
}

/// A core was left loaded, with a thread that may be at work (`CoreSession::drop`): this process loads no other one and ends.
pub(super) static CORE_LEFT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl CoreSession {
    /// Loads and starts the core. When its Vulkan load or renderer fails after Vulkan was requested, the attempt is
    /// torn down and a fresh instance of the core starts once more on OpenGL ES (`hw_render::start_core_with_gles_fallback`).
    /// A core that boots on a thread of its own can't be torn down or started again here (`StartError::Abandoned`).
    pub(super) fn start(load: &dyn Fn() -> Result<Core, StartError>) -> Result<Self, StartError> {
        hw_render::start_core_with_gles_fallback(load, Self::new)
    }

    pub(super) fn new(core: Core) -> Result<Self, StartError> {
        let g = core.av.geometry;
        let (init_w, init_h) = hw_render::initial_dimensions(g.base_width, g.base_height, g.max_width, g.max_height);
        let first = core.first_context().ok_or("The core's graphics have started already")?;
        let hw = hw_render::HwContext::create(init_w, init_h, first).map_err(|line| {
            if !core.watched() {
                return StartError::Failed(line);
            }
            // The core's own `Drop` leaves it alone as well: its thread never showed that it runs.
            let note = if hw_render::vulkan_requested() { VulkanNote::ThisCore } else { VulkanNote::None };
            StartError::Abandoned { line, note }
        })?;
        eprintln!("Android core renderer: {}", hw.as_ref().map_or("software", |h| h.renderer_label()));
        let mut session = Self {
            core: std::mem::ManuallyDrop::new(core),
            hw,
            gone: false,
        };
        let (av, geometry) = session.core.take_av_changes();
        session.apply_geometry_changes(av, geometry);
        Ok(session)
    }
    pub(super) fn apply_geometry_changes(&mut self, av: Option<pocket_ui::libretro::AvInfo>, geometry: Option<pocket_ui::libretro::Geometry>) {
        let extent = |g: pocket_ui::libretro::Geometry| (g.max_width.max(g.base_width), g.max_height.max(g.base_height));
        let (mut req_w, mut req_h) = (0u32, 0u32);
        if let Some(av) = av {
            let (w, h) = extent(av.geometry);
            req_w = req_w.max(w);
            req_h = req_h.max(h);
            self.core.av = av;
        }
        if let Some(mut geometry) = geometry {
            let (w, h) = extent(geometry);
            req_w = req_w.max(w);
            req_h = req_h.max(h);
            geometry.max_width = geometry.max_width.max(self.core.av.geometry.max_width);
            geometry.max_height = geometry.max_height.max(self.core.av.geometry.max_height);
            self.core.av.geometry = geometry;
        }
        if req_w > 0 && req_h > 0 {
            if let Some(hw) = &self.hw {
                if let Err(error) = hw.resize(req_w, req_h) {
                    eprintln!("Android core GLES 3 framebuffer resize to {req_w}x{req_h} failed: {error}");
                }
            }
        }
    }
    pub(super) fn delivered(&self, software: Option<pocket_ui::libretro::Frame>) -> Option<DeliveredPicture> {
        if let Some(hw) = &self.hw {
            if let Some(picture) = hw.picture() {
                return Some(if hw.shared() { DeliveredPicture::Shared(picture) } else { DeliveredPicture::Cpu(hw.capture(picture)) });
            }
        }
        software.map(DeliveredPicture::Cpu)
    }

    pub(super) fn frontend_current(&self) {
        if let Some(hw) = &self.hw {
            hw.frontend_current();
        }
    }

    // What the core told already: no call into it, so the window's context stays current.
    pub(super) fn watched(&self) -> bool { self.core.watched() }
    pub(super) fn ended(&self) -> bool { self.core.ended() }
    pub(super) fn handed(&self) -> bool { self.core.handed() }
    pub(super) fn needs_fresh(&self) -> bool { self.core.needs_fresh() }
    pub(super) fn may_report(&self) -> bool { self.core.may_report() }
    pub(super) fn state_ready(&self) -> bool { self.core.state_ready() }
    pub(super) fn boot_rests(&self) { self.core.boot_rests(); }

    /// What was copied out of the core reaches the card. No call into the core, so its context isn't asked for: without one that
    /// would end the process before the card has anything.
    pub(super) fn finish_writes(&self) { self.core.finish_writes(); }

    /// The game's battery save as the core's memory has it now, for an end that may leave no later moment: on the card when this
    /// returns, as far as the card takes it. Reading the memory needs no context. `played`: the core holds the game that is
    /// played, not one that is still on its way to its moment.
    pub(super) fn keep_battery(&mut self, played: bool) -> Result<(), Trouble> {
        let done = if played { self.core.write_sram() } else { Ok(()) };
        self.finish_writes();
        done
    }

    /// Before it is taken down: whether that can be done at all. A core with a thread of its own may need a few frames that
    /// nobody sees for the answer (`Core::calm`), with its context current; without one it is left alone.
    pub(super) fn calm(&self) -> Calm {
        if self.gone { return Calm::Proven; }
        if self.watched() && self.hw.as_ref().is_some_and(|hw| !hw.activate_for_cleanup()) {
            self.core.lose_context();
        }
        self.core.calm()
    }

    /// The context's end, then the core's, then what is left of the renderer.
    fn take_down(&mut self) {
        if std::mem::replace(&mut self.gone, true) { return; }
        if let Some(hw) = &mut self.hw {
            if !hw.activate_for_cleanup() {
                hw_render::stop_lost_player();
            }
            hw.destroy_callback();
        }
        // SAFETY: once (`gone`), and nothing reads `core` after it: `again` puts a new session in place of this one.
        unsafe { std::mem::ManuallyDrop::drop(&mut self.core); }
        self.hw = None;
    }

    /// A new instance of the core in place of this one, which has to be calm. After an error there is none: the process ends.
    pub(super) fn again(&mut self, load: &dyn Fn() -> Result<Core, StartError>) -> Result<(), StartError> {
        self.take_down();
        *self = Self::start(load)?;
        Ok(())
    }
}
impl std::ops::Deref for CoreSession {
    type Target = Core;
    fn deref(&self) -> &Core {
        if let Some(hw) = &self.hw {
            hw.core_current();
        }
        &self.core
    }
}
impl std::ops::DerefMut for CoreSession {
    fn deref_mut(&mut self) -> &mut Core {
        if let Some(hw) = &self.hw {
            hw.core_current();
        }
        &mut self.core
    }
}
impl Drop for CoreSession {
    fn drop(&mut self) {
        if self.calm() == Calm::Proven {
            self.take_down();
            return;
        }
        // Nothing in the core is called again, and nothing its thread may use goes. What was copied out of it reaches the card.
        self.finish_writes();
        std::mem::forget(self.hw.take());
        CORE_LEFT.store(true, std::sync::atomic::Ordering::Release);
    }
}
