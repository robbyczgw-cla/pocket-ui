//! A 3D core's pictures on the screen without a read-back (docs/TRIMUI-BRICK.md, "3D cores"): the core renders into linear GPU memory
//! (`brick_gbm::DmaBo`) that `pocket-fb --dmabuf` draws from directly, handed over with `zwp_linux_dmabuf_v1` on the game's own window.
//! `brick_gles` decides when, and goes back to reading frames when any of it fails. The parts here: whose turn a slot is (`Turns`, no GL
//! and no Wayland), the slots' memory (`Ring`), and the Wayland side (`DmabufOut`).
//!
//! `POCKET_CORE_BRICK_DMABUF=1` asks for it, `linear` only renders into such memory and hands nothing over (what linear memory costs the
//! GPU, together with `POCKET_CORE_BRICK_READBACK=off`). Anything else is off. Only behind `brick`.

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use glow::HasContext;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId, WaylandError};
use wayland_client::protocol::{wl_buffer, wl_callback, wl_registry, wl_surface};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1 as params_v1, zwp_linux_dmabuf_v1 as dmabuf_v1};
use winit::window::Window;

use crate::brick_gbm::{DmaBo, DRM_FORMAT_MOD_LINEAR, GBM_FORMAT_ABGR8888, GBM_FORMAT_XBGR8888};
use crate::brick_gl::{DmabufApi, DmabufDesc, Egl};

/// What `POCKET_CORE_BRICK_DMABUF` asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wanted {
    #[default]
    Off,
    /// The core renders into the ring's linear memory, nothing is handed over.
    Linear,
    On,
}

impl Wanted {
    pub fn from_var(v: Option<&std::ffi::OsStr>) -> Wanted {
        match v.and_then(|v| v.to_str()) {
            Some("1") => Wanted::On,
            Some("linear") => Wanted::Linear,
            _ => Wanted::Off,
        }
    }
}

/// The slots a game needs when the GPU may be `gpu_behind` frames behind: one on the screen, those unfinished ones, and one to draw into.
pub const fn ring_slots(gpu_behind: usize) -> usize {
    gpu_behind + 2
}

/// How long pocket-fb may take to answer for new buffers before the game goes on without them.
pub const CREATE_WAIT: Duration = Duration::from_millis(250);

/// Picture sizes a slot keeps buffers for (a game that switches between two). pocket-fb takes 16 buffers from a game: four slots with
/// two sizes each, and the four of a new ring.
pub const SIZES_KEPT: usize = 2;

/// `CREATE_WAIT`; on a loaded test host (`POCKET_CORE_TEST`) a longer hang guard.
fn answer_limit() -> Duration {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { Duration::from_secs(4) } else { CREATE_WAIT }
}

/// Which slot the core draws into, which picture is the newest, and which slots pocket-fb still has.
#[derive(Debug)]
pub struct Turns {
    /// Per slot the buffer pocket-fb has (its serial), until it gives it back.
    held: Vec<Option<u32>>,
    write: usize,
    last: Option<usize>,
    /// The newest picture found no free slot to go on to: it is still in `write` and not on the screen.
    late: bool,
    pub shown: u32,
    pub dropped: u32,
}

/// The finished picture goes to the screen from `show`, the core draws on into `write`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub show: usize,
    pub write: usize,
}

impl Turns {
    pub fn new(slots: usize) -> Turns {
        Turns { held: vec![None; slots], write: 0, last: None, late: false, shown: 0, dropped: 0 }
    }

    /// The slot the core draws into.
    pub fn write(&self) -> usize {
        self.write
    }

    /// The slot with the newest finished picture, whether the screen got it or not.
    pub fn last(&self) -> Option<usize> {
        self.last
    }

    pub fn holds(&self, slot: usize, serial: u32) -> bool {
        self.held[slot] == Some(serial)
    }

