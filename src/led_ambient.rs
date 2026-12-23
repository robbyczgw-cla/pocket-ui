//! Platform-independent ambient LED and Desk charge candlelight state machine.
//!
//! Enforces a strict priority pyramid so temporary overlays and safety switches always win without
//! mutating the player's saved `leds.json` choice:
//! 1. TrimUI Brick FN switch blackout (`LED_OVERRIDE_OFF`) — immediate dark, wins over everything.
//! 2. `Mode::Off` — always dark (never lights up for ambient or Desk charge).
//! 3. Screen dark / sleep — pauses ambient and candlelight output.
//! 4. Desk charge mode — warm slow candlelight (`Effect::Breath` on Brick, 4 s step on Linux) or Off.
//! 5. Running game (`Hue::Game`) — holds the running game's cover/console colour.
//! 6. Shelf / Cabinet / Details (`Hue::Game`) — debounced (250 ms) cover/console ambient glow with
//!    perceptual RGB delta suppression (`MIN_DELTA = 18`) and zero UI-thread disk I/O.
//! 7. Base saved mode — fixed colour, Battery, or Custom.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::leds::{self, Config, DeskLight, Hue, Mode};

/// Minimum quiet time on a shelf item before decoding a cover or writing an ambient LED colour.
pub const AMBIENT_DEBOUNCE: Duration = Duration::from_millis(250);

/// Minimum Manhattan RGB distance `|dr| + |dg| + |db|` required before emitting a new ambient write.
pub const MIN_DELTA: u16 = 18;

/// Step period for software Desk charge candlelight on Linux handhelds without hardware breath (0.25 Hz).
pub const CANDLE_STEP_INTERVAL: Duration = Duration::from_secs(4);

/// Hardware breath period (ms) for TrimUI Brick / Brick Pro Desk charge candlelight (0% CPU).
pub const CANDLE_BRICK_DURATION_MS: u32 = 2800;

/// Dimmed bedside brightness percent for TrimUI Brick / Brick Pro Desk charge candlelight (max_scale <= 30).
pub const CANDLE_BRICK_PERCENT: u8 = 25;

/// Warm amber candlelight colour for TrimUI Brick / Brick Pro hardware `Effect::Breath`.
pub const CANDLE_BRICK_RGB: (u8, u8, u8) = (255, 118, 26);

/// Ultra-low-overhead 4-step warm amber candlelight sequence `(raw_brightness, (r, g, b))` for
/// H700, SM8250, and RK3576 stick rings (16-23% brightness).
pub const CANDLE_STEPS: [(u8, (u8, u8, u8)); 4] = [
    (45, (255, 110, 22)),
    (58, (255, 128, 30)),
    (50, (255, 116, 24)),
    (40, (240, 96, 18)),
];

/// Maximum number of cover dominant colours held in the bounded ambient LRU cache.
pub const COLOR_CACHE_CAPACITY: usize = 256;

/// Maximum bounded decode dimension for ambient cover colour extraction on cache misses.
pub const COVER_DECODE_MAX_PX: i32 = 128;

/// Returns the `(raw_brightness, (r, g, b))` pair for a Desk charge candlelight step.
pub fn candle_step(step: usize) -> (u8, (u8, u8, u8)) {
    CANDLE_STEPS[step % CANDLE_STEPS.len()]
}

/// Manhattan distance between two RGB triples.
pub fn rgb_delta(a: (u8, u8, u8), b: (u8, u8, u8)) -> u16 {
    a.0.abs_diff(b.0) as u16 + a.1.abs_diff(b.1) as u16 + a.2.abs_diff(b.2) as u16
}

/// Extracts a cover's dominant RGB colour (`0xRRGGBB`) using bounded `128x128` decoding so full-size
/// box art is never loaded for LED lighting. Runs only on a background thread on cache misses.
pub fn extract_cover_color_bounded(path: &Path, medium: Option<crate::media::Game>) -> Option<u32> {
    let img = crate::image::load_image_bounded(path, COVER_DECODE_MAX_PX, COVER_DECODE_MAX_PX)?;
    match medium {
        Some(g) => crate::media::cover_colors_trimmed(&img, g).map(|(main, _)| main),
        None => crate::media::cover_colors(&img.px).map(|(main, _)| main),
    }
}

