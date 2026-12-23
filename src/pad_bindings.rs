//! Physical controller layouts, keyed by controller identity, shared by shelf and pocket-core.
use super::{Button, PadEvent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

pub const FILE: &str = "controllers.json";
pub const BUTTONS: [Button; 16] = [Button::South, Button::East, Button::North, Button::West,
    Button::L1, Button::R1, Button::L2, Button::R2, Button::L3, Button::R3,
    Button::Select, Button::Start, Button::Up, Button::Down, Button::Left, Button::Right];

/// How an external controller opens the pause menu (in games) and Quick settings (on Home).
/// The built-in Pocket pad always keeps its own HOME/MENU key (`Layout::effective_pause`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseKey {
    /// The controller's own HOME button (default).
    #[default]
    Home,
    /// Pressing Select and Start together on this controller acts as HOME.
    SelectStart,
    /// L1 acts as HOME instead of its gameplay button.
    L1,
    /// R1 acts as HOME instead of its gameplay button.
    R1,
    /// L2 acts as HOME instead of its gameplay button.
    L2,
    /// R2 acts as HOME instead of its gameplay button.
    R2,
    /// L3 acts as HOME instead of its gameplay button.
    L3,
    /// R3 acts as HOME instead of its gameplay button.
    R3,
}

impl PauseKey {
    pub const ALL: [PauseKey; 8] = [
        PauseKey::Home,
        PauseKey::SelectStart,
        PauseKey::L1,
        PauseKey::R1,
        PauseKey::L2,
        PauseKey::R2,
        PauseKey::L3,
        PauseKey::R3,
    ];

    pub fn is_default(&self) -> bool {
        *self == PauseKey::Home
    }