    /// The core finished a picture in `write`. None: pocket-fb has every other slot, so this picture is left out and the core draws the
    /// next one over it.
    pub fn finished(&mut self) -> Option<Turn> {
        self.last = Some(self.write);
        let turn = self.go_on();
        if turn.is_none() {
            self.dropped += 1;
            self.late = true;
        }
        turn
    }

    /// The core repeats its picture: one that was left out goes to the screen after all once a slot is free, or a game that stands still
    /// would keep showing the one before.
    pub fn repeated(&mut self) -> Option<Turn> {
        let turn = self.late.then(|| self.go_on()).flatten();
        if turn.is_some() {
            self.dropped -= 1;
        }
        turn
    }

    fn go_on(&mut self) -> Option<Turn> {
        let slots = self.held.len();
        let write = (1..slots).map(|k| (self.write + k) % slots).find(|&s| self.held[s].is_none())?;
        self.late = false;
        Some(Turn { show: std::mem::replace(&mut self.write, write), write })
    }

    /// pocket-fb has `slot`'s picture as the buffer `serial`.
    pub fn handed(&mut self, slot: usize, serial: u32) {
        self.held[slot] = Some(serial);
        self.shown += 1;
    }

    /// pocket-fb gave a buffer back. One of an older ring is nobody's here.
    pub fn released(&mut self, serial: u32) {
        for held in self.held.iter_mut().filter(|h| **h == Some(serial)) {
            *held = None;
        }
    }
}

/// A picture's memory, the core's view of it and pocket-fb's: a buffer for every size it was shown at. Dropped in this order.
struct Slot {
    buffers: Vec<((u32, u32), Buffer)>,
    texture: glow::Texture,
    bo: DmaBo,
}

/// The memory a core renders into in turn.
pub struct Ring {
    slots: Vec<Slot>,
    pub turns: Turns,
    /// The size of the picture in `Turns::last`; the memory is as large as the core's largest.
    last_size: (u32, u32),
}

impl Ring {
    /// `slots` pictures of `size`. A failure on the way leaves nothing behind.
    ///
    /// # Safety
    /// `egl`'s context is current on this thread, `api` was loaded from it.
    pub unsafe fn new(egl: &Egl, api: &DmabufApi, slots: usize, size: (u32, u32)) -> Result<Ring, String> {
        let mut ring = Ring { slots: Vec::with_capacity(slots), turns: Turns::new(slots), last_size: (0, 0) };
        for _ in 0..slots {
            let made = egl.alloc_dmabuf(size).and_then(|bo| {
                let desc = DmabufDesc { fd: bo.fd.as_fd(), fourcc: GBM_FORMAT_ABGR8888, size: bo.size, stride: bo.stride, offset: bo.offset, modifier: bo.modifier.unwrap_or(DRM_FORMAT_MOD_LINEAR) };
                let texture = api.texture(egl, &desc)?;
                Ok(Slot { buffers: Vec::new(), texture, bo })
            });
            match made {
                Ok(slot) => ring.slots.push(slot),
                Err(e) => {
                    ring.delete(&egl.gl);
                    return Err(e);
                }
            }
        }
        Ok(ring)
    }

    pub fn textures(&self) -> Vec<glow::Texture> {
        self.slots.iter().map(|s| s.texture).collect()
    }

    /// The newest picture: its texture and size.
    pub fn last(&self) -> Option<(glow::Texture, (u32, u32))> {
        self.turns.last().map(|slot| (self.slots[slot].texture, self.last_size))
    }

    /// A picture of `size` is finished in `write` (`Turns::finished`).
    pub fn finished(&mut self, size: (u32, u32)) -> Option<Turn> {
        self.last_size = size;
        self.turns.finished()
    }

    pub fn has_size(&self, size: (u32, u32)) -> bool {
        self.slots.iter().all(|s| s.buffers.iter().any(|(of, _)| *of == size))
    }