/// Result of a zero-disk-I/O cache lookup for a cover's dominant colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheLookup {
    /// Found in RAM (`Some(rgb)` = dominant colour, `None` = known missing/unreadable cover).
    Hit(Option<u32>),
    /// Not in either `Cabinet::colors` or `CoverColorCache`: caller may schedule a bounded background decode.
    Miss,
}

/// Bounded 256-entry LRU cache of cover dominant colours keyed by path and revision token.
#[derive(Default, Debug)]
pub struct CoverColorCache {
    entries: HashMap<PathBuf, (u64, Option<u32>, u64)>,
    clock: u64,
}

impl CoverColorCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up `path` in RAM without touching the filesystem. Returns `None` on miss or revision mismatch.
    pub fn get(&mut self, path: &Path, rev: u64) -> Option<Option<u32>> {
        let entry = self.entries.get_mut(path)?;
        if entry.0 != rev {
            return None;
        }
        self.clock = self.clock.wrapping_add(1);
        entry.2 = self.clock;
        Some(entry.1)
    }

    /// Inserts or updates a decoded result, evicting the least-recently-used entry if at capacity.
    pub fn insert(&mut self, path: PathBuf, rev: u64, color: Option<u32>) {
        if !self.entries.contains_key(&path) && self.entries.len() >= COLOR_CACHE_CAPACITY {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, used))| *used)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.entries.insert(path, (rev, color, self.clock));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Resolves a cover colour from RAM caches only: `Cabinet::colors` first, then `CoverColorCache`.
/// Performs zero disk I/O in the hot path.
pub fn resolve_cached_cover_color(
    cabinet_color: Option<u32>,
    cache: &mut CoverColorCache,
    path: &Path,
    rev: u64,
) -> CacheLookup {
    if let Some(rgb) = cabinet_color {
        return CacheLookup::Hit(Some(rgb));
    }
    match cache.get(path, rev) {
        Some(val) => CacheLookup::Hit(val),
        None => CacheLookup::Miss,
    }
}

/// What the shelf, cabinet, or card currently focuses on for ambient lighting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    /// A game with its system key, console fallback stripe colour, and optional cover file path.
    Game {
        system: String,
        stripe_rgb: (u8, u8, u8),
        cover_path: Option<PathBuf>,
    },
    /// A console or system card without a specific game cover.
    Console {
        system: String,
        stripe_rgb: (u8, u8, u8),
    },
    /// A neutral utility card (Search, Curator, Favourites, etc.): warm amber glow.
    Neutral,
}

/// Live inputs evaluated by [`AmbientState::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmbientInputs {
    pub cfg: Config,
    /// TrimUI Brick FN switch `LEDs off` overlay (`LED_OVERRIDE_OFF`). Highest priority.
    pub fn_leds_off: bool,
    /// Device screen is dark / asleep (`sleep::State != Awake`).
    pub screen_dark: bool,
    /// Desk charge mode is currently open on screen.
    pub desk_charge_active: bool,
    /// A game is currently running.
    pub game_running: bool,
    /// A navigation button is held down (suppresses shelf debounce and cover decoding).
    pub scrolling: bool,
    /// True on TrimUI Brick / Brick Pro (uses native kernel `Effect::Breath`, zero polling).
    pub native_breath: bool,
}

/// Hardware action produced by [`AmbientState::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to write right now.
    Idle,
    /// Force LEDs completely dark immediately.
    Off,
    /// Set an ambient colour on the LEDs (ephemeral, never persisted to `system.cfg`).
    SetRgb {
        rgb: (u8, u8, u8),
        custom: bool,
        glide: bool,
    },
    /// Enter or advance Desk charge warm candlelight.
    Candlelight {
        step: usize,
        native_breath: bool,
    },
    /// Restore the player's saved non-ambient LED mode (fixed colour, Battery, Custom, or Off).
    RestoreSaved,
}

/// Outcome of one [`AmbientState::tick`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickOut {
    pub decision: Decision,
    /// Next instant the event loop should wake for debounce or candlelight stepping.
    pub wake_at: Option<Instant>,
    /// True when the debounced shelf game focus needs a background bounded cover decode.
    pub needs_cover_decode: bool,
}

