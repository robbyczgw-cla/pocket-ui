//! Auto-Dock mode (Handheld <-> TV): non-destructive TV profile overlay, display detection across
//! Linux (Sway / KWin-ready) and Android, and crash-safe rollback back to the handheld profile.
//!
//! Design invariant: docking NEVER mutates handheld fields in `settings.json`. While docked,
//! `DockSession` overlays TV preferences (`DockConfig`) onto the active runtime state and keeps
//! the untouched `HandheldSnapshot` in memory. If the device crashes or HDMI is unplugged while
//! powered off, the next boot starts cleanly in the original handheld profile.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::display_out::Tv;
use crate::second_display::{Pair, Place};
use crate::settings::{Frames, TextSize, Theme};

/// Default auto-sleep timeout while docked (15 minutes) so couch sessions do not dim prematurely.
pub const DEFAULT_DOCK_SLEEP_SECS: u32 = 15 * 60;

/// Supported overscan safe-area margin steps (in percent per edge).
pub const SAFE_MARGINS: [u8; 3] = [0, 3, 5];

/// Where audio goes while docked on Linux handhelds.
/// Wired headphones and Bluetooth audio ALWAYS keep priority over HDMI regardless of this choice.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockAudio {
    /// Route to TV HDMI/DisplayPort when available (headphones and Bluetooth still win).
    #[default]
    Auto,
    /// Keep sound on the handheld speakers or headphones even when plugged into a TV.
    DeviceOnly,
}

impl DockAudio {
    pub fn label(self) -> &'static str {
        match self {
            DockAudio::Auto => "Auto (TV)",
            DockAudio::DeviceOnly => "Keep on handheld",
        }
    }

    pub fn toggled(self) -> DockAudio {
        match self {
            DockAudio::Auto => DockAudio::DeviceOnly,
            DockAudio::DeviceOnly => DockAudio::Auto,
        }
    }

    pub fn is_auto(self) -> bool {
        self == DockAudio::Auto
    }
}

fn default_true() -> bool {
    true
}

fn default_tv_theme() -> Option<Theme> {
    Some(Theme::Cabinet)
}

fn lenient_bool_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_bool().unwrap_or(true))
}

fn lenient_safe_margin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    let n = v.as_u64().unwrap_or(0).min(10) as u8;
    Ok(normalize_safe_margin(n))
}

fn lenient_tv_theme<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Theme>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    if v.is_null() {
        return Ok(None);
    }
    Ok(serde_json::from_value::<Theme>(v).ok().or_else(default_tv_theme))
}

fn lenient_opt_frames<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Frames>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    if v.is_null() {
        return Ok(None);
    }
    Ok(serde_json::from_value::<Frames>(v).ok())
}

fn lenient_opt_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_str().filter(|s| !s.is_empty()).map(str::to_string))
}

fn lenient_opt_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_u64().and_then(|n| u32::try_from(n).ok()))
}

/// Normalizes a safe-area margin to one of the supported values (`0`, `3`, `5`), snapping smoothly.
pub fn normalize_safe_margin(percent: u8) -> u8 {
    match percent {
        0 => 0,
        1..=3 => 3,
        _ => 5,
    }
}