    /// Buffers of `size` on every slot, in one question to pocket-fb. The sizes it makes room for go first.
    pub fn add_size(&mut self, out: &mut DmabufOut, size: (u32, u32), bottom_left: bool) -> Result<(), String> {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            while slot.buffers.len() >= SIZES_KEPT {
                // A slot is on loan once at most, so of two buffers one is always free to go.
                let Some(free) = slot.buffers.iter().position(|(_, b)| !self.turns.holds(i, b.serial)) else { break };
                slot.buffers.remove(free);
            }
        }
        let bos: Vec<&DmaBo> = self.slots.iter().map(|s| &s.bo).collect();
        let made = out.buffers(&bos, size, bottom_left)?;
        for (slot, buffer) in self.slots.iter_mut().zip(made) {
            slot.buffers.push((size, buffer));
        }
        Ok(())
    }

    /// Hands `slot`'s picture (`last_size`) to pocket-fb.
    pub fn show(&mut self, out: &mut DmabufOut, slot: usize) -> Result<(), String> {
        let size = self.last_size;
        let (_, buffer) = self.slots[slot].buffers.iter().find(|(of, _)| *of == size).ok_or("no buffer of this picture's size")?;
        out.commit(buffer, size)?;
        self.turns.handed(slot, buffer.serial);
        Ok(())
    }

    /// Destroys the buffers pocket-fb doesn't have, before a ring of another size asks for its own.
    pub fn drop_free_buffers(&mut self) {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            slot.buffers.retain(|(_, b)| self.turns.holds(i, b.serial));
        }
    }

    /// Destroys every buffer. What pocket-fb still shows stays valid there.
    pub fn drop_buffers(&mut self) {
        for slot in &mut self.slots {
            slot.buffers.clear();
        }
    }

    /// The end of the ring: the buffers first, then the textures, the memory last. What pocket-fb still shows stays valid there.
    ///
    /// # Safety
    /// The context the textures were made in is current.
    pub unsafe fn delete(&mut self, gl: &glow::Context) {
        self.drop_buffers();
        for slot in self.slots.drain(..) {
            gl.delete_texture(slot.texture);
        }
    }
}

/// A `wl_buffer` of ours, destroyed with this. pocket-fb names it when it gives it back; the serial tells it from every other.
pub struct Buffer {
    wl: wl_buffer::WlBuffer,
    serial: u32,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.wl.destroy();
    }
}

/// What pocket-fb said on our queue.
#[derive(Default)]
struct State {
    /// The interface's name and version among the globals.
    global: Option<(u32, u32)>,
    /// pocket-fb took the interface back: it lost its GPU.
    gone: bool,
    synced: bool,
    /// The formats it takes in linear memory.
    formats: Vec<u32>,
    /// The answers for new buffers, by the place asked for.
    made: Vec<(usize, Option<wl_buffer::WlBuffer>)>,
    released: Vec<u32>,
}

/// The game's window as a place for pictures in GPU memory: a queue of our own on Winit's connection, as softbuffer has one.
pub struct DmabufOut {
    dmabuf: dmabuf_v1::ZwpLinuxDmabufV1,
    /// Winit's surface, borrowed: never destroyed here.
    surface: wl_surface::WlSurface,
    format: u32,
    serial: u32,
    /// Questions for buffers that weren't answered in time (`settled`).
    unanswered: Vec<params_v1::ZwpLinuxBufferParamsV1>,
    state: State,
    queue: EventQueue<State>,
    conn: Connection,
    /// Last: the surface and the connection above are the window's.
    window: Rc<Window>,
}

