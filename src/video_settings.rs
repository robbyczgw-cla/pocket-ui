//! The Picture settings as values (`scaling`, `sharpness`, `effect`, `frame` and its finishes, `lcd_colour`,
//! `orientation`): read and applied the same by pocket-core on Linux (`video`) and Android's player, so a choice draws the
//! same picture and the same frame on both. The files they come from are `options::GameSettings`'.

use std::collections::BTreeMap;

use crate::video_basics::Scaling;
use crate::video_program::{Effect, Sharpness};

/// Options → Picture → Screen orientation: how the player holds the Pocket, for games made for an upright screen
/// (vertical shooters, WonderSwan games played upright, DS books). The picture is drawn turned the other way on the
/// panel so it stands upright for the player, on top of any turn the core asks for (SET_ROTATION); the D-pad and sticks
/// of the Pocket's own controls turn with it (`controls::turn_buttons`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Orientation {
    #[default]
    Normal,
    /// The Pocket turned a quarter to the left (counter-clockwise): the D-pad at the bottom.
    Left,
    /// The Pocket turned a quarter to the right (clockwise): the D-pad on top.
    Right,
}

impl Orientation {
    pub fn parse(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Normal,
        }
    }

    /// Quarter turns counter-clockwise the picture gets on the panel (the shader's `rot`): a Pocket turned right
    /// turns everything on it clockwise, so the picture is drawn turned counter-clockwise by as much.
    pub fn turns(self) -> u32 {
        match self {
            Self::Normal => 0,
            Self::Right => 1,
            Self::Left => 3,
        }
    }
}

/// Frame around a picture that doesn't fill the screen (see `bezel.rs` and `ambient.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FrameMode {
    #[default]
    None,
    /// The installed pack's frame for the console, else the built-in one.
    Auto,
    /// The game's own colours, blurred and dimmed, like a TV's ambient light.
    Ambient,
    /// A handheld body around the screen lens, in the colourway of `frame_colour`.
    Shell,
    /// A curved-screen TV, in the cabinet of `frame_tv`.
    Crt,
    /// An arcade cabinet's glossy bezel with light strips.
    Arcade,
    /// A thin outline glowing in the console's colour.
    Glow,
    /// The handheld and TV frames of `frames_more.rs` and `frames_tv.rs`; those with finishes take
    /// them from their own setting (`frame_brick`, `frame_pocket`, `frame_clamshell`). Swan, Watch and
    /// Goggles are drawn by Auto only (a saved choice of them reads as Auto).
    Brick,
    PocketSlim,
    Clamshell,
    Wide,
    Twin,
    Gloss,
    Studio,
    PortableTv,
    Woodgrain,
    /// The console the game ran on, filling the screen (`frames_v2.rs`): the frame places the picture in its window.
    Console,
}

impl FrameMode {
    pub fn parse(s: &str) -> Self {
        match s {
            // Legacy values that left the menu map to Auto so saved configs keep working.
            "auto" | "swan" | "watch" | "goggles" | "picture-first" => Self::Auto,
            "ambient" => Self::Ambient,
            "shell" => Self::Shell,
            "crt" => Self::Crt,
            "arcade" => Self::Arcade,
            "glow" => Self::Glow,
            "brick" => Self::Brick,
            "pocket" => Self::PocketSlim,
            "clamshell" => Self::Clamshell,
            "wide" => Self::Wide,
            "twin" => Self::Twin,
            "gloss" => Self::Gloss,
            "studio" => Self::Studio,
            "portable-tv" => Self::PortableTv,
            "woodgrain" => Self::Woodgrain,
            "console" => Self::Console,
            _ => Self::None,
        }
    }
}

/// How pocket-core places a game's picture: by Screen scaling, in the window of the Console frame (`frames_v2`), or in
/// the hole of an installed pack's frame that lies off the screen's centre (`bezel::pack_rect`). The game's start
/// picture, the switcher's card and pocket-core use it alike, so the picture never jumps between them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Placing {
    pub scaling: Scaling,
    pub console: Option<crate::frames_v2::Design>,
    /// The pack frame Auto draws, for the screen the picture is placed on (`bezel::pack_window`).
    pub pack: Option<crate::bezel::PackWindow>,
}

impl Placing {
    pub fn rect(&self, view_w: u32, view_h: u32, src_w: u32, src_h: u32, aspect: f32) -> crate::video::Rect {
        match (self.console, self.pack) {
            (Some(d), _) => crate::frames_v2::console_rect(d, self.scaling, view_w, view_h, src_w, src_h, aspect),
            (None, Some(pack)) => crate::bezel::pack_rect(pack, self.scaling, view_w, view_h, src_w, src_h, aspect)
                .unwrap_or_else(|| crate::video_basics::dest_rect(self.scaling, view_w, view_h, src_w, src_h, aspect)),
            (None, None) => crate::video_basics::dest_rect(self.scaling, view_w, view_h, src_w, src_h, aspect),
        }
    }
}