    pub fn label(self) -> &'static str {
        match self {
            PauseKey::Home => "HOME",
            PauseKey::SelectStart => "Select + Start",
            PauseKey::L1 => "L1",
            PauseKey::R1 => "R1",
            PauseKey::L2 => "L2",
            PauseKey::R2 => "R2",
            PauseKey::L3 => "L3",
            PauseKey::R3 => "R3",
        }
    }

    pub fn step(self, forward: bool) -> PauseKey {
        let i = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[(i + if forward { 1 } else { n - 1 }) % n]
    }

    pub fn single_button(self) -> Option<Button> {
        match self {
            PauseKey::L1 => Some(Button::L1),
            PauseKey::R1 => Some(Button::R1),
            PauseKey::L2 => Some(Button::L2),
            PauseKey::R2 => Some(Button::R2),
            PauseKey::L3 => Some(Button::L3),
            PauseKey::R3 => Some(Button::R3),
            PauseKey::Home | PauseKey::SelectStart => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    roles: [Button; 16],
    #[serde(default, skip_serializing_if = "PauseKey::is_default")]
    pub pause: PauseKey,
}

impl Default for Layout {
    fn default() -> Self { Self { roles: BUTTONS, pause: PauseKey::Home } }
}

impl Layout {
    fn valid(&self) -> bool { BUTTONS.iter().all(|b| self.roles.iter().filter(|r| *r == b).count() == 1) }
    pub fn role(&self, physical: Button) -> Button {
        BUTTONS.iter().position(|b| *b == physical).map(|i| self.roles[i]).unwrap_or(physical)
    }
    pub fn physical(&self, role: Button) -> Button {
        BUTTONS.iter().find(|b| self.role(**b) == role).copied().unwrap_or(role)
    }
    /// Pause trigger in effect for `key`: the built-in Pocket pad always keeps its own HOME/MENU button.
    pub fn effective_pause(&self, key: &str) -> PauseKey {
        if key == super::BUILTIN { PauseKey::Home } else { self.pause }
    }
    /// Assign physical to role, swapping the previous occupant. No duplicate or unreachable button.
    pub fn assign(&mut self, physical: Button, role: Button) -> Option<Button> {
        let p = BUTTONS.iter().position(|b| *b == physical)?;
        let other = self.roles.iter().position(|r| *r == role)?;
        if p == other { return None; }
        self.roles.swap(p, other);
        Some(BUTTONS[other])
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub devices: BTreeMap<String, Layout>,
}

impl Profiles {
    pub fn load(dir: &Path) -> Self {
        let mut p: Self = std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        p.devices.retain(|_, l| l.valid());
        p
    }
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        crate::fsutil::write_atomic(&dir.join(FILE), &serde_json::to_vec(self).map_err(std::io::Error::other)?)
    }
    pub fn layout(&self, key: &str) -> Layout { self.devices.get(key).copied().unwrap_or_default() }
}

#[derive(Default)]
struct Store { profiles: Profiles, stamp: Option<std::time::SystemTime>, initialized: bool }
static STORE: OnceLock<RwLock<Store>> = OnceLock::new();
// Workers serialize disk transactions separately. UI readers only wait for the
// in-memory publication, never for an SD-card read or atomic write/fsync.
static DISK: Mutex<()> = Mutex::new(());
fn store() -> &'static RwLock<Store> { STORE.get_or_init(|| RwLock::new(Store::default())) }
fn data_dir() -> PathBuf { std::env::var_os("POCKETUI_DATA").map(PathBuf::from).unwrap_or_else(|| "/storage/.config/pocket-ui".into()) }

/// Supervisor thread only: pick up saves by the UI in both processes, also while no buttons are pressed.
pub fn refresh() {
    refresh_from(&data_dir());
}

/// Reloads controller bindings from `dir` immediately (used after restoring a migration bundle).
pub fn refresh_from(dir: &Path) {
    let _disk = DISK.lock().unwrap_or_else(|p| p.into_inner());
    let stamp = std::fs::metadata(dir.join(FILE)).and_then(|m| m.modified()).ok();
    let reload = {
        let s = store().read().unwrap_or_else(|p| p.into_inner());
        !s.initialized || stamp != s.stamp
    };
    if reload {
        let profiles = Profiles::load(dir);
        *store().write().unwrap_or_else(|p| p.into_inner()) = Store { profiles, stamp, initialized: true };
    }
}

/// Forces an unconditional reload of `controllers.json` from `dir` even when the filesystem
/// timestamp has coarse granularity.
pub fn reload_from(dir: &Path) {
    let _disk = DISK.lock().unwrap_or_else(|p| p.into_inner());
    let stamp = std::fs::metadata(dir.join(FILE)).and_then(|m| m.modified()).ok();
    let profiles = Profiles::load(dir);
    *store().write().unwrap_or_else(|p| p.into_inner()) = Store { profiles, stamp, initialized: true };
}
pub fn layout(key: &str) -> Layout { store().read().unwrap_or_else(|p| p.into_inner()).profiles.layout(key) }

/// Called on a worker: persist before publishing, so a failed save never claims success.
pub fn save_layout(dir: &Path, key: &str, layout: Layout) -> std::io::Result<()> {
    let _disk = DISK.lock().unwrap_or_else(|p| p.into_inner());
    let mut next = Profiles::load(dir);
    next.devices.insert(key.into(), layout);
    next.save(dir)?;
    let stamp = std::fs::metadata(dir.join(FILE)).and_then(|m| m.modified()).ok();
    *store().write().unwrap_or_else(|p| p.into_inner()) = Store { profiles: next, stamp, initialized: true };
    Ok(())
}

/// How long the first key of a Select + Start pause stays back while the other may follow: a press of both "together"
/// lands within it. Only Select and Start of a controller set to `PauseKey::SelectStart` wait; every other button goes
/// on at once. A tap shorter than this goes on whole when it is let go; a longer hold goes on when the time is up
/// (`Remap::tick`).
pub const CHORD_WINDOW: Duration = Duration::from_millis(100);

#[derive(Default)]
struct SourceRemap {
    /// Held physical buttons: (physical, logical_role, emitted_down).
    held: Vec<(Button, Button, bool)>,
    /// True while a Select + Start pause chord is actively holding `Button::Mode`.
    chord_mode: bool,
    /// The first key of a possible Select + Start, kept back until this time (`CHORD_WINDOW`): (physical, role, until).
    pending: Option<(Button, Button, Instant)>,
    /// Everything holding `Button::Mode` now (HOME, a single-button pause key, the chord): Mode goes down with the first
    /// and up with the last let go, so one of them let go never closes what another still holds.
    mode_holds: usize,
}

impl SourceRemap {
    fn mode_down(&mut self, source: usize, out: &mut Vec<PadEvent>) {
        if self.mode_holds == 0 {
            out.push(PadEvent::Button { source, button: Button::Mode, pressed: true });
        }
        self.mode_holds += 1;
    }

    fn mode_up(&mut self, source: usize, out: &mut Vec<PadEvent>) {
        if self.mode_holds == 1 {
            out.push(PadEvent::Button { source, button: Button::Mode, pressed: false });
        }
        self.mode_holds = self.mode_holds.saturating_sub(1);
    }

    /// The kept-back chord key goes on now (its time is up, or another button came first).
    fn flush_pending(&mut self, source: usize, out: &mut Vec<PadEvent>) {
        let Some((physical, role, _)) = self.pending.take() else { return };
        if let Some(entry) = self.held.iter_mut().find(|(p, _, _)| *p == physical) {
            entry.2 = true;
            out.push(PadEvent::Button { source, button: role, pressed: true });
        }
    }
}

/// Remember the role of a held button, even when its profile changes before release,
/// and translate an external controller's configured `PauseKey` into `Button::Mode`.
#[derive(Default)]
pub struct Remap {
    sources: BTreeMap<(String, usize), SourceRemap>,
}

impl Remap {
    pub fn events(&mut self, key: &str, layout: &Layout, ev: PadEvent) -> Vec<PadEvent> {
        self.events_at(key, layout, ev, Instant::now())
    }

    /// [`Remap::events`] at `now` (the tests' clock).
    pub fn events_at(&mut self, key: &str, layout: &Layout, ev: PadEvent, now: Instant) -> Vec<PadEvent> {
        match ev {
            PadEvent::Button { source, button: physical, pressed } => {
                let state = self.sources.entry((key.into(), source)).or_default();
                let pause = layout.effective_pause(key);
                let mut out = Vec::new();
                if pressed {
                    if let Some((_, role, emitted)) = state.held.iter().find(|(p, _, _)| *p == physical).copied() {
                        if emitted {
                            out.push(PadEvent::Button { source, button: role, pressed: true });
                        }
                        return out;
                    }
                    let role = layout.role(physical);
                    let chord_key = pause == PauseKey::SelectStart && matches!(role, Button::Select | Button::Start);
                    // Another button while a chord key waits: the waiting key first, in the order they were pressed.
                    if !chord_key {
                        state.flush_pending(source, &mut out);
                    }
                    if pause.single_button() == Some(role) || role == Button::Mode {
                        state.held.push((physical, Button::Mode, false));
                        state.mode_down(source, &mut out);
                    } else if chord_key {
                        let other = if role == Button::Select { Button::Start } else { Button::Select };
                        let other_down = state.held.iter().any(|(_, r, _)| *r == other);
                        if other_down {
                            state.held.push((physical, role, false));
                            // The waiting key never reached the game: nothing of it to take back.
                            state.pending = None;
                            if !state.chord_mode {
                                state.chord_mode = true;
                                // Emit Mode down BEFORE releasing the first chord key so shelf Select/Start tap handlers
                                // disarm first and pocket-core/shelf never observe Select+Start held together.
                                state.mode_down(source, &mut out);
                                for (_, r, emitted) in &mut state.held {
                                    if matches!(*r, Button::Select | Button::Start) && *emitted {
                                        *emitted = false;
                                        out.push(PadEvent::Button { source, button: *r, pressed: false });
                                    }
                                }
                            }
                        } else {
                            // Kept back: the other key may follow within `CHORD_WINDOW`.
                            state.held.push((physical, role, false));
                            state.pending = Some((physical, role, now + CHORD_WINDOW));
                        }
                    } else {
                        state.held.push((physical, role, true));
                        out.push(PadEvent::Button { source, button: role, pressed: true });
                    }
                } else {
                    let at = state.held.iter().position(|(p, _, _)| *p == physical);
                    if let Some(i) = at {
                        let (_, role, emitted) = state.held.remove(i);
                        if state.pending.is_some_and(|(p, _, _)| p == physical) {
                            // A tap within the window: it goes on whole, once.
                            state.pending = None;
                            out.push(PadEvent::Button { source, button: role, pressed: true });
                            out.push(PadEvent::Button { source, button: role, pressed: false });
                        } else if emitted {
                            out.push(PadEvent::Button { source, button: role, pressed: false });
                        }
                        if role == Button::Mode {
                            state.mode_up(source, &mut out);
                        }
                        if state.chord_mode && matches!(role, Button::Select | Button::Start) {
                            state.chord_mode = false;
                            state.mode_up(source, &mut out);
                        }
                    } else {
                        out.push(PadEvent::Button { source, button: layout.role(physical), pressed: false });
                    }
                }
                out
            }
            PadEvent::Disconnected { source } => {
                self.sources.remove(&(key.into(), source));
                vec![PadEvent::Disconnected { source }]
            }
            other => vec![other],
        }
    }

    pub fn event(&mut self, key: &str, layout: &Layout, ev: PadEvent) -> PadEvent {
        self.events(key, layout, ev).into_iter().next().unwrap_or(PadEvent::Raw { source: 0, text: String::new(), key: None })
    }

    /// When a kept-back chord key is due ([`Remap::tick`]); None when none waits. The pad's reader sleeps until then.
    pub fn due(&self) -> Option<Instant> {
        self.sources.values().filter_map(|s| s.pending.map(|(_, _, until)| until)).min()
    }

    /// Chord keys whose window ran out at `now` go on as held (Select held for a game's map).
    pub fn tick(&mut self, now: Instant) -> Vec<PadEvent> {
        let mut out = Vec::new();
        for ((_, source), state) in &mut self.sources {
            if state.pending.is_some_and(|(_, _, until)| now >= until) {
                state.flush_pending(*source, &mut out);
            }
        }
        out
    }
}

/// How long Controller setup waits for a button before it gives up by itself.
pub const CAPTURE_WAIT: Duration = Duration::from_secs(8);

/// Controller setup waiting for a button of the selected controller (`app_controllers`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture {
    /// The action that gets the button.
    pub target: Button,
    /// Without a press by then the capture ends and nothing changes.
    pub until: Instant,
}