/// Persistent Auto-Dock preferences stored inside `<data>/settings.json` under `"dock"`.
/// Omitted from disk when equal to `DockConfig::default()`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DockConfig {
    /// Automatically activate the TV profile when an external display is connected (default: true).
    #[serde(default = "default_true", deserialize_with = "lenient_bool_true")]
    pub auto_dock: bool,
    /// Promote a connected Bluetooth or USB controller to Player 1 while docked (default: true).
    #[serde(default = "default_true", deserialize_with = "lenient_bool_true")]
    pub external_controller_p1: bool,
    /// Use larger couch text size while docked on a TV (default: true).
    #[serde(default = "default_true", deserialize_with = "lenient_bool_true")]
    pub couch_text: bool,
    /// Overscan safe margin on each edge in percent: 0 (default), 3, or 5.
    #[serde(default, deserialize_with = "lenient_safe_margin")]
    pub safe_margin_percent: u8,
    /// Separate shelf layout while docked: `None` keeps the handheld layout; default is `Some(Theme::Cabinet)`.
    #[serde(default = "default_tv_theme", deserialize_with = "lenient_tv_theme")]
    pub tv_theme: Option<Theme>,
    /// Optional separate Screen frames setting while docked (`None` follows handheld).
    #[serde(default, deserialize_with = "lenient_opt_frames", skip_serializing_if = "Option::is_none")]
    pub tv_frames: Option<Frames>,
    /// Optional video look override while docked (`None` follows handheld).
    #[serde(default, deserialize_with = "lenient_opt_string", skip_serializing_if = "Option::is_none")]
    pub tv_look: Option<String>,
    /// Linux HDMI audio routing policy while docked (headphones and Bluetooth always keep priority).
    #[serde(default, deserialize_with = "crate::settings::lenient")]
    pub audio: DockAudio,
    /// Auto-sleep timeout in seconds while docked (`None` uses `DEFAULT_DOCK_SLEEP_SECS` = 900 s).
    #[serde(default, deserialize_with = "lenient_opt_u32", skip_serializing_if = "Option::is_none")]
    pub sleep_override_secs: Option<u32>,
    /// Pause running games when undocking (default: false for seamless continue in hand).
    #[serde(default, deserialize_with = "crate::settings::lenient", skip_serializing_if = "std::ops::Not::not")]
    pub pause_on_undock: bool,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            auto_dock: true,
            external_controller_p1: true,
            couch_text: true,
            safe_margin_percent: 0,
            tv_theme: default_tv_theme(),
            tv_frames: None,
            tv_look: None,
            audio: DockAudio::Auto,
            sleep_override_secs: None,
            pause_on_undock: false,
        }
    }
}

impl DockConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn effective_sleep_secs(&self) -> u32 {
        self.sleep_override_secs.unwrap_or(DEFAULT_DOCK_SLEEP_SECS)
    }

    pub fn safe_margin_label(&self) -> &'static str {
        match normalize_safe_margin(self.safe_margin_percent) {
            0 => "0%",
            3 => "3%",
            _ => "5%",
        }
    }

    pub fn cycle_safe_margin(&mut self, forward: bool) {
        let cur = normalize_safe_margin(self.safe_margin_percent);
        let idx = SAFE_MARGINS.iter().position(|&p| p == cur).unwrap_or(0);
        let next = if forward {
            (idx + 1) % SAFE_MARGINS.len()
        } else {
            (idx + SAFE_MARGINS.len() - 1) % SAFE_MARGINS.len()
        };
        self.safe_margin_percent = SAFE_MARGINS[next];
    }

    pub fn tv_theme_label(&self) -> &'static str {
        match self.tv_theme {
            None => "Same as handheld",
            Some(t) => t.name(),
        }
    }

    pub fn cycle_tv_theme(&mut self, forward: bool) {
        let choices: [Option<Theme>; 5] = [
            Some(Theme::Cabinet),
            Some(Theme::Shelf),
            Some(Theme::Big),
            Some(Theme::Split),
            None,
        ];
        let idx = choices.iter().position(|c| *c == self.tv_theme).unwrap_or(0);
        let next = if forward {
            (idx + 1) % choices.len()
        } else {
            (idx + choices.len() - 1) % choices.len()
        };
        self.tv_theme = choices[next];
    }

    pub fn tv_frames_label(&self) -> &'static str {
        match self.tv_frames {
            None => "Same as handheld",
            Some(f) => f.label(),
        }
    }

    pub fn cycle_tv_frames(&mut self, forward: bool) {
        let choices: [Option<Frames>; 4] = [
            None,
            Some(Frames::Off),
            Some(Frames::Handhelds),
            Some(Frames::Every),
        ];
        let idx = choices.iter().position(|c| *c == self.tv_frames).unwrap_or(0);
        let next = if forward {
            (idx + 1) % choices.len()
        } else {
            (idx + choices.len() - 1) % choices.len()
        };
        self.tv_frames = choices[next];
    }
}