impl DmabufOut {
    /// Asks pocket-fb for the interface, which only the game whose picture it draws gets (`pocket_picture` first).
    pub fn connect(window: Rc<Window>) -> Result<DmabufOut, String> {
        let handle = |e: raw_window_handle::HandleError| format!("the window: {e}");
        let display = window.display_handle().map_err(handle)?.as_raw();
        let surface = window.window_handle().map_err(handle)?.as_raw();
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (display, surface) else {
            return Err("not a Wayland window".into());
        };
        // SAFETY: Winit's display, alive while the window is; `window` keeps that until this is dropped. `brick_gles` drops it before the
        // event loop ends.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) });
        // SAFETY: Winit's `wl_surface` on that display, as long as the window lives.
        let surface = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.surface.as_ptr().cast()) }
            .and_then(|id| wl_surface::WlSurface::from_id(&conn, id))
            .map_err(|e| format!("the window's surface: {e}"))?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let mut state = State::default();
        let registry = conn.display().get_registry(&qh, ());
        round_trip(&conn, &mut queue, &mut state)?;
        let (name, version) = state.global.ok_or("pocket-fb offers no GPU buffers")?;
        if version < 3 {
            return Err(format!("pocket-fb offers version {version} of the GPU buffers, 3 is needed"));
        }
        let dmabuf = registry.bind::<dmabuf_v1::ZwpLinuxDmabufV1, _, _>(name, 3, &qh, ());
        let mut out = DmabufOut { dmabuf, surface, format: 0, serial: 0, unanswered: Vec::new(), state, queue, conn, window };
        round_trip(&out.conn, &mut out.queue, &mut out.state)?;
        // Without the alpha first: a core's half-transparent picture would let what is behind it through.
        out.format = [GBM_FORMAT_XBGR8888, GBM_FORMAT_ABGR8888].into_iter().find(|f| out.state.formats.contains(f)).ok_or("pocket-fb takes no linear RGBA picture")?;
        Ok(out)
    }

    /// The format's four letters, for the log.
    pub fn format(&self) -> String {
        crate::brick_gbm::fourcc_name(self.format)
    }

    /// A buffer of `size` on each of `bos`, whose first rows it covers. Waits for pocket-fb's answers (`CREATE_WAIT`).
    fn buffers(&mut self, bos: &[&DmaBo], size: (u32, u32), bottom_left: bool) -> Result<Vec<Buffer>, String> {
        // libwayland gives up the whole connection, and with it the window, when it can't duplicate a descriptor. So see first that it can.
        let room: Result<Vec<OwnedFd>, _> = bos.iter().map(|bo| bo.fd.try_clone()).collect();
        drop(room.map_err(|e| format!("no descriptors left: {e}"))?);
        let qh = self.queue.handle();
        self.state.made.clear();
        let flags = if bottom_left { params_v1::Flags::YInvert } else { params_v1::Flags::empty() };
        let asked: Vec<_> = bos.iter().enumerate().map(|(i, bo)| {
            let params = self.dmabuf.create_params(&qh, i);
            let modifier = bo.modifier.unwrap_or(DRM_FORMAT_MOD_LINEAR);
            params.add(bo.fd.as_fd(), 0, bo.offset, bo.stride, (modifier >> 32) as u32, modifier as u32);
            params.create(size.0 as i32, size.1 as i32, self.format, flags);
            params
        }).collect();
        let waited = wait(&self.conn, &mut self.queue, &mut self.state, |s| s.gone || s.made.len() == bos.len());
        if matches!(waited, Ok(false)) {
            self.unanswered = asked;
        } else {
            asked.iter().for_each(|params| params.destroy());
        }
        let mut made: Vec<(usize, Option<Buffer>)> = self.state.made.drain(..).map(|(i, wl)| {
            let buffer = wl.map(|wl| {
                self.serial += 1;
                if let Some(serial) = wl.data::<AtomicU32>() {
                    serial.store(self.serial, Ordering::Relaxed);
                }
                Buffer { wl, serial: self.serial }
            });
            (i, buffer)
        }).collect();
        if !waited? {
            return Err(format!("pocket-fb didn't answer within {} ms", answer_limit().as_millis()));
        }
        self.still_there()?;
        made.sort_by_key(|(i, _)| *i);
        made.into_iter().map(|(_, b)| b.ok_or_else(|| "pocket-fb can't draw from this memory".to_string())).collect()
    }

    /// Whether every question was answered. After a late answer pocket-fb has a buffer nobody else knows of, with the memory it is on:
    /// this end has to stay until then, and gives it back.
    pub fn settled(&mut self) -> bool {
        if self.unanswered.is_empty() {
            return true;
        }
        let heard = self.pump(&mut Turns::new(0));
        for (place, buffer) in self.state.made.drain(..) {
            self.unanswered.retain(|params| params.data::<usize>() != Some(&place) || {
                params.destroy();
                false
            });
            if let Some(buffer) = buffer {
                buffer.destroy();
            }
        }
        // Without the interface the answers come all the same (`failed`); without the connection nothing does.
        self.unanswered.is_empty() || (heard.is_err() && !self.state.gone)
    }

    /// Reads what pocket-fb said, without waiting, and tells `turns` which slots came back.
    pub fn pump(&mut self, turns: &mut Turns) -> Result<(), String> {
        self.queue.dispatch_pending(&mut self.state).map_err(ended)?;
        // Winit and softbuffer read this connection too: whoever reads leaves each its own events.
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(ended(e)),
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(ended)?;
        for serial in self.state.released.drain(..) {
            turns.released(serial);
        }
        self.still_there()
    }

    pub fn window(&self) -> Rc<Window> {
        self.window.clone()
    }

    fn still_there(&self) -> Result<(), String> {
        if self.state.gone { Err("pocket-fb took the GPU buffers back".into()) } else { Ok(()) }
    }

    fn commit(&mut self, buffer: &Buffer, (w, h): (u32, u32)) -> Result<(), String> {
        self.surface.attach(Some(&buffer.wl), 0, 0);
        if self.surface.version() < 4 {
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
        } else {
            self.surface.damage_buffer(0, 0, w as i32, h as i32);
        }
        self.surface.commit();
        flush(&self.conn)
    }
}