/// What a press does to a capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureStep {
    /// The capture ends, nothing changes.
    Cancel,
    /// The selected controller's button: it gets the action.
    Take,
    /// Another controller: nothing happens (it can't steal the capture).
    Swallow,
}

impl Capture {
    pub fn new(target: Button, now: Instant) -> Capture {
        Capture { target, until: now + CAPTURE_WAIT }
    }

    /// A press of `button` on controller `key` while `selected` is set up. HOME on any controller cancels (HOME is no
    /// action, so it can never be captured); while another controller is set up, any button of the Pocket's own
    /// controls cancels too, so the menus always stay in reach of the Pocket (06.11.: a Bluetooth pad's capture left
    /// the RG35XX Plus without a way out).
    pub fn press(&self, key: &str, selected: &str, button: Button) -> CaptureStep {
        if button == Button::Mode {
            CaptureStep::Cancel
        } else if key == selected {
            CaptureStep::Take
        } else if key == super::BUILTIN {
            CaptureStep::Cancel
        } else {
            CaptureStep::Swallow
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        now >= self.until
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn assigning_an_occupied_button_swaps_and_keeps_every_action_reachable() {
        let mut l = Layout::default();
        assert_eq!(l.assign(Button::L2, Button::East), Some(Button::East));
        assert_eq!(l.role(Button::L2), Button::East);
        assert_eq!(l.role(Button::East), Button::L2);
        assert!(l.valid());
    }
    #[test]
    fn two_identical_pads_keep_distinct_layouts_across_restart_and_seat_changes() {
        let d = tempfile::tempdir().unwrap();
        let mut p = Profiles::default();
        let mut l = Layout::default(); l.assign(Button::L2, Button::South);
        p.devices.insert("bt:pad-a".into(), l); p.save(d.path()).unwrap();
        let p = Profiles::load(d.path());
        assert_eq!(p.layout("bt:pad-a"), l);
        assert_eq!(p.layout("bt:pad-b"), Layout::default());
        assert_eq!(p.layout(super::super::BUILTIN), Layout::default());
    }
    #[test]
    fn a_mapping_changed_while_held_releases_the_original_action() {
        let mut r = Remap::default(); let mut l = Layout::default();
        let ev = |pressed| PadEvent::Button { source: 3, button: Button::L2, pressed };
        r.event("bt:a", &l, ev(true)); l.assign(Button::L2, Button::South);
        assert!(matches!(r.event("bt:a", &l, ev(false)), PadEvent::Button { button: Button::L2, pressed: false, .. }));
        assert!(matches!(r.event("bt:a", &l, ev(true)), PadEvent::Button { button: Button::South, pressed: true, .. }));
    }
    #[test]
    fn a_capture_always_has_a_way_out() {
        let now = Instant::now();
        let c = Capture::new(Button::L2, now);
        let pad = "bt:00:00:5e:00:53:02";
        assert_eq!(c.press(pad, pad, Button::South), CaptureStep::Take);
        assert_eq!(c.press("bt:other", pad, Button::South), CaptureStep::Swallow, "another pad can't steal it");
        assert_eq!(c.press("bt:other", pad, Button::Mode), CaptureStep::Cancel, "HOME on any pad");
        assert_eq!(c.press(pad, pad, Button::Mode), CaptureStep::Cancel);
        for b in [Button::East, Button::South, Button::Up, Button::Mode] {
            assert_eq!(c.press(super::super::BUILTIN, pad, b), CaptureStep::Cancel, "the Pocket's {b:?} leaves a pad's capture");
        }
        // Setting up the Pocket's own controls: its buttons are what is captured, HOME still cancels.
        let builtin = super::super::BUILTIN;
        assert_eq!(c.press(builtin, builtin, Button::East), CaptureStep::Take);
        assert_eq!(c.press(builtin, builtin, Button::Mode), CaptureStep::Cancel);
        assert!(!BUTTONS.contains(&Button::Mode), "HOME can never be captured");
        // Nothing pressed: it ends by itself after about 8 s.
        assert!(!c.expired(now + Duration::from_secs(7)));
        assert!(c.expired(now + Duration::from_secs(8)));
    }

    #[test]
    fn external_select_plus_start_triggers_pause_and_quick_settings_without_blocking_single_presses() {
        use crate::hotkeys::{home_tap_step, Action, Enabled, Hotkeys};
        use crate::libretro::joypad;
        use crate::pad::{Controller, PadState};
        use crate::players::Inputs;
        use crate::shelf::StartTap;

        let key = "bt:00:00:5e:00:53:17";
        let mut layout = Layout::default();
        layout.pause = PauseKey::SelectStart;
        let mut remap = Remap::default();

        // A single tap of Select or of Start goes on whole, once, when it is let go (`CHORD_WINDOW`).
        let ev = |b, p| PadEvent::Button { source: 4, button: b, pressed: p };
        for b in [Button::Select, Button::Start] {
            assert!(remap.events(key, &layout, ev(b, true)).is_empty(), "{b:?} waits for its partner");
            assert!(matches!(
                remap.events(key, &layout, ev(b, false)).as_slice(),
                [PadEvent::Button { button: x, pressed: true, .. }, PadEvent::Button { button: y, pressed: false, .. }] if *x == b && *y == b
            ));
        }

        // Both orders of Select + Start: open pause menu in-game, never hold SELECT+START together in pocket-core,
        // never trigger StartTap (Settings) on Home, and open Quick settings on Home.
        for (first, second) in [(Button::Select, Button::Start), (Button::Start, Button::Select)] {
            let mut tap = false;
            let mut opened_pause = 0usize;
            let inputs = Inputs::new(vec![], None);
            inputs.feed(PadEvent::Connected {
                source: 4,
                controller: Controller { key: key.into(), name: "SNES Controller".into(), gamepad: true, node: String::new() },
            }, |_| {});
            inputs.arrange();
            let quit_mask = (1 << joypad::SELECT) | (1 << joypad::START);
            let mut start_tap = StartTap::default();
            let mut opened_settings = false;
            let mut pad_state = PadState::new(vec![]);
            let sys_dir = tempfile::tempdir().unwrap();
            let mut sys = crate::quick::Sys::for_test(
                std::sync::Arc::new(crate::system_ctl::MockHw::default()),
                sys_dir.path().to_path_buf(),
            );
            let shelf_ctx = crate::quick::Ctx { shelf: true, game: crate::quick::Game::None };
            let now = Instant::now();

            for raw in [ev(first, true), ev(second, true), ev(second, false), ev(first, false)] {
                for mapped in remap.events(key, &layout, raw) {
                    inputs.feed(mapped.clone(), |_| {});
                    assert!(!inputs.one_player_holds(quit_mask), "pause chord must never trigger pocket-core quit combo");
                    for merged in pad_state.merge(mapped) {
                        let _ = sys.pad(&merged, &shelf_ctx, now);
                        if let PadEvent::Button { button, pressed, .. } = merged {
                            let (next_tap, open) = home_tap_step(tap, button, pressed);
                            tap = next_tap;
                            opened_pause += open as usize;
                            if pressed {
                                start_tap.pressed(button, pad_state.is_pressed(Button::Select));
                            } else if start_tap.released(button) {
                                opened_settings = true;
                            }
                        }
                    }
                }
            }
            assert_eq!(opened_pause, 1, "Select+Start ({first:?} then {second:?}) must open the pause menu once");
            assert!(sys.quick_open(), "Select+Start ({first:?} then {second:?}) must open Quick settings on Home");
            assert!(!opened_settings, "Select+Start must not open Settings on Home");
            assert!(!pad_state.is_pressed(Button::Mode) && !pad_state.is_pressed(Button::Select) && !pad_state.is_pressed(Button::Start));
        }

        // Holding Select + Start and tapping R1 runs a HOME shortcut (Save) without opening the pause menu on release.
        let mut hk = Hotkeys::new(Enabled::default());
        let mut tap = false;
        let mut opened = 0usize;
        for raw in [
            ev(Button::Select, true),
            ev(Button::Start, true),
            ev(Button::R1, true),
            ev(Button::R1, false),
            ev(Button::Start, false),
            ev(Button::Select, false),
        ] {
            for mapped in remap.events(key, &layout, raw) {
                hk.feed(&mapped);
                if let PadEvent::Button { button, pressed, .. } = mapped {
                    let (t, open) = home_tap_step(tap, button, pressed);
                    tap = t;
                    opened += open as usize;
                }
            }
        }
        assert_eq!(hk.take(), [Action::Save]);
        assert_eq!(opened, 0, "shortcut must not also open the pause menu");
    }

    #[test]
    fn external_single_button_pause_persists_and_builtin_always_keeps_home() {
        let dir = tempfile::tempdir().unwrap();
        let key = "bt:00:00:5e:00:53:18";
        let mut l = Layout::default();
        l.pause = PauseKey::L2;
        save_layout(dir.path(), key, l).unwrap();
        let loaded = Profiles::load(dir.path()).layout(key);
        assert_eq!(loaded.pause, PauseKey::L2);

        // L2 on external pad becomes Mode; on builtin it stays L2 even if Layout.pause is modified.
        let mut remap = Remap::default();
        let down = PadEvent::Button { source: 2, button: Button::L2, pressed: true };
        let up = PadEvent::Button { source: 2, button: Button::L2, pressed: false };
        assert!(matches!(remap.events(key, &loaded, down.clone()).as_slice(), [PadEvent::Button { button: Button::Mode, pressed: true, .. }]));
        assert!(matches!(remap.events(key, &loaded, up.clone()).as_slice(), [PadEvent::Button { button: Button::Mode, pressed: false, .. }]));

        assert_eq!(loaded.effective_pause(super::super::BUILTIN), PauseKey::Home);
        assert!(matches!(remap.events(super::super::BUILTIN, &loaded, down).as_slice(), [PadEvent::Button { button: Button::L2, pressed: true, .. }]));
        assert!(matches!(remap.events(super::super::BUILTIN, &loaded, up).as_slice(), [PadEvent::Button { button: Button::L2, pressed: false, .. }]));

        // Legacy controllers.json without a "pause" field still deserializes cleanly to PauseKey::Home.
        let legacy = serde_json::json!({ "devices": { "bt:legacy": { "roles": BUTTONS } } });
        std::fs::write(dir.path().join(FILE), serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(Profiles::load(dir.path()).layout("bt:legacy").pause, PauseKey::Home);
    }

    fn down(b: Button) -> PadEvent { PadEvent::Button { source: 6, button: b, pressed: true } }
    fn up(b: Button) -> PadEvent { PadEvent::Button { source: 6, button: b, pressed: false } }
    fn said(evs: &[PadEvent]) -> Vec<(Button, bool)> {
        evs.iter().filter_map(|e| match e { PadEvent::Button { button, pressed, .. } => Some((*button, *pressed)), _ => None }).collect()
    }

    /// With Select + Start as the pause key, the first of the two reached the game at once, and a core frame
    /// between them could open the game's own menu. Now the first waits `CHORD_WINDOW` for its partner: the game sees
    /// neither when the chord comes, and every other button goes on at once.
    #[test]
    fn the_first_key_of_a_select_start_pause_never_reaches_the_game() {
        let key = "bt:00:00:5e:00:53:19";
        let mut layout = Layout::default();
        layout.pause = PauseKey::SelectStart;
        let t = Instant::now();
        for (first, second) in [(Button::Select, Button::Start), (Button::Start, Button::Select)] {
            let mut r = Remap::default();
            assert!(r.events_at(key, &layout, down(first), t).is_empty());
            assert_eq!(r.due(), Some(t + CHORD_WINDOW));
            let late = t + CHORD_WINDOW / 2;
            assert!(r.tick(late).is_empty(), "within the window nothing goes on");
            assert_eq!(said(&r.events_at(key, &layout, down(second), late)), [(Button::Mode, true)], "{first:?} then {second:?}");
            assert_eq!(r.due(), None);
            assert!(r.tick(t + 10 * CHORD_WINDOW).is_empty(), "the chord's first key is never sent afterwards");
            assert_eq!(said(&r.events_at(key, &layout, up(second), late)), [(Button::Mode, false)]);
            assert!(r.events_at(key, &layout, up(first), late).is_empty());
        }
    }

    #[test]
    fn select_held_alone_goes_on_when_the_window_is_over_and_other_buttons_never_wait() {
        let key = "bt:00:00:5e:00:53:20";
        let mut layout = Layout::default();
        layout.pause = PauseKey::SelectStart;
        let t = Instant::now();
        let mut r = Remap::default();
        // Held for a game's map: it goes on when the window is over, and is let go as it was.
        assert!(r.events_at(key, &layout, down(Button::Select), t).is_empty());
        assert_eq!(said(&r.tick(t + CHORD_WINDOW)), [(Button::Select, true)]);
        assert!(r.tick(t + 2 * CHORD_WINDOW).is_empty(), "once");
        assert_eq!(said(&r.events_at(key, &layout, up(Button::Select), t + 3 * CHORD_WINDOW)), [(Button::Select, false)]);
        // A, B and the D-pad go on at once, with or without a waiting Select: the waiting one first, in the order pressed.
        assert_eq!(said(&r.events_at(key, &layout, down(Button::South), t)), [(Button::South, true)], "no delay");
        assert!(r.events_at(key, &layout, down(Button::Start), t).is_empty());
        assert_eq!(said(&r.events_at(key, &layout, down(Button::Up), t)), [(Button::Start, true), (Button::Up, true)]);
        assert_eq!(r.due(), None);
        // A controller without the chord as its pause key: Select and Start never wait.
        let plain = Layout::default();
        let mut r = Remap::default();
        assert_eq!(said(&r.events_at(key, &plain, down(Button::Select), t)), [(Button::Select, true)]);
        assert_eq!(r.due(), None);
    }

    /// HOME and the chord both hold the pause key: letting go of one never closes what the other still holds.
    #[test]
    fn two_pause_sources_hold_mode_until_the_last_is_let_go() {
        let key = "bt:00:00:5e:00:53:21";
        let mut layout = Layout::default();
        layout.pause = PauseKey::SelectStart;
        let t = Instant::now();
        let mut r = Remap::default();
        assert_eq!(said(&r.events_at(key, &layout, down(Button::Mode), t)), [(Button::Mode, true)]);
        assert!(r.events_at(key, &layout, down(Button::Select), t).is_empty());
        assert!(said(&r.events_at(key, &layout, down(Button::Start), t)).is_empty(), "Mode is down already");
        assert!(said(&r.events_at(key, &layout, up(Button::Mode), t)).is_empty(), "the chord still holds it");
        assert_eq!(said(&r.events_at(key, &layout, up(Button::Start), t)), [(Button::Mode, false)]);
        assert!(r.events_at(key, &layout, up(Button::Select), t).is_empty());
        // The other way round, with a single-button pause key on another pad's layout.
        let mut l2 = Layout::default();
        l2.pause = PauseKey::L2;
        let mut r = Remap::default();
        assert_eq!(said(&r.events_at(key, &l2, down(Button::L2), t)), [(Button::Mode, true)]);
        assert!(said(&r.events_at(key, &l2, down(Button::Mode), t)).is_empty());
        assert!(said(&r.events_at(key, &l2, up(Button::L2), t)).is_empty());
        assert_eq!(said(&r.events_at(key, &l2, up(Button::Mode), t)), [(Button::Mode, false)]);
    }

    #[test]
    fn all_pause_keys_step_and_roundtrip_serde_including_l1_and_r1() {
        let dir = crate::testutil::TestDir::new("pause-key-roundtrip");
        assert!(PauseKey::ALL.contains(&PauseKey::L1));
        assert!(PauseKey::ALL.contains(&PauseKey::R1));

        // Forward and backward step walk every choice once and wrap cleanly.
        let mut cur = PauseKey::ALL[0];
        let mut forward = Vec::new();
        for _ in 0..PauseKey::ALL.len() {
            forward.push(cur);
            cur = cur.step(true);
        }
        assert_eq!(forward.as_slice(), PauseKey::ALL.as_slice());
        assert_eq!(cur, PauseKey::ALL[0]);

        for _ in 0..PauseKey::ALL.len() {
            let prev = cur.step(false);
            assert_eq!(prev.step(true), cur);
            cur = prev;
        }
        assert_eq!(cur, PauseKey::ALL[0]);

        assert_eq!(PauseKey::L1.label(), "L1");
        assert_eq!(PauseKey::R1.label(), "R1");
        assert_eq!(PauseKey::L1.single_button(), Some(Button::L1));
        assert_eq!(PauseKey::R1.single_button(), Some(Button::R1));
        assert_eq!(serde_json::to_string(&PauseKey::L1).unwrap(), "\"l1\"");
        assert_eq!(serde_json::to_string(&PauseKey::R1).unwrap(), "\"r1\"");

        // Every choice persists through controllers.json while the built-in pad always stays HOME.
        for pause in PauseKey::ALL {
            let key = format!("bt:nes-pad-{}", pause.label().to_ascii_lowercase());
            let mut layout = Layout::default();
            layout.pause = pause;
            save_layout(&dir, &key, layout).unwrap();
            let loaded = Profiles::load(&dir).layout(&key);
            assert_eq!(loaded.pause, pause, "roundtrip for {pause:?}");
            assert_eq!(loaded.effective_pause(&key), pause);
            assert_eq!(
                loaded.effective_pause(super::super::BUILTIN),
                PauseKey::Home,
                "built-in pad must always stay HOME even if pause={pause:?}"
            );
        }
    }

    #[test]
    fn external_l1_and_r1_open_pause_instead_of_reaching_the_game() {
        use crate::hotkeys::{home_tap_step, Action, Enabled, Hotkeys};
        use crate::libretro::joypad;
        use crate::pad::{Controller, PadState};
        use crate::players::Inputs;

        let key = "bt:00:00:5e:00:53:22";
        for (pause, trigger, other, trigger_bit, other_bit, combo_action) in [
            (PauseKey::L1, Button::L1, Button::R1, 1u16 << joypad::L, 1u16 << joypad::R, Action::Save),
            (PauseKey::R1, Button::R1, Button::L1, 1u16 << joypad::R, 1u16 << joypad::L, Action::Load),
        ] {
            let mut layout = Layout::default();
            layout.pause = pause;
            let mut remap = Remap::default();

            let inputs = Inputs::new(vec![], None);
            inputs.feed(
                PadEvent::Connected {
                    source: 7,
                    controller: Controller {
                        key: key.into(),
                        name: "NES Controller".into(),
                        gamepad: true,
                        node: String::new(),
                    },
                },
                |_| {},
            );
            inputs.arrange();

            let mut pad_state = PadState::new(vec![]);
            let sys_dir = crate::testutil::TestDir::new("pause-key-l1-r1-quick");
            let mut sys = crate::quick::Sys::for_test(
                std::sync::Arc::new(crate::system_ctl::MockHw::default()),
                sys_dir.to_path_buf(),
            );
            let shelf_ctx = crate::quick::Ctx { shelf: true, game: crate::quick::Game::None };
            let now = Instant::now();
            let ev = |b, p| PadEvent::Button { source: 7, button: b, pressed: p };

            let mut tap = false;
            let mut opened_pause = 0usize;
            for raw in [ev(trigger, true), ev(trigger, false)] {
                let mapped_list = remap.events_at(key, &layout, raw, now);
                assert!(
                    mapped_list.iter().all(|e| !matches!(e, PadEvent::Button { button, .. } if *button == trigger)),
                    "{pause:?}: {trigger:?} must never be emitted to the game"
                );
                for mapped in mapped_list {
                    inputs.feed(mapped.clone(), |_| {});
                    assert!(
                        !inputs.one_player_holds(trigger_bit),
                        "{pause:?}: game must never see {trigger:?} pressed"
                    );
                    for merged in pad_state.merge(mapped) {
                        let _ = sys.pad(&merged, &shelf_ctx, now);
                        if let PadEvent::Button { button, pressed, .. } = merged {
                            let (next_tap, open) = home_tap_step(tap, button, pressed);
                            tap = next_tap;
                            opened_pause += open as usize;
                        }
                    }
                }
            }
            assert_eq!(opened_pause, 1, "{pause:?} tap must open pause menu once");
            assert!(sys.quick_open(), "{pause:?} tap must open Quick settings on Home");

            // The non-pause shoulder button still reaches the game normally.
            for mapped in remap.events_at(key, &layout, ev(other, true), now) {
                inputs.feed(mapped, |_| {});
            }
            assert!(inputs.one_player_holds(other_bit), "{other:?} must still reach the game");
            for mapped in remap.events_at(key, &layout, ev(other, false), now) {
                inputs.feed(mapped, |_| {});
            }
            assert!(!inputs.one_player_holds(other_bit));

            // Holding the configured shoulder pause key + tapping the other shoulder triggers its HOME shortcut.
            let mut hk = Hotkeys::new(Enabled::default());
            let mut tap = false;
            let mut opened = 0usize;
            for raw in [ev(trigger, true), ev(other, true), ev(other, false), ev(trigger, false)] {
                for mapped in remap.events_at(key, &layout, raw, now) {
                    hk.feed(&mapped);
                    if let PadEvent::Button { button, pressed, .. } = mapped {
                        let (t, open) = home_tap_step(tap, button, pressed);
                        tap = t;
                        opened += open as usize;
                    }
                }
            }
            assert_eq!(hk.take(), [combo_action]);
            assert_eq!(opened, 0, "shortcut chord must not also open pause menu");

            // Changing layout.pause while trigger is held still releases Mode cleanly on release.
            let mut changed = layout;
            assert_eq!(said(&remap.events_at(key, &changed, ev(trigger, true), now)), [(Button::Mode, true)]);
            changed.pause = PauseKey::Home;
            assert_eq!(said(&remap.events_at(key, &changed, ev(trigger, false), now)), [(Button::Mode, false)]);

            // Built-in pad ignores PauseKey::L1 / PauseKey::R1 and always forwards the button unchanged.
            let mut builtin_remap = Remap::default();
            assert_eq!(
                said(&builtin_remap.events_at(super::super::BUILTIN, &layout, ev(trigger, true), now)),
                [(trigger, true)]
            );
            assert_eq!(
                said(&builtin_remap.events_at(super::super::BUILTIN, &layout, ev(trigger, false), now)),
                [(trigger, false)]
            );
        }
    }
}