/// Which display backend reported the external display event.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplaySource {
    /// Linux Sway compositor IPC (`display_out`).
    Sway,
    /// Linux KWin compositor bridge.
    Kwin,
    /// Android `DisplayManager` (`second_display`).
    Android,
}

/// Neutral external display description shared across Sway, KWin, and Android.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TvDisplay {
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub mhz: u32,
    /// Whether the hardware can send audio over this external display link (`false` on H700 without HDMI audio).
    pub sound: bool,
    pub source: DisplaySource,
}

impl TvDisplay {
    pub fn from_linux(tv: &Tv, source: DisplaySource) -> Self {
        Self {
            name: tv.name.clone(),
            w: tv.w,
            h: tv.h,
            mhz: tv.mhz,
            sound: tv.sound,
            source,
        }
    }

    /// Converts an Android secondary-display classification into a docked TV display.
    ///
    /// HARD INVARIANT:
    /// - Built-in dual-screen handhelds (`pair.built_in == true`, such as Retroid Pocket Duo,
    ///   AYN Thor, or Anbernic RG DS Plus) NEVER trigger Dock Mode.
    /// - Clamped dual-screen add-ons (`pair.place == Place::Above`, such as the Retroid Dual
    ///   Screen Add-on) NEVER trigger Dock Mode.
    /// - When the player explicitly enabled Lower screen on an external display
    ///   (`second_screen_external == true`), Lower screen keeps priority over TV Dock Mode.
    pub fn from_android_pair(pair: &Pair, second_screen_external: bool) -> Option<Self> {
        if pair.built_in || pair.place != Place::Beside || second_screen_external {
            return None;
        }
        Some(Self {
            name: pair.other.name.clone(),
            w: pair.other.w,
            h: pair.other.h,
            mhz: 60_000,
            sound: true,
            source: DisplaySource::Android,
        })
    }

    /// True when the external display is 16:9 or wider (1280x720, 1920x1080, 16:10 monitors).
    pub fn is_widescreen(&self) -> bool {
        is_widescreen_size(self.w, self.h)
    }
}

/// True for 16:9 / 16:10 TV and monitor aspect ratios (`w * 9 >= h * 15`, i.e. >= 1.667).
pub fn is_widescreen_size(w: u32, h: u32) -> bool {
    h > 0 && u64::from(w) * 9 >= u64::from(h) * 15
}

/// Untouched handheld settings captured before applying the runtime dock overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandheldSnapshot {
    pub theme: Theme,
    pub text_size: TextSize,
    pub frames: Frames,
}

/// Current physical dock state.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum DockState {
    #[default]
    Handheld,
    Docked(TvDisplay),
}

/// Effective runtime values resolved for the current state (handheld or overlaid TV profile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveProfile {
    pub docked_active: bool,
    pub theme: Theme,
    pub text_size: TextSize,
    pub couch_mode: bool,
    pub frames: Frames,
    pub safe_margin_percent: u8,
    pub external_controller_p1: bool,
}

/// Result of applying a display or config update to `DockSession`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub was_active: bool,
    pub now_active: bool,
    pub display_changed: bool,
    pub effective: EffectiveProfile,
}

impl Transition {
    pub fn entered_dock(&self) -> bool {
        !self.was_active && self.now_active
    }

    pub fn left_dock(&self) -> bool {
        self.was_active && !self.now_active
    }

    pub fn active_changed(&self) -> bool {
        self.was_active != self.now_active
    }
}

/// Pure, crash-safe dock state machine holding the non-destructive TV profile overlay.
#[derive(Clone, Debug, Default)]
pub struct DockSession {
    state: DockState,
    saved_handheld: Option<HandheldSnapshot>,
    /// Manual player-order override chosen on the Pause menu Players page while docked (cleared on undock).
    manual_players_override: bool,
}