impl Drop for DmabufOut {
    fn drop(&mut self) {
        self.dmabuf.destroy();
        let _ = self.conn.flush();
    }
}

fn ended(e: impl std::fmt::Display) -> String {
    format!("the connection to pocket-fb ended: {e}")
}

/// Sends what waits. A full socket is no failure: the rest goes with the next one.
fn flush(conn: &Connection) -> Result<(), String> {
    match conn.flush() {
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        other => other.map_err(ended),
    }
}

/// Everything sent before this is answered.
fn round_trip(conn: &Connection, queue: &mut EventQueue<State>, state: &mut State) -> Result<(), String> {
    state.synced = false;
    let _answer = conn.display().sync(&queue.handle(), ());
    if wait(conn, queue, state, |s| s.synced)? { Ok(()) } else { Err("pocket-fb didn't answer".into()) }
}

/// Reads events until `done`; false when `answer_limit` is over first.
fn wait(conn: &Connection, queue: &mut EventQueue<State>, state: &mut State, done: impl Fn(&State) -> bool) -> Result<bool, String> {
    let until = Instant::now() + answer_limit();
    loop {
        queue.dispatch_pending(state).map_err(ended)?;
        if done(state) {
            return Ok(true);
        }
        flush(conn)?;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one live pollfd.
        let ready = unsafe { libc::poll(&mut fd, 1, left.as_millis() as i32 + 1) };
        if ready > 0 {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(ended(e)),
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(state: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == dmabuf_v1::ZwpLinuxDmabufV1::interface().name => state.global = Some((name, version)),
            wl_registry::Event::GlobalRemove { name } if state.global.is_some_and(|(ours, _)| ours == name) => state.gone = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.synced = true;
    }
}

impl Dispatch<dmabuf_v1::ZwpLinuxDmabufV1, ()> for State {
    fn event(state: &mut Self, _: &dmabuf_v1::ZwpLinuxDmabufV1, event: dmabuf_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let dmabuf_v1::Event::Modifier { format, modifier_hi, modifier_lo } = event {
            if u64::from(modifier_hi) << 32 | u64::from(modifier_lo) == DRM_FORMAT_MOD_LINEAR {
                state.formats.push(format);
            }
        }
    }
}

impl Dispatch<params_v1::ZwpLinuxBufferParamsV1, usize> for State {
    fn event(state: &mut Self, _: &params_v1::ZwpLinuxBufferParamsV1, event: params_v1::Event, place: &usize, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            params_v1::Event::Created { buffer } => state.made.push((*place, Some(buffer))),
            params_v1::Event::Failed => state.made.push((*place, None)),
            _ => {}
        }
    }

    event_created_child!(State, params_v1::ZwpLinuxBufferParamsV1, [
        params_v1::EVT_CREATED_OPCODE => (wl_buffer::WlBuffer, AtomicU32::new(0)),
    ]);
}

impl Dispatch<wl_buffer::WlBuffer, AtomicU32> for State {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, serial: &AtomicU32, _: &Connection, _: &QueueHandle<Self>) {
        state.released.push(serial.load(Ordering::Relaxed));
    }
}