impl From<Scaling> for Placing {
    fn from(scaling: Scaling) -> Self {
        Placing { scaling, console: None, pack: None }
    }
}

/// The Picture settings of `options.rs`. Unknown or missing values mean the defaults.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct VideoSettings {
    pub scaling: Scaling,
    pub sharpness: Sharpness,
    pub effect: Effect,
    pub frame: FrameMode,
    pub frame_colour: crate::bezel::Colourway,
    pub frame_tv: crate::bezel::Cabinet,
    pub frame_brick: crate::bezel::BrickColour,
    pub frame_pocket: crate::bezel::SlimFinish,
    pub frame_clamshell: crate::bezel::ClamFinish,
    /// The Game Boy model the Console frame draws for Game Boy and Game Boy Color games (`frame_gb`).
    pub frame_gb: crate::frames_v2::GbModel,
    /// Optical strength of `Effect::PixelTransparency` (`pt_strength`: `subtle`, `authentic`, `strong`).
    pub pt_strength: crate::picture_fx::PtStrength,
    /// LCD grid with the Game Boy Advance screen's colours (`lcd_colour`; offered for the GBA only, see
    /// `options::applies`).
    pub lcd_colour: bool,
    /// Not a setting: the emulator corrects the colours itself (its colour correction option is on), so the LCD
    /// grid leaves its own out rather than doing it twice. pocket-core sets it from the core's options.
    pub core_colour: bool,
    /// Screen orientation (`orientation`).
    pub orientation: Orientation,
}

impl VideoSettings {
    pub fn from_values(values: &BTreeMap<String, String>) -> Self {
        let get = |k: &str| values.get(k).map(String::as_str).unwrap_or("");
        VideoSettings {
            scaling: Scaling::parse(get("scaling")),
            sharpness: Sharpness::parse(get("sharpness")),
            effect: Effect::parse(get("effect")),
            frame: FrameMode::parse(get("frame")),
            frame_colour: crate::bezel::Colourway::parse(get("frame_colour")),
            frame_tv: crate::bezel::Cabinet::parse(get("frame_tv")),
            frame_brick: crate::bezel::BrickColour::parse(get("frame_brick")),
            frame_pocket: crate::bezel::SlimFinish::parse(get("frame_pocket")),
            frame_clamshell: crate::bezel::ClamFinish::parse(get("frame_clamshell")),
            frame_gb: crate::frames_v2::GbModel::parse(get("frame_gb")),
            pt_strength: crate::picture_fx::PtStrength::parse(get("pt_strength")),
            lcd_colour: get("lcd_colour") == "on",
            core_colour: false,
            orientation: Orientation::parse(get("orientation")),
        }
    }