impl DockSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> &DockState {
        &self.state
    }

    pub fn tv(&self) -> Option<&TvDisplay> {
        match &self.state {
            DockState::Handheld => None,
            DockState::Docked(tv) => Some(tv),
        }
    }

    /// True when an external TV/monitor is physically connected.
    pub fn is_connected(&self) -> bool {
        matches!(self.state, DockState::Docked(_))
    }

    /// True when Auto-Dock overlay is actively applied (external TV connected AND `cfg.auto_dock` enabled).
    pub fn is_active(&self, cfg: &DockConfig) -> bool {
        cfg.auto_dock && self.is_connected()
    }

    /// The untouched handheld settings that `save_settings` MUST always write to disk.
    pub fn handheld_to_save(&self, current_runtime: HandheldSnapshot) -> HandheldSnapshot {
        self.saved_handheld.unwrap_or(current_runtime)
    }

    /// The handheld's settings were read anew: the next [`DockSession::update`] takes what runs then as them.
    pub fn forget_handheld(&mut self) {
        self.saved_handheld = None;
    }

    /// True when a connected external controller should be promoted to Player 1.
    pub fn prefer_external_p1(&self, cfg: &DockConfig) -> bool {
        self.is_active(cfg) && cfg.external_controller_p1 && !self.manual_players_override
    }

    /// Marks that the player manually arranged seats on the Players page during this dock session.
    pub fn set_manual_players_override(&mut self, manual: bool) {
        self.manual_players_override = manual;
    }

    pub fn manual_players_override(&self) -> bool {
        self.manual_players_override
    }

    /// Computes the effective runtime profile for `base` (the untouched handheld settings) and `cfg`.
    pub fn resolve(&self, cfg: &DockConfig, base: HandheldSnapshot) -> EffectiveProfile {
        if !self.is_active(cfg) {
            return EffectiveProfile {
                docked_active: false,
                theme: base.theme,
                text_size: base.text_size,
                couch_mode: false,
                frames: base.frames,
                safe_margin_percent: 0,
                external_controller_p1: false,
            };
        }
        EffectiveProfile {
            docked_active: true,
            theme: cfg.tv_theme.unwrap_or(base.theme),
            text_size: if cfg.couch_text { TextSize::Large } else { base.text_size },
            couch_mode: cfg.couch_text,
            frames: cfg.tv_frames.unwrap_or(base.frames),
            safe_margin_percent: normalize_safe_margin(cfg.safe_margin_percent),
            external_controller_p1: cfg.external_controller_p1 && !self.manual_players_override,
        }
    }

    /// Applies a display hotplug event (`Some(tv)` when connected, `None` when unplugged) or a config refresh.
    /// Captures `current_runtime` into `saved_handheld` on the transition into Dock Mode, and clears it
    /// on the transition back to Handheld so rollback is always atomic and bit-identical.
    pub fn update(
        &mut self,
        tv: Option<TvDisplay>,
        cfg: &DockConfig,
        current_runtime: HandheldSnapshot,
    ) -> Transition {
        let was_active = self.saved_handheld.is_some();
        let new_state = match tv {
            Some(t) => DockState::Docked(t),
            None => DockState::Handheld,
        };
        let display_changed = self.state != new_state;
        self.state = new_state;

        if !self.is_connected() {
            self.manual_players_override = false;
        }

        let now_active = self.is_active(cfg);
        let base = if now_active {
            *self.saved_handheld.get_or_insert(current_runtime)
        } else {
            self.saved_handheld.take().unwrap_or(current_runtime)
        };
        let effective = self.resolve(cfg, base);
        Transition { was_active, now_active, display_changed, effective }
    }

    /// Re-evaluates the overlay after `DockConfig` was edited in Settings without changing the connected display.
    pub fn refresh_config(&mut self, cfg: &DockConfig, current_runtime: HandheldSnapshot) -> Transition {
        let tv = self.tv().cloned();
        self.update(tv, cfg, current_runtime)
    }

    /// Non-destructive edit of Layout while docked: updates `cfg.tv_theme` without touching `saved_handheld`.
    /// Returns `true` if handled as a TV profile edit (caller must NOT overwrite handheld `theme`).
    pub fn edit_theme(&self, cfg: &mut DockConfig, theme: Theme) -> bool {
        if !self.is_active(cfg) {
            return false;
        }
        cfg.tv_theme = Some(theme);
        true
    }

    /// Non-destructive edit of Text size while docked: updates `cfg.couch_text` without touching `saved_handheld`.
    pub fn edit_text_size(&self, cfg: &mut DockConfig, size: TextSize) -> bool {
        if !self.is_active(cfg) {
            return false;
        }
        cfg.couch_text = size == TextSize::Large;
        true
    }

    /// Non-destructive edit of Screen frames while docked: updates `cfg.tv_frames` without touching `saved_handheld`.
    pub fn edit_frames(&self, cfg: &mut DockConfig, frames: Frames) -> bool {
        if !self.is_active(cfg) {
            return false;
        }
        cfg.tv_frames = Some(frames);
        true
    }

    /// Effective idle sleep timeout in seconds: uses `cfg.effective_sleep_secs()` when docked (if the handheld
    /// timeout is shorter and non-zero), never shortens a player's longer or disabled (`0` = Never) handheld timer.
    pub fn effective_sleep_secs(&self, cfg: &DockConfig, handheld_secs: u32) -> u32 {
        if !self.is_active(cfg) || handheld_secs == 0 {
            return handheld_secs;
        }
        handheld_secs.max(cfg.effective_sleep_secs())
    }
}