impl TickOut {
    const IDLE: Self = Self {
        decision: Decision::Idle,
        wake_at: None,
        needs_cover_decode: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveOutput {
    /// Base saved setting is on the hardware.
    Saved,
    /// Forced dark via FN switch blackout.
    FnBlackout,
    /// Forced dark via `Mode::Off`.
    ModeOff,
    /// Paused while screen is dark / asleep.
    SleepDark,
    /// Desk charge candlelight is active (`step` = last emitted step index).
    DeskCandle { step: usize, next_at: Option<Instant> },
    /// Desk charge explicitly turned LEDs off (`DeskLight::Off`).
    DeskOff,
    /// Ephemeral ambient RGB is currently displayed.
    Ambient { rgb: (u8, u8, u8), level: usize, custom: bool },
}

/// Central, pure state machine for shelf ambient lighting and Desk charge candlelight.
#[derive(Debug)]
pub struct AmbientState {
    focus: Option<FocusTarget>,
    focus_changed_at: Option<Instant>,
    focus_settled: bool,
    output: ActiveOutput,
}

impl Default for AmbientState {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbientState {
    pub fn new() -> Self {
        Self {
            focus: None,
            focus_changed_at: None,
            focus_settled: false,
            output: ActiveOutput::Saved,
        }
    }

    /// Updates the current shelf focus. Does nothing if `target` matches the current focus.
    pub fn set_focus(&mut self, target: Option<FocusTarget>, now: Instant) {
        if self.focus == target {
            return;
        }
        self.focus = target;
        self.focus_changed_at = Some(now);
        self.focus_settled = false;
    }

    /// Forces the next awake shelf tick to re-evaluate and re-apply the current focus colour
    /// (for example after a game ends, a cover finishes decoding, or settings change).
    pub fn force_refresh(&mut self) {
        self.focus_settled = false;
        if matches!(self.output, ActiveOutput::Ambient { .. }) {
            self.output = ActiveOutput::Saved;
        }
    }

    /// Returns the currently focused game's cover path when focus is a `FocusTarget::Game`.
    pub fn focused_cover_path(&self) -> Option<&Path> {
        match self.focus.as_ref() {
            Some(FocusTarget::Game { cover_path, .. }) => cover_path.as_deref(),
            _ => None,
        }
    }

    /// Computes the ambient RGB for the current focus given an optional resolved cover lookup.
    /// Returns `None` if a game cover needs an async bounded decode first.
    fn resolve_focus_rgb(&self, cover_lookup: Option<CacheLookup>) -> Option<(u8, u8, u8)> {
        match self.focus.as_ref()? {
            FocusTarget::Game {
                stripe_rgb,
                cover_path,
                ..
            } => {
                if cover_path.is_none() {
                    return Some(leds::calm_ambient(*stripe_rgb, None));
                }
                match cover_lookup? {
                    CacheLookup::Hit(Some(rgb)) => {
                        Some(leds::calm_ambient(leds::unpack(rgb), Some(*stripe_rgb)))
                    }
                    CacheLookup::Hit(None) => Some(leds::calm_ambient(*stripe_rgb, None)),
                    CacheLookup::Miss => None,
                }
            }
            FocusTarget::Console { stripe_rgb, .. } => Some(leds::calm_ambient(*stripe_rgb, None)),
            FocusTarget::Neutral => Some(leds::calm_ambient(Hue::Warm.rgb(), None)),
        }
    }

    /// Evaluates one tick against the strict priority pyramid:
    /// 1. `fn_leds_off` -> `Decision::Off` immediately.
    /// 2. `cfg.mode == Mode::Off` -> strictly dark.
    /// 3. `screen_dark` -> pause ambient & candlelight.
    /// 4. `desk_charge_active` -> `DeskLight::{Candlelight, Off, Keep}`.
    /// 5. `game_running` -> hold in-game colour, do not run shelf debounce.
    /// 6. Shelf ambient (`Hue::Game` with `Colour`/`Custom`) -> 250 ms debounce + delta guard.
    /// 7. Base saved mode -> restore saved if leaving an ephemeral state.
    pub fn tick(
        &mut self,
        now: Instant,
        inputs: AmbientInputs,
        cover_lookup: Option<CacheLookup>,
    ) -> TickOut {
        // Priority 1: FN switch blackout (`LED_OVERRIDE_OFF`) ALWAYS wins immediately.
        if inputs.fn_leds_off {
            self.focus_settled = false;
            if self.output != ActiveOutput::FnBlackout {
                self.output = ActiveOutput::FnBlackout;
                return TickOut {
                    decision: Decision::Off,
                    wake_at: None,
                    needs_cover_decode: false,
                };
            }
            return TickOut::IDLE;
        }

        // Priority 2: `Mode::Off` stays strictly dark under all circumstances (including Desk charge).
        if inputs.cfg.mode == Mode::Off {
            self.focus_settled = false;
            let was_active = !matches!(self.output, ActiveOutput::Saved | ActiveOutput::ModeOff);
            self.output = ActiveOutput::ModeOff;
            return TickOut {
                decision: if was_active { Decision::Off } else { Decision::Idle },
                wake_at: None,
                needs_cover_decode: false,
            };
        }

        // Priority 3: Sleep / dark screen pauses ambient and Desk charge candlelight.
        if inputs.screen_dark {
            self.focus_settled = false;
            self.output = ActiveOutput::SleepDark;
            return TickOut::IDLE;
        }

        // Priority 4: Desk charge mode (when `mode != Mode::Off`).
        if inputs.desk_charge_active {
            self.focus_settled = false;
            match inputs.cfg.desk_light {
                DeskLight::Candlelight => {
                    if inputs.native_breath {
                        // TrimUI Brick / Brick Pro: single hardware `Effect::Breath` transaction, 0% CPU.
                        if !matches!(self.output, ActiveOutput::DeskCandle { .. }) {
                            self.output = ActiveOutput::DeskCandle {
                                step: 0,
                                next_at: None,
                            };
                            return TickOut {
                                decision: Decision::Candlelight {
                                    step: 0,
                                    native_breath: true,
                                },
                                wake_at: None,
                                needs_cover_decode: false,
                            };
                        }
                        return TickOut::IDLE;
                    }
                    // H700 / SM8250 / RK3576: gentle 4-second step, no fork storms.
                    match self.output {
                        ActiveOutput::DeskCandle {
                            step,
                            next_at: Some(due),
                        } => {
                            if now < due {
                                return TickOut {
                                    decision: Decision::Idle,
                                    wake_at: Some(due),
                                    needs_cover_decode: false,
                                };
                            }
                            let next_step = (step + 1) % CANDLE_STEPS.len();
                            let next_due = now + CANDLE_STEP_INTERVAL;
                            self.output = ActiveOutput::DeskCandle {
                                step: next_step,
                                next_at: Some(next_due),
                            };
                            return TickOut {
                                decision: Decision::Candlelight {
                                    step: next_step,
                                    native_breath: false,
                                },
                                wake_at: Some(next_due),
                                needs_cover_decode: false,
                            };
                        }
                        _ => {
                            let next_due = now + CANDLE_STEP_INTERVAL;
                            self.output = ActiveOutput::DeskCandle {
                                step: 0,
                                next_at: Some(next_due),
                            };
                            return TickOut {
                                decision: Decision::Candlelight {
                                    step: 0,
                                    native_breath: false,
                                },
                                wake_at: Some(next_due),
                                needs_cover_decode: false,
                            };
                        }
                    }
                }
                DeskLight::Off => {
                    if self.output != ActiveOutput::DeskOff {
                        self.output = ActiveOutput::DeskOff;
                        return TickOut {
                            decision: Decision::Off,
                            wake_at: None,
                            needs_cover_decode: false,
                        };
                    }
                    return TickOut::IDLE;
                }
                DeskLight::Keep => {
                    // Leaving blackout/candlelight while desk_light was switched to Keep restores saved.
                    if matches!(
                        self.output,
                        ActiveOutput::FnBlackout
                            | ActiveOutput::DeskCandle { .. }
                            | ActiveOutput::DeskOff
                            | ActiveOutput::ModeOff
                            | ActiveOutput::SleepDark
                    ) {
                        self.output = ActiveOutput::Saved;
                        return TickOut {
                            decision: Decision::RestoreSaved,
                            wake_at: None,
                            needs_cover_decode: false,
                        };
                    }
                    return TickOut::IDLE;
                }
            }
        }

        // Priority 5: Running game holds its own cover/console colour (`leds_game_started`).
        if inputs.game_running {
            self.focus_settled = false;
            if matches!(
                self.output,
                ActiveOutput::FnBlackout
                    | ActiveOutput::DeskCandle { .. }
                    | ActiveOutput::DeskOff
                    | ActiveOutput::ModeOff
                    | ActiveOutput::SleepDark
            ) {
                self.output = ActiveOutput::Saved;
                return TickOut {
                    decision: Decision::RestoreSaved,
                    wake_at: None,
                    needs_cover_decode: false,
                };
            }
            return TickOut::IDLE;
        }

        // Priority 6: Live shelf ambient colour when `Hue::Game` is active in Colour or Custom mode.
        let ambient_enabled = matches!(inputs.cfg.mode, Mode::Colour | Mode::Custom)
            && inputs.cfg.hue == Hue::Game;

        if !ambient_enabled {
            let needs_restore = !matches!(self.output, ActiveOutput::Saved);
            self.output = ActiveOutput::Saved;
            return TickOut {
                decision: if needs_restore {
                    Decision::RestoreSaved
                } else {
                    Decision::Idle
                },
                wake_at: None,
                needs_cover_decode: false,
            };
        }

        // Returning from FN blackout, Desk charge, Sleep, or Mode::Off: immediately re-apply shelf ambient.
        let returning_from_overlay = matches!(
            self.output,
            ActiveOutput::FnBlackout
                | ActiveOutput::DeskCandle { .. }
                | ActiveOutput::DeskOff
                | ActiveOutput::ModeOff
                | ActiveOutput::SleepDark
        );

        // While scrolling (D-pad held), defer debounce & cover decoding completely (zero frame drops).
        if inputs.scrolling {
            self.focus_changed_at = Some(now);
            self.focus_settled = false;
            return TickOut::IDLE;
        }

        // Wait for 250 ms quiet debounce on focus changes (skipped when restoring from Desk charge / FN switch).
        if !returning_from_overlay {
            if let Some(changed) = self.focus_changed_at {
                let due = changed + AMBIENT_DEBOUNCE;
                if now < due {
                    return TickOut {
                        decision: Decision::Idle,
                        wake_at: Some(due),
                        needs_cover_decode: false,
                    };
                }
            }
        }

        if self.focus_settled && !returning_from_overlay {
            // Check whether brightness or custom mode changed while focus stayed the same.
            if let ActiveOutput::Ambient { rgb, level, custom } = self.output {
                let want_custom = inputs.cfg.mode == Mode::Custom;
                if level != inputs.cfg.level || custom != want_custom {
                    self.output = ActiveOutput::Ambient {
                        rgb,
                        level: inputs.cfg.level,
                        custom: want_custom,
                    };
                    return TickOut {
                        decision: Decision::SetRgb {
                            rgb,
                            custom: want_custom,
                            glide: false,
                        },
                        wake_at: None,
                        needs_cover_decode: false,
                    };
                }
            }
            return TickOut::IDLE;
        }

        let Some(target_rgb) = self.resolve_focus_rgb(cover_lookup) else {
            // A game cover was not in Cabinet::colors or CoverColorCache: ask caller for 128x128 background decode.
            let needs_decode = matches!(
                self.focus.as_ref(),
                Some(FocusTarget::Game {
                    cover_path: Some(_),
                    ..
                })
            ) && matches!(cover_lookup, Some(CacheLookup::Miss));
            return TickOut {
                decision: Decision::Idle,
                wake_at: None,
                needs_cover_decode: needs_decode,
            };
        };

        self.focus_settled = true;
        let custom = inputs.cfg.mode == Mode::Custom;
        let level = inputs.cfg.level;

        // Perceptual delta suppression: skip redundant writes when the new colour is nearly identical.
        if !returning_from_overlay {
            if let ActiveOutput::Ambient {
                rgb: prev_rgb,
                level: prev_level,
                custom: prev_custom,
            } = self.output
            {
                if prev_level == level
                    && prev_custom == custom
                    && rgb_delta(prev_rgb, target_rgb) < MIN_DELTA
                {
                    return TickOut::IDLE;
                }
            }
        }

        let glide = !returning_from_overlay && matches!(self.output, ActiveOutput::Ambient { .. });
        self.output = ActiveOutput::Ambient {
            rgb: target_rgb,
            level,
            custom,
        };
        TickOut {
            decision: Decision::SetRgb {
                rgb: target_rgb,
                custom,
                glide,
            },
            wake_at: None,
            needs_cover_decode: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ambient_cfg() -> Config {
        Config {
            mode: Mode::Colour,
            hue: Hue::Game,
            level: 2,
            desk_light: DeskLight::Candlelight,
            ..Config::default()
        }
    }

    fn base_inputs(cfg: Config) -> AmbientInputs {
        AmbientInputs {
            cfg,
            fn_leds_off: false,
            screen_dark: false,
            desk_charge_active: false,
            game_running: false,
            scrolling: false,
            native_breath: false,
        }
    }

    #[test]
    fn debounce_and_delta_guard_prevent_redundant_writes_while_scrolling() {
        let mut st = AmbientState::new();
        let t0 = Instant::now();
        let inputs = base_inputs(ambient_cfg());

        // 50 rapid selection changes within 100 ms produce ZERO LED writes and ZERO decode requests.
        for i in 0..50u64 {
            let now = t0 + Duration::from_millis(i * 2);
            st.set_focus(
                Some(FocusTarget::Console {
                    system: format!("sys-{i}"),
                    stripe_rgb: ((i * 5) as u8, 120, 220),
                }),
                now,
            );
            let out = st.tick(now, inputs, None);
            assert_eq!(out.decision, Decision::Idle, "step {i} must not write during rapid scroll");
            assert!(!out.needs_cover_decode, "step {i} must not trigger decode during rapid scroll");
        }

        // Still quiet at 249 ms after the last change: zero writes.
        let last_change = t0 + Duration::from_millis(49 * 2);
        let before_due = last_change + AMBIENT_DEBOUNCE - Duration::from_millis(1);
        let out = st.tick(before_due, inputs, None);
        assert_eq!(out.decision, Decision::Idle);
        assert_eq!(out.wake_at, Some(last_change + AMBIENT_DEBOUNCE));

        // Exactly at 250 ms quiet: emits 1 write for the final focused item.
        let at_due = last_change + AMBIENT_DEBOUNCE;
        let out = st.tick(at_due, inputs, None);
        let first_rgb = match out.decision {
            Decision::SetRgb { rgb, .. } => rgb,
            other => panic!("expected SetRgb after 250 ms debounce, got {other:?}"),
        };

        // Selecting a nearly identical colour (delta < MIN_DELTA) after another 250 ms produces 0 writes.
        let near_t = at_due + Duration::from_millis(10);
        let near_rgb = (
            first_rgb.0.saturating_sub(2),
            first_rgb.1.saturating_add(2),
            first_rgb.2.saturating_sub(1),
        );
        st.set_focus(
            Some(FocusTarget::Console {
                system: "near".into(),
                stripe_rgb: near_rgb,
            }),
            near_t,
        );
        let after_near = near_t + AMBIENT_DEBOUNCE;
        let out = st.tick(after_near, inputs, None);
        assert_eq!(
            out.decision,
            Decision::Idle,
            "near-identical colour (delta < {MIN_DELTA}) must not emit a redundant hardware write"
        );

        // Selecting a distinct colour after 250 ms emits SetRgb with glide=true.
        let far_t = after_near + Duration::from_millis(10);
        st.set_focus(
            Some(FocusTarget::Console {
                system: "far".into(),
                stripe_rgb: (20, 230, 50),
            }),
            far_t,
        );
        let out = st.tick(far_t + AMBIENT_DEBOUNCE, inputs, None);
        assert!(matches!(out.decision, Decision::SetRgb { glide: true, .. }));
    }

    #[test]
    fn fast_scroll_held_never_schedules_ambient_decode_or_led_job() {
        let mut st = AmbientState::new();
        let t0 = Instant::now();
        let mut inputs = base_inputs(ambient_cfg());
        inputs.scrolling = true;

        st.set_focus(
            Some(FocusTarget::Game {
                system: "snes".into(),
                stripe_rgb: (120, 90, 210),
                cover_path: Some(PathBuf::from("/fake/cover.png")),
            }),
            t0,
        );

        // Even 2 seconds later while the D-pad is still held, zero decodes and zero LED writes happen.
        let t_late = t0 + Duration::from_secs(2);
        let out = st.tick(t_late, inputs, Some(CacheLookup::Miss));
        assert_eq!(out.decision, Decision::Idle);
        assert!(!out.needs_cover_decode);

        // Releasing the D-pad restarts the 250 ms quiet window cleanly.
        inputs.scrolling = false;
        let out_before = st.tick(t_late + Duration::from_millis(100), inputs, Some(CacheLookup::Miss));
        assert_eq!(out_before.decision, Decision::Idle);
        assert!(!out_before.needs_cover_decode);

        let out_after = st.tick(t_late + AMBIENT_DEBOUNCE, inputs, Some(CacheLookup::Miss));
        assert_eq!(out_after.decision, Decision::Idle);
        assert!(out_after.needs_cover_decode, "decode requested only after release + 250 ms quiet");
    }

    #[test]
    fn mode_off_and_fn_switch_always_win_over_ambient_and_candlelight_immediately() {
        let t0 = Instant::now();

        // 1. Mode::Off stays strictly dark in shelf ambient AND Desk charge mode.
        let mut st = AmbientState::new();
        let mut off_inputs = base_inputs(Config {
            mode: Mode::Off,
            hue: Hue::Game,
            desk_light: DeskLight::Candlelight,
            ..Config::default()
        });
        st.set_focus(
            Some(FocusTarget::Console {
                system: "gba".into(),
                stripe_rgb: (80, 60, 220),
            }),
            t0,
        );
        assert_eq!(st.tick(t0 + Duration::from_secs(5), off_inputs, None).decision, Decision::Idle);
        off_inputs.desk_charge_active = true;
        assert_eq!(
            st.tick(t0 + Duration::from_secs(6), off_inputs, None).decision,
            Decision::Idle,
            "Mode::Off must never light up for Desk charge candlelight"
        );

        // 2. Active ambient -> FN switch on -> immediate Off; Desk charge while FN on -> STILL dark!
        let mut st2 = AmbientState::new();
        let mut live = base_inputs(ambient_cfg());
        live.native_breath = true;
        st2.set_focus(
            Some(FocusTarget::Console {
                system: "snes".into(),
                stripe_rgb: (140, 80, 240),
            }),
            t0,
        );
        assert!(matches!(
            st2.tick(t0 + AMBIENT_DEBOUNCE, live, None).decision,
            Decision::SetRgb { .. }
        ));

        // Enter Desk charge -> native Brick candlelight.
        live.desk_charge_active = true;
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(
            st2.tick(t1, live, None).decision,
            Decision::Candlelight {
                step: 0,
                native_breath: true
            }
        );

        // Flip FN switch to LEDs off -> IMMEDIATE blackout!
        live.fn_leds_off = true;
        let t2 = t1 + Duration::from_millis(5);
        assert_eq!(
            st2.tick(t2, live, None).decision,
            Decision::Off,
            "FN switch LEDs off must beat active Desk charge candlelight immediately"
        );
        // Repeated ticks while FN switch stays down remain dark with no duplicate writes.
        assert_eq!(st2.tick(t2 + Duration::from_secs(10), live, None).decision, Decision::Idle);

        // Release FN switch while still in Desk charge -> candlelight resumes cleanly.
        live.fn_leds_off = false;
        let t3 = t2 + Duration::from_secs(11);
        assert_eq!(
            st2.tick(t3, live, None).decision,
            Decision::Candlelight {
                step: 0,
                native_breath: true
            }
        );

        // Wake from Desk charge -> shelf ambient restores immediately.
        live.desk_charge_active = false;
        let t4 = t3 + Duration::from_millis(50);
        assert!(
            matches!(st2.tick(t4, live, None).decision, Decision::SetRgb { .. }),
            "waking from Desk charge must restore shelf ambient immediately"
        );
    }

    #[test]
    fn desk_charge_candlelight_uses_native_breath_on_brick_and_4s_steps_on_linux() {
        let t0 = Instant::now();

        // Brick: native hardware Effect::Breath emits once with wake_at = None (0% CPU polling).
        let mut brick = AmbientState::new();
        let mut b_in = base_inputs(ambient_cfg());
        b_in.native_breath = true;
        b_in.desk_charge_active = true;
        let out = brick.tick(t0, b_in, None);
        assert_eq!(
            out.decision,
            Decision::Candlelight {
                step: 0,
                native_breath: true
            }
        );
        assert_eq!(out.wake_at, None, "Brick native breath requires zero polling wakeups");
        assert_eq!(brick.tick(t0 + Duration::from_secs(30), b_in, None), TickOut::IDLE);

        // H700 / Linux: 4-second step cycle.
        let mut h700 = AmbientState::new();
        let mut h_in = base_inputs(ambient_cfg());
        h_in.native_breath = false;
        h_in.desk_charge_active = true;
        let out0 = h700.tick(t0, h_in, None);
        assert_eq!(
            out0.decision,
            Decision::Candlelight {
                step: 0,
                native_breath: false
            }
        );
        assert_eq!(out0.wake_at, Some(t0 + CANDLE_STEP_INTERVAL));
        // Before 4 s: Idle.
        let mid = h700.tick(t0 + Duration::from_secs(2), h_in, None);
        assert_eq!(mid.decision, Decision::Idle);
        assert_eq!(mid.wake_at, Some(t0 + CANDLE_STEP_INTERVAL));
        // At 4 s: step 1.
        let out1 = h700.tick(t0 + CANDLE_STEP_INTERVAL, h_in, None);
        assert_eq!(
            out1.decision,
            Decision::Candlelight {
                step: 1,
                native_breath: false
            }
        );
        assert_eq!(out1.wake_at, Some(t0 + CANDLE_STEP_INTERVAL * 2));
    }

    #[test]
    fn cabinet_color_cache_feeds_ambient_without_redecoding_cover() {
        let mut cache = CoverColorCache::new();
        let fake_missing_path = Path::new("/nonexistent/never-read-from-disk.png");

        // When Cabinet::colors already holds the dominant colour, resolve_cached_cover_color hits in RAM
        // with zero filesystem reads and does not even need CoverColorCache.
        let hit = resolve_cached_cover_color(Some(0x22cc88), &mut cache, fake_missing_path, 1);
        assert_eq!(hit, CacheLookup::Hit(Some(0x22cc88)));
        assert!(cache.is_empty());

        // When Cabinet::colors doesn't have it (e.g. List/Easy view), CoverColorCache serves hits
        // and enforces the 256-entry LRU capacity bound.
        assert_eq!(
            resolve_cached_cover_color(None, &mut cache, fake_missing_path, 1),
            CacheLookup::Miss
        );
        cache.insert(fake_missing_path.to_path_buf(), 1, Some(0xee5522));
        assert_eq!(
            resolve_cached_cover_color(None, &mut cache, fake_missing_path, 1),
            CacheLookup::Hit(Some(0xee5522))
        );
        // Revision bump invalidates cleanly.
        assert_eq!(
            resolve_cached_cover_color(None, &mut cache, fake_missing_path, 2),
            CacheLookup::Miss
        );
        // Capacity stays bounded at COLOR_CACHE_CAPACITY.
        for i in 0..(COLOR_CACHE_CAPACITY + 32) {
            cache.insert(PathBuf::from(format!("/cover/{i}.png")), 1, Some(i as u32));
        }
        assert_eq!(cache.len(), COLOR_CACHE_CAPACITY);
    }

    #[test]
    fn desk_light_off_blacks_out_on_desk_charge_and_restores_saved_colour_on_wake() {
        let t0 = Instant::now();
        let mut st = AmbientState::new();
        let mut inputs = base_inputs(Config {
            mode: Mode::Colour,
            hue: Hue::Blue,
            level: 2,
            desk_light: DeskLight::Off,
            ..Config::default()
        });
        assert_eq!(st.tick(t0, inputs, None).decision, Decision::Idle);

        inputs.desk_charge_active = true;
        assert_eq!(st.tick(t0 + Duration::from_secs(1), inputs, None).decision, Decision::Off);
        assert_eq!(st.tick(t0 + Duration::from_secs(2), inputs, None).decision, Decision::Idle);

        inputs.desk_charge_active = false;
        assert_eq!(
            st.tick(t0 + Duration::from_secs(3), inputs, None).decision,
            Decision::RestoreSaved
        );
    }
}