    /// Applies one `set <key> <value>` of the pause menu; false for keys that are not Picture's.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        match key {
            "scaling" => self.scaling = Scaling::parse(value),
            "sharpness" => self.sharpness = Sharpness::parse(value),
            "effect" => self.effect = Effect::parse(value),
            "frame" => self.frame = FrameMode::parse(value),
            "frame_colour" => self.frame_colour = crate::bezel::Colourway::parse(value),
            "frame_tv" => self.frame_tv = crate::bezel::Cabinet::parse(value),
            "frame_brick" => self.frame_brick = crate::bezel::BrickColour::parse(value),
            "frame_pocket" => self.frame_pocket = crate::bezel::SlimFinish::parse(value),
            "frame_clamshell" => self.frame_clamshell = crate::bezel::ClamFinish::parse(value),
            "frame_gb" => self.frame_gb = crate::frames_v2::GbModel::parse(value),
            "pt_strength" => self.pt_strength = crate::picture_fx::PtStrength::parse(value),
            "lcd_colour" => self.lcd_colour = value == "on",
            "orientation" => self.orientation = Orientation::parse(value),
            _ => return false,
        }
        true
    }

    /// Whether the picture gets the GBA screen's colours: an LCD-colour-capable look with LCD colours on, on the GBA,
    /// and the emulator not correcting colours already. Shared by Linux (`pocket-core`) and Android (`android/player`).
    pub fn lcd_colours(&self, system: &str) -> bool {
        self.effect.supports_lcd_colour()
            && self.lcd_colour
            && !self.core_colour
            && crate::option_table::applies_in("lcd_colour", system, crate::device::android_profile())
    }

    /// The frame shows only when the picture leaves room around it: Fullscreen fills the screen, so it never
    /// gets one. A picture turned by Screen orientation keeps only the frames that have no up and down (Ambient,
    /// Glow): the others are drawn for a Pocket held as usual and would stand on their side.
    pub fn shows_frame(&self) -> bool {
        let upright = self.orientation == Orientation::Normal || matches!(self.frame, FrameMode::Ambient | FrameMode::Glow);
        self.frame != FrameMode::None && upright && matches!(self.scaling, Scaling::Native | Scaling::IntegerSmaller | Scaling::Aspect)
    }

    /// The built-in frame these settings ask for; None for Auto (a pack or the console's own
    /// style), Ambient (drawn live, see `ambient.rs`) and no frame.
    pub fn fixed_style(&self, system: &str) -> Option<crate::bezel::Style> {
        use crate::bezel::Style;
        match self.frame {
            FrameMode::Shell => Some(Style::Shell(self.frame_colour)),
            FrameMode::Crt => Some(Style::Crt(self.frame_tv)),
            FrameMode::Arcade => Some(Style::Arcade),
            FrameMode::Glow => Some(Style::Glow(crate::bezel::system_colour(system))),
            FrameMode::Brick => Some(Style::Brick(self.frame_brick)),
            FrameMode::PocketSlim => Some(Style::PocketSlim(self.frame_pocket)),
            FrameMode::Clamshell => Some(Style::Clamshell(self.frame_clamshell)),
            FrameMode::Wide => Some(Style::Wide),
            FrameMode::Twin => Some(Style::Twin),
            FrameMode::Gloss => Some(Style::Gloss),
            FrameMode::Studio => Some(Style::Studio),
            FrameMode::PortableTv => Some(Style::PortableTv),
            FrameMode::Woodgrain => Some(Style::Woodgrain),
            FrameMode::Console => Some(Style::V2(crate::frames_v2::design(crate::frames_v2::Variant::Console, system, self.frame_gb))),
            FrameMode::None | FrameMode::Auto | FrameMode::Ambient => None,
        }
    }

    /// How the picture of `system` is placed: as Screen scaling says, or in the Console frame's window when that frame
    /// shows.
    pub fn placing(&self, system: &str) -> Placing {
        let console = (self.frame == FrameMode::Console && self.shows_frame())
            .then(|| self.fixed_style(system))
            .flatten()
            .and_then(|s| if let crate::bezel::Style::V2(d) = s { Some(d) } else { None });
        Placing { scaling: self.scaling, console, pack: None }
    }

    /// Whether an installed pack's frame may show and place the picture: Screen frame on Auto, and a picture that
    /// leaves room for a frame.
    pub fn draws_packs(&self) -> bool {
        self.frame == FrameMode::Auto && self.shows_frame()
    }

    /// `placing` with the pack frame Auto draws on a `screen` from `frames_dirs` (`bezel::frame_dirs`), as pocket-core
    /// places the picture: for the start picture, drawn before pocket-core runs.
    pub fn placing_on(&self, system: &str, frames_dirs: &[std::path::PathBuf], screen: (u32, u32)) -> Placing {
        let pack = if self.draws_packs() { crate::bezel::pack_window(frames_dirs, system, screen) } else { None };
        Placing { pack, ..self.placing(system) }
    }

    /// Where the picture goes on a `view_w`×`view_h` screen, for a `src_w`×`src_h` picture of display aspect `aspect`,
    /// without a pack frame.
    pub fn picture_rect(&self, system: &str, view_w: u32, view_h: u32, src_w: u32, src_h: u32, aspect: f32) -> crate::video::Rect {
        self.placing(system).rect(view_w, view_h, src_w, src_h, aspect)
    }

    /// Kids Mode: as large as fits in the game's shape, whatever is saved for the console or the game, and no frame
    /// (a frame would take room from the picture).
    pub fn for_kids(mut self) -> Self {
        self.scaling = Scaling::Aspect;
        self.frame = FrameMode::None;
        self
    }
}

/// Whether the core's own colour correction is on (mGBA's or gambatte's "Color Correction"): the LCD shader's GBA
/// colours would do it a second time, so they step back (`VideoSettings::core_colour`).
pub fn core_corrects_colour(options: &[crate::core_options::FileOption]) -> bool {
    const OFF: [&str; 6] = ["disabled", "off", "none", "false", "0", ""];
    options.iter().any(|o| {
        let key = o.key.to_ascii_lowercase();
        (key.ends_with("color_correction") || key.ends_with("colour_correction"))
            && !OFF.contains(&o.current.to_ascii_lowercase().as_str())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_first_parses_as_auto() {
        assert_eq!(FrameMode::parse("picture-first"), FrameMode::Auto);
        assert_eq!(FrameMode::parse("auto"), FrameMode::Auto);
        assert_eq!(FrameMode::parse("console"), FrameMode::Console);
        assert_eq!(FrameMode::parse("none"), FrameMode::None);
    }

    #[test]
    fn pt_strength_defaults_to_authentic_and_parses_live_set() {
        use crate::picture_fx::PtStrength;
        let empty = BTreeMap::new();
        let mut vs = VideoSettings::from_values(&empty);
        assert_eq!(vs.pt_strength, PtStrength::Authentic, "missing key defaults to Authentic");
        assert!(vs.set("pt_strength", "subtle"));
        assert_eq!(vs.pt_strength, PtStrength::Subtle);
        assert!(vs.set("pt_strength", "strong"));
        assert_eq!(vs.pt_strength, PtStrength::Strong);
        assert!(vs.set("pt_strength", "bogus"));
        assert_eq!(vs.pt_strength, PtStrength::Authentic, "unknown value falls back to Authentic");
    }
}