/// Process-wide Auto-Dock active flag (queried by Cabinet 16:9 layout & audio worker).
static DOCK_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Process-wide Linux HDMI audio preference (read off-thread by `display_out::watch` on TV plug-in).
static DOCK_AUDIO_AUTO: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
thread_local! {
    static TEST_DOCK_ACTIVE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub fn set_dock_active(active: bool) {
    DOCK_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn dock_active() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_DOCK_ACTIVE.with(|c| c.get()) {
        return v;
    }
    DOCK_ACTIVE.load(Ordering::Relaxed)
}

pub fn set_dock_audio_auto(auto: bool) {
    DOCK_AUDIO_AUTO.store(auto, Ordering::Relaxed);
}

pub fn dock_audio_auto() -> bool {
    DOCK_AUDIO_AUTO.load(Ordering::Relaxed)
}

/// Sets `dock_active()` for this thread only during tests.
#[cfg(test)]
pub fn for_this_thread(active: bool) -> ThreadDock {
    ThreadDock(TEST_DOCK_ACTIVE.with(|c| c.replace(Some(active))))
}

#[cfg(test)]
pub struct ThreadDock(Option<bool>);

#[cfg(test)]
impl Drop for ThreadDock {
    fn drop(&mut self) {
        TEST_DOCK_ACTIVE.with(|c| c.set(self.0));
    }
}

/// Returns true when 16:9 Cabinet widescreen tuning should apply for a canvas of `w` x `h`.
pub fn widescreen_cabinet(w: i32, h: i32) -> bool {
    dock_active() && w > 0 && h > 0 && is_widescreen_size(w as u32, h as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::second_display::{Device, Kind, Panel, FLAG_PRESENTATION};

    fn handheld_base() -> HandheldSnapshot {
        HandheldSnapshot {
            theme: Theme::Shelf,
            text_size: TextSize::Normal,
            frames: Frames::Off,
        }
    }

    fn linux_tv(w: u32, h: u32, sound: bool) -> TvDisplay {
        TvDisplay {
            name: "DP-1".into(),
            w,
            h,
            mhz: 60_000,
            sound,
            source: DisplaySource::Sway,
        }
    }

    fn panel(id: i32, name: &str, w: u32, h: u32, kind: Kind, dpi: Option<(u32, u32, u32)>) -> Panel {
        Panel { id, name: name.into(), w, h, flags: FLAG_PRESENTATION, kind, state: 2, dpi }
    }

    #[test]
    fn non_destructive_overlay_restores_handheld_bit_identically_and_never_mutates_disk() {
        let dir = crate::testutil::TestDir::new("dock-non-destructive");
        let base_settings = crate::settings::Settings {
            theme: Theme::Shelf,
            text_size: TextSize::Normal,
            frames: Frames::Off,
            onboarded: true,
            ..Default::default()
        };
        base_settings.save(&dir);

        let mut cfg = DockConfig::default();
        let mut session = DockSession::new();
        let base = handheld_base();

        // Dock to 1080p TV: overlay activates Cabinet + Large couch text, but handheld_to_save is untouched.
        let t_in = session.update(Some(linux_tv(1920, 1080, true)), &cfg, base);
        assert!(t_in.entered_dock());
        assert!(t_in.effective.docked_active);
        assert_eq!(t_in.effective.theme, Theme::Cabinet);
        assert_eq!(t_in.effective.text_size, TextSize::Large);
        assert!(t_in.effective.couch_mode);
        assert_eq!(session.handheld_to_save(HandheldSnapshot {
            theme: t_in.effective.theme,
            text_size: t_in.effective.text_size,
            frames: t_in.effective.frames,
        }), base);

        // Edit layout, text size, and frames while docked: mutates only `cfg`, NEVER handheld snapshot.
        assert!(session.edit_theme(&mut cfg, Theme::Split));
        assert!(session.edit_text_size(&mut cfg, TextSize::Normal));
        assert!(session.edit_frames(&mut cfg, Frames::Every));
        let save_snap = session.handheld_to_save(HandheldSnapshot {
            theme: Theme::Split,
            text_size: TextSize::Normal,
            frames: Frames::Every,
        });
        assert_eq!(save_snap, base, "handheld snapshot stays untouched during docked edits");

        // Persist settings while docked (just as App::save_settings does).
        let to_disk = crate::settings::Settings {
            theme: save_snap.theme,
            text_size: save_snap.text_size,
            frames: save_snap.frames,
            dock: cfg.clone(),
            onboarded: true,
            ..Default::default()
        };
        to_disk.save(&dir);

        // Simulate crash / reboot unplugged: reload from disk in a fresh DockSession.
        let reloaded = crate::settings::Settings::load(&dir);
        assert_eq!(reloaded.theme, Theme::Shelf, "handheld theme on disk was NEVER overwritten");
        assert_eq!(reloaded.text_size, TextSize::Normal, "handheld text_size on disk was NEVER overwritten");
        assert_eq!(reloaded.frames, Frames::Off, "handheld frames on disk were NEVER overwritten");
        assert_eq!(reloaded.dock.tv_theme, Some(Theme::Split), "TV profile edit was preserved in dock config");
        assert_eq!(reloaded.dock.tv_frames, Some(Frames::Every));
        assert!(!reloaded.dock.couch_text);

        // Live undock rolls back atomically to exact original handheld profile.
        let t_out = session.update(None, &cfg, HandheldSnapshot {
            theme: Theme::Split,
            text_size: TextSize::Normal,
            frames: Frames::Every,
        });
        assert!(t_out.left_dock());
        assert!(!t_out.effective.docked_active);
        assert_eq!(t_out.effective.theme, Theme::Shelf);
        assert_eq!(t_out.effective.text_size, TextSize::Normal);
        assert_eq!(t_out.effective.frames, Frames::Off);
        assert!(!t_out.effective.couch_mode);
        assert_eq!(t_out.effective.safe_margin_percent, 0);
    }

    #[test]
    fn android_dual_screen_handhelds_and_addons_never_trigger_dock_mode() {
        // 1. Retroid Pocket Duo (built-in dual screen): MUST NEVER trigger Dock Mode.
        let duo_dev = Device { manufacturer: "Retroid".into(), model: "Retroid Pocket Duo".into(), force: String::new() };
        let duo_panels = vec![
            panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
            panel(2, "Built-in Screen", 1280, 960, Kind::Internal, Some((3556, 3556, 360))),
        ];
        let duo_pair = crate::second_display::pick(&duo_panels, &duo_dev).expect("Duo has built-in pair");
        assert!(duo_pair.built_in);
        assert_eq!(TvDisplay::from_android_pair(&duo_pair, false), None, "Retroid Pocket Duo built-in second screen MUST NEVER trigger Dock Mode");

        // 2. AYN Thor (built-in dual screen, even when Android reports Kind::Unknown): MUST NEVER trigger Dock Mode.
        let thor_dev = Device { manufacturer: "AYN".into(), model: "Thor".into(), force: String::new() };
        let thor_panels = vec![
            panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, None),
            panel(2, "Lower Panel", 1240, 1080, Kind::Unknown, None),
        ];
        let thor_pair = crate::second_display::pick(&thor_panels, &thor_dev).expect("Thor pair");
        assert!(thor_pair.built_in);
        assert_eq!(TvDisplay::from_android_pair(&thor_pair, false), None, "AYN Thor built-in second screen MUST NEVER trigger Dock Mode");

        // 3. Anbernic RG DS Plus (built-in dual 1024x768): MUST NEVER trigger Dock Mode.
        let rgds_dev = Device { manufacturer: "Anbernic".into(), model: "RG DS Plus".into(), force: String::new() };
        let rgds_panels = vec![
            panel(0, "Built-in Screen", 1024, 768, Kind::Internal, None),
            panel(1, "Built-in Screen", 1024, 768, Kind::Internal, None),
        ];
        let rgds_pair = crate::second_display::pick(&rgds_panels, &rgds_dev).expect("RG DS Plus pair");
        assert!(rgds_pair.built_in);
        assert_eq!(TvDisplay::from_android_pair(&rgds_pair, false), None, "Anbernic RG DS Plus MUST NEVER trigger Dock Mode");

        // 4. Retroid Dual Screen Add-on (USB-C clamped 5.5" 1080p -> Place::Above): MUST NEVER trigger Dock Mode.
        let rp5_dev = Device { manufacturer: "Retroid".into(), model: "Retroid Pocket 5".into(), force: String::new() };
        let addon_panels = vec![
            panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
            panel(3, "HDMI Screen", 1920, 1080, Kind::External, Some((4000, 4000, 400))),
        ];
        let addon_pair = crate::second_display::pick(&addon_panels, &rp5_dev).expect("Retroid add-on pair");
        assert!(!addon_pair.built_in);
        assert_eq!(addon_pair.place, Place::Above);
        assert_eq!(TvDisplay::from_android_pair(&addon_pair, false), None, "Retroid Dual Screen Add-on (Place::Above) MUST NEVER trigger Dock Mode");

        // 5. Real USB-C HDMI TV / Monitor (55" 1080p -> ~40 ppi -> !built_in && Place::Beside): TRIGGERS Dock Mode!
        let tv_panels = vec![
            panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
            panel(4, "HDMI Screen", 1920, 1080, Kind::External, Some((400, 400, 160))),
        ];
        let tv_pair = crate::second_display::pick(&tv_panels, &rp5_dev).expect("TV pair");
        assert!(!tv_pair.built_in);
        assert_eq!(tv_pair.place, Place::Beside);
        let tv = TvDisplay::from_android_pair(&tv_pair, false).expect("Real HDMI TV triggers Dock Mode");
        assert_eq!((tv.w, tv.h, tv.source), (1920, 1080, DisplaySource::Android));

        // 6. If user explicitly enabled Lower screen on external display, Lower screen keeps priority.
        assert_eq!(TvDisplay::from_android_pair(&tv_pair, true), None);

        // 7. Even a Retroid Pocket Duo plugged into an external HDMI TV (with built-in lower panel off): triggers Dock Mode!
        let duo_tv_panels = vec![
            panel(0, "Built-in Screen", 1920, 1080, Kind::Internal, Some((4000, 4000, 400))),
            Panel { id: 2, name: "Built-in Screen".into(), w: 1280, h: 960, flags: FLAG_PRESENTATION, kind: Kind::Internal, state: crate::second_display::STATE_OFF, dpi: None },
            panel(5, "HDMI Screen", 1920, 1080, Kind::External, Some((400, 400, 160))),
        ];
        let duo_tv_pair = crate::second_display::pick(&duo_tv_panels, &duo_dev).expect("Duo on HDMI TV");
        assert!(!duo_tv_pair.built_in);
        assert_eq!(duo_tv_pair.place, Place::Beside);
        assert!(TvDisplay::from_android_pair(&duo_tv_pair, false).is_some());
    }

    #[test]
    fn dock_config_serde_backward_compatibility_and_defaults() {
        // Old settings.json without `"dock"` deserializes cleanly to default DockConfig.
        let s: crate::settings::Settings = serde_json::from_str(r#"{"theme":"shelf","onboarded":true}"#).unwrap();
        assert_eq!(s.dock, DockConfig::default());
        assert!(s.dock.is_default());
        // Default DockConfig is omitted when serializing settings.json.
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("\"dock\""), "default dock config must be omitted: {json}");

        // Invalid fields fall back leniently without losing the rest of settings.json.
        let bad: crate::settings::Settings = serde_json::from_str(
            r#"{"theme":"split","dock":{"auto_dock":"yes","safe_margin_percent":99,"tv_theme":"unknown","audio":"bogus"}}"#
        ).unwrap();
        assert_eq!(bad.theme, Theme::Split);
        assert!(bad.dock.auto_dock);
        assert_eq!(bad.dock.safe_margin_percent, 5);
        assert_eq!(bad.dock.tv_theme, Some(Theme::Cabinet));
        assert_eq!(bad.dock.audio, DockAudio::Auto);
    }

    #[test]
    fn dock_sleep_override_protects_couch_sessions_without_shortening_long_timers() {
        let cfg = DockConfig::default();
        let mut session = DockSession::new();
        assert_eq!(session.effective_sleep_secs(&cfg, 120), 120, "handheld keeps 2 min");
        session.update(Some(linux_tv(1920, 1080, true)), &cfg, handheld_base());
        assert_eq!(session.effective_sleep_secs(&cfg, 120), DEFAULT_DOCK_SLEEP_SECS, "docked extends 2 min to 15 min");
        assert_eq!(session.effective_sleep_secs(&cfg, 1800), 1800, "never shortens a 30 min timer");
        assert_eq!(session.effective_sleep_secs(&cfg, 0), 0, "Never (0) stays Never");
    }

    #[test]
    fn auto_dock_off_disables_overlay_while_keeping_physical_connection() {
        let mut cfg = DockConfig { auto_dock: false, ..Default::default() };
        let mut session = DockSession::new();
        let base = handheld_base();
        let t = session.update(Some(linux_tv(1920, 1080, true)), &cfg, base);
        assert!(session.is_connected());
        assert!(!t.now_active);
        assert_eq!(t.effective.theme, Theme::Shelf);
        assert_eq!(t.effective.text_size, TextSize::Normal);

        // Enabling auto_dock live activates the overlay immediately.
        cfg.auto_dock = true;
        let t2 = session.refresh_config(&cfg, base);
        assert!(t2.entered_dock());
        assert_eq!(t2.effective.theme, Theme::Cabinet);
        assert_eq!(t2.effective.text_size, TextSize::Large);
    }

    /// Settings read anew while a TV is connected: what they say of the handheld is what is saved and comes back, not what was
    /// kept when the TV came.
    #[test]
    fn settings_read_anew_on_a_tv_replace_the_kept_handheld_look() {
        let cfg = DockConfig::default();
        let mut session = DockSession::new();
        let base = handheld_base();
        session.update(Some(linux_tv(1920, 1080, true)), &cfg, base);
        let imported = HandheldSnapshot { theme: Theme::Cabinet, text_size: TextSize::Large, ..base };
        session.forget_handheld();
        session.refresh_config(&cfg, imported);
        assert_eq!(session.handheld_to_save(base), imported);
        assert_eq!(session.update(None, &cfg, base).effective.text_size, TextSize::Large);
    }
}