#[cfg(test)]
mod tests {
    use super::{ring_slots, Turn, Turns, Wanted, SIZES_KEPT};
    use crate::brick_gles::READBACK_OFF_BEHIND;

    #[test]
    fn only_two_values_ask_for_it() {
        let of = |v: &str| Wanted::from_var(Some(std::ffi::OsStr::new(v)));
        assert_eq!((of("1"), of("linear")), (Wanted::On, Wanted::Linear));
        for v in ["0", "", "on", "true", "LINEAR", "2"] {
            assert_eq!(of(v), Wanted::Off, "{v:?}");
        }
        assert_eq!(Wanted::from_var(None), Wanted::Off);
    }

    /// The bridge as this test keeps its books: what it was given and hasn't returned, the oldest first.
    #[derive(Default)]
    struct Bridge {
        has: Vec<(usize, u32)>,
        serial: u32,
    }

    impl Bridge {
        fn takes(&mut self, turns: &mut Turns, slot: usize) {
            self.serial += 1;
            self.has.push((slot, self.serial));
            turns.handed(slot, self.serial);
        }

        fn returns(&mut self, turns: &mut Turns, which: usize) {
            let (_, serial) = self.has.remove(which);
            turns.released(serial);
        }

        fn has_slot(&self, slot: usize) -> bool {
            self.has.iter().any(|(s, _)| *s == slot)
        }
    }

    #[test]
    fn the_ring_never_writes_into_a_held_buffer() {
        for slots in 2..=ring_slots(READBACK_OFF_BEHIND) {
            for seed in 1..200u32 {
                let (mut turns, mut bridge, mut random) = (Turns::new(slots), Bridge::default(), seed.wrapping_mul(2_654_435_761) | 1);
                let mut next = |n: u32| {
                    random ^= random << 13;
                    random ^= random >> 17;
                    random ^= random << 5;
                    random % n
                };
                // Which picture each slot has, and the newest one drawn.
                let (mut holds, mut drawn, mut shown, mut dropped) = (vec![0u32; slots], 0, Vec::new(), 0u32);
                for step in 0..400 {
                    match next(5) {
                        0 | 1 => {
                            let write = turns.write();
                            assert!(!bridge.has_slot(write), "{slots} slots, seed {seed}, step {step}: drawn into a slot the bridge has");
                            drawn += 1;
                            holds[write] = drawn;
                            match turns.finished() {
                                Some(Turn { show, write }) => {
                                    assert!(show != write && !bridge.has_slot(write));
                                    shown.push(holds[show]);
                                    bridge.takes(&mut turns, show);
                                }
                                None => {
                                    assert_eq!(bridge.has.len(), slots - 1, "left out only with every other slot gone");
                                    dropped += 1;
                                }
                            }
                        }
                        2 => {
                            if let Some(Turn { show, write }) = turns.repeated() {
                                assert!(show != write && !bridge.has_slot(write) && !bridge.has_slot(show));
                                shown.push(holds[show]);
                                bridge.takes(&mut turns, show);
                                dropped -= 1;
                            }
                        }
                        _ if !bridge.has.is_empty() => {
                            let which = next(bridge.has.len() as u32) as usize;
                            bridge.returns(&mut turns, which);
                        }
                        _ => {}
                    }
                    if drawn > 0 {
                        assert_eq!(holds[turns.last().unwrap()], drawn, "the newest picture is still whole, shown or not");
                    }
                }
                assert!(shown.is_sorted_by(|a, b| a < b), "every picture once, in order");
                assert_eq!((turns.shown as usize, turns.dropped), (shown.len(), dropped));
            }
        }
    }

    /// A game the GPU can't keep up with: one picture on the screen, two on their way, and the core draws the next.
    #[test]
    fn three_unfinished_frames_still_leave_a_slot() {
        assert_eq!((ring_slots(READBACK_OFF_BEHIND), ring_slots(1)), (4, 3));
        let (mut turns, mut bridge) = (Turns::new(ring_slots(READBACK_OFF_BEHIND)), Bridge::default());
        for n in 0..100 {
            let turn = turns.finished().unwrap_or_else(|| panic!("picture {n} was left out"));
            bridge.takes(&mut turns, turn.show);
            // The oldest comes back only when the third after it is there.
            if bridge.has.len() == 1 + READBACK_OFF_BEHIND {
                bridge.returns(&mut turns, 0);
                let turn = turns.finished().expect("room for one more");
                bridge.takes(&mut turns, turn.show);
                assert_eq!(bridge.has.len(), 3);
                bridge.returns(&mut turns, 0);
            }
        }
        assert_eq!(turns.dropped, 0);
        // All three held: the fourth is drawn, only the one after it has to wait.
        let (mut turns, mut bridge) = (Turns::new(ring_slots(READBACK_OFF_BEHIND)), Bridge::default());
        for _ in 0..3 {
            let turn = turns.finished().expect("a slot for each unfinished picture");
            bridge.takes(&mut turns, turn.show);
        }
        assert!(!bridge.has_slot(turns.write()));
        assert_eq!((turns.finished(), turns.dropped), (None, 1));
    }

    #[test]
    fn a_picture_left_out_is_shown_when_the_game_stands_still() {
        let (mut turns, mut bridge) = (Turns::new(2), Bridge::default());
        let first = turns.finished().unwrap();
        bridge.takes(&mut turns, first.show);
        assert_eq!((turns.finished(), turns.dropped, turns.last()), (None, 1, Some(1)));
        assert_eq!(turns.repeated(), None, "still no slot");
        bridge.returns(&mut turns, 0);
        assert_eq!(turns.repeated(), Some(Turn { show: 1, write: 0 }));
        assert_eq!((turns.repeated(), turns.dropped, turns.last()), (None, 0, Some(1)), "once");
    }

    #[test]
    fn a_buffer_of_an_older_ring_frees_nothing() {
        let mut turns = Turns::new(3);
        let turn = turns.finished().unwrap();
        turns.handed(turn.show, 9);
        turns.released(3);
        assert!(turns.holds(turn.show, 9));
        turns.released(9);
        assert!(!turns.holds(turn.show, 9));
    }

    /// pocket-fb's limit for one game (`MAX_GPU_BUFFERS`): two sizes on every slot, and a new ring's first.
    #[test]
    fn two_rings_fit_in_what_the_bridge_takes() {
        let slots = ring_slots(READBACK_OFF_BEHIND);
        assert!(slots * SIZES_KEPT + slots <= 16);
    }
}
