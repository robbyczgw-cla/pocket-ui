//! The game's picture: raw libretro frames ([`RawFrame`]) passed straight into [`crate::core_video::BlitPlan`]
//! (Aspect / Integer / Full placement, rotation, all three libretro pixel formats, and retro looks: Clean, Sharp,
//! LCD, LCD + GBA, Pixel Transparency, Scanlines) with zero heap allocations per frame.
//!
//! [`Frame`] holds decoded 0RGB pixels for save-state thumbnails read back from PNG files.

use crate::core_video::{CoreLook, PixelFormat, PtProfile, PtStrength, Rotation, ScaleMode};

/// Decoded 0RGB picture (used for save-state thumbnails read back from PNG files).
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// The core's latest raw frame bytes, packed tightly (`pitch == w * bpp`) for zero-allocation blitting and
/// live pause-menu re-rendering when `Picture` or `Look` changes.
#[derive(Clone, Debug, Default)]
pub struct RawFrame {
    pub w: u32,
    pub h: u32,
    pub pitch: usize,
    pub format: u32,
    pub rotation: u32,
    pub bytes: Vec<u8>,
}

impl RawFrame {
    /// Copies raw frame rows into `self.bytes`, reusing its allocation (zero allocations once sized).
    pub fn store(&mut self, bytes: &[u8], w: u32, h: u32, pitch: usize, format: u32, rotation: u32) {
        let bpp = if format == super::host::PIXEL_XRGB8888 { 4 } else { 2 };
        let row_bytes = w as usize * bpp;
        let total = row_bytes * h as usize;
        if self.bytes.len() < total {
            self.bytes.resize(total, 0);
        }
        if pitch == row_bytes {
            self.bytes[..total].copy_from_slice(&bytes[..total]);
        } else {
            for y in 0..h as usize {
                let s0 = y * pitch;
                let d0 = y * row_bytes;
                self.bytes[d0..d0 + row_bytes].copy_from_slice(&bytes[s0..s0 + row_bytes]);
            }
        }
        self.w = w;
        self.h = h;
        self.pitch = row_bytes;
        self.format = format;
        self.rotation = rotation;
    }

    pub fn pixel_format(&self) -> PixelFormat {
        PixelFormat::from_retro(self.format).unwrap_or(PixelFormat::Rgb1555)
    }

    pub fn rotation_enum(&self) -> Rotation {
        Rotation::from_retro(self.rotation)
    }
}

#[cfg(test)]
#[inline]
pub fn rgb565(p: u16) -> u32 {
    let (r, g, b) = ((p >> 11) as u32 & 31, (p >> 5) as u32 & 63, p as u32 & 31);
    ((r << 3 | r >> 2) << 16) | ((g << 2 | g >> 4) << 8) | (b << 3 | b >> 2)
}

#[cfg(test)]
#[inline]
pub fn rgb1555(p: u16) -> u32 {
    let (r, g, b) = ((p >> 10) as u32 & 31, (p >> 5) as u32 & 31, p as u32 & 31);
    ((r << 3 | r >> 2) << 16) | ((g << 3 | g >> 2) << 8) | (b << 3 | b >> 2)
}

/// One row of the core's pixels (`format`: libretro's) into 0RGB.
#[cfg(test)]
fn row(src: &[u8], dst: &mut [u32], format: u32) {
    match format {
        super::host::PIXEL_XRGB8888 => {
            for (d, s) in dst.iter_mut().zip(src.chunks_exact(4)) {
                *d = u32::from_le_bytes([s[0], s[1], s[2], 0]);
            }
        }
        super::host::PIXEL_RGB565 => {
            for (d, s) in dst.iter_mut().zip(src.chunks_exact(2)) {
                *d = rgb565(u16::from_le_bytes([s[0], s[1]]));
            }
        }
        _ => {
            for (d, s) in dst.iter_mut().zip(src.chunks_exact(2)) {
                *d = rgb1555(u16::from_le_bytes([s[0], s[1]]));
            }
        }
    }
}

/// The core's frame (`w` x `h`, rows `pitch` bytes apart) into `out`, turned `rotation` quarter turns
/// counter-clockwise (libretro's `SET_ROTATION`). `out` grows when the frame does, and is otherwise reused.
#[cfg(test)]
pub fn convert(out: &mut Frame, bytes: &[u8], w: usize, h: usize, pitch: usize, format: u32, rotation: u32) {
    let bpp = if format == super::host::PIXEL_XRGB8888 { 4 } else { 2 };
    let (ow, oh) = if rotation % 2 == 1 { (h, w) } else { (w, h) };
    if out.px.len() < ow * oh {
        out.px.resize(ow * oh, 0);
    }
    out.w = ow;
    out.h = oh;
    if rotation == 0 {
        for y in 0..h {
            let s = &bytes[y * pitch..y * pitch + w * bpp];
            row(s, &mut out.px[y * w..(y + 1) * w], format);
        }
        return;
    }
    // Turned games are rare (vertical arcade games): one pixel at a time.
    let mut one = [0u32; 1];
    for y in 0..h {
        for x in 0..w {
            let at = y * pitch + x * bpp;
            row(&bytes[at..at + bpp], &mut one, format);
            // Counter-clockwise: a quarter turn takes (x, y) to (y, w-1-x); a half turn to (w-1-x, h-1-y); three
            // quarters to (h-1-y, x).
            let (ox, oy) = match rotation % 4 {
                1 => (y, w - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (h - 1 - y, x),
            };
            out.px[oy * ow + ox] = one[0];
        }
    }
}

/// Settings of the pause menu's Picture row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Fit {
    /// As large as fits, in the game's own shape (its aspect ratio), black bars on the sides.
    #[default]
    Aspect,
    /// Whole multiples of the game's pixels, as large as fits: every pixel the same size.
    Integer,
    /// The whole screen.
    Full,
}

impl Fit {
    pub const ALL: [Fit; 3] = [Fit::Aspect, Fit::Integer, Fit::Full];

    pub fn name(self) -> &'static str {
        match self {
            Fit::Aspect => "Aspect",
            Fit::Integer => "Integer",
            Fit::Full => "Full",
        }
    }

    pub fn scale_mode(self) -> ScaleMode {
        match self {
            Fit::Aspect => ScaleMode::Aspect,
            Fit::Integer => ScaleMode::Integer,
            Fit::Full => ScaleMode::Full,
        }
    }

    pub fn step(self, dir: i32) -> Fit {
        let at = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as i32;
        Self::ALL[(at + dir).rem_euclid(3) as usize]
    }
}

/// Which look presets a system offers in the pause menu and built-in player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookScope {
    /// TV consoles and other non-handheld systems: Clean, Sharp, LCD, Scanlines.
    Standard,
    /// Game Boy and Game Boy Color handhelds: adds Pixel Transparency.
    Handheld,
    /// Game Boy Advance: adds LCD + GBA and Pixel Transparency (with warm GBA LCD colours).
    Gba,
}

impl LookScope {
    /// Maps a system id (`gb`, `gbc`, `gba`, `snes`, ...) to its supported look scope.
    pub fn of(system: &str) -> Self {
        let id = system.trim();
        match PtProfile::for_system(id) {
            PtProfile::Gba => Self::Gba,
            PtProfile::Gb if id.eq_ignore_ascii_case("pokemini") => Self::Standard,
            PtProfile::Gb | PtProfile::Gbc => Self::Handheld,
            PtProfile::Neutral => Self::Standard,
        }
    }
}

/// Settings of the pause menu's Look row, mapped onto [`CoreLook`] and optional warm GBA LCD colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PictureLook {
    #[default]
    Clean,
    Sharp,
    Lcd,
    /// LCD pixel grid combined with the warm Game Boy Advance LCD colour profile (offered on GBA).
    LcdGba,
    /// Reflective handheld LCD look with drop shadows, paper grain and Moire-free grid
    /// (inspired by PT-SkyWalker541 by SkyWalker541, MIT; offered on GB, GBC and GBA).
    PixelTransparency,
    Scanlines,
}

impl PictureLook {
    pub const STANDARD: [PictureLook; 4] = [PictureLook::Clean, PictureLook::Sharp, PictureLook::Lcd, PictureLook::Scanlines];
    pub const HANDHELD: [PictureLook; 5] = [
        PictureLook::Clean,
        PictureLook::Sharp,
        PictureLook::Lcd,
        PictureLook::PixelTransparency,
        PictureLook::Scanlines,
    ];
    pub const GBA: [PictureLook; 6] = [
        PictureLook::Clean,
        PictureLook::Sharp,
        PictureLook::Lcd,
        PictureLook::LcdGba,
        PictureLook::PixelTransparency,
        PictureLook::Scanlines,
    ];

    pub fn choices_for(scope: LookScope) -> &'static [PictureLook] {
        match scope {
            LookScope::Standard => &Self::STANDARD,
            LookScope::Handheld => &Self::HANDHELD,
            LookScope::Gba => &Self::GBA,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PictureLook::Clean => "Clean",
            PictureLook::Sharp => "Sharp",
            PictureLook::Lcd => "LCD",
            PictureLook::LcdGba => "LCD + GBA",
            PictureLook::PixelTransparency => "Pixel Transparency",
            PictureLook::Scanlines => "Scanlines",
        }
    }

    pub fn for_scope(self, scope: LookScope) -> PictureLook {
        match (scope, self) {
            (LookScope::Standard, PictureLook::LcdGba | PictureLook::PixelTransparency) => PictureLook::Lcd,
            (LookScope::Handheld, PictureLook::LcdGba) => PictureLook::Lcd,
            _ => self,
        }
    }

    pub fn for_system_id(self, system: &str) -> PictureLook {
        self.for_scope(LookScope::of(system))
    }

    pub fn step_for(self, dir: i32, scope: LookScope) -> PictureLook {
        let list = Self::choices_for(scope);
        let cur = self.for_scope(scope);
        let at = list.iter().position(|x| *x == cur).unwrap_or(0) as i32;
        list[(at + dir).rem_euclid(list.len() as i32) as usize]
    }

    pub fn core_look_for_system(self, system: &str, pt_strength: PtStrength) -> CoreLook {
        match self.for_system_id(system) {
            PictureLook::Clean => CoreLook::Clean,
            PictureLook::Sharp => CoreLook::Sharp,
            PictureLook::Lcd | PictureLook::LcdGba => CoreLook::Lcd,
            PictureLook::PixelTransparency => CoreLook::PixelTransparency(PtProfile::for_system(system), pt_strength),
            PictureLook::Scanlines => CoreLook::Scanlines,
        }
    }

    pub fn gba_lcd_colours_for_system(self, system: &str) -> bool {
        LookScope::of(system) == LookScope::Gba && matches!(self, PictureLook::LcdGba | PictureLook::PixelTransparency)
    }
}

/// Where the game's picture goes on a `pw` x `ph` screen: (x, y, w, h). `aspect`: the core's display aspect (0: its
/// pixels are square), for a frame already turned (`turned`: the shape is the other way round).
#[cfg(test)]
pub fn place(fit: Fit, src_w: usize, src_h: usize, aspect: f32, turned: bool, pw: usize, ph: usize) -> (usize, usize, usize, usize) {
    let (sw, sh) = (src_w.max(1), src_h.max(1));
    let shape = || {
        let mut a = if aspect > 0.01 { aspect as f64 } else { sw as f64 / sh as f64 };
        if turned && aspect > 0.01 {
            a = 1.0 / a;
        }
        a
    };
    let aspect_fit = || {
        let a = shape();
        let mut w = pw;
        let mut h = (pw as f64 / a).round() as usize;
        if h > ph {
            h = ph;
            w = ((ph as f64 * a).round() as usize).min(pw);
        }
        let (w, h) = (w.max(1), h.max(1));
        ((pw - w) / 2, (ph - h) / 2, w, h)
    };
    match fit {
        Fit::Full => (0, 0, pw, ph),
        Fit::Aspect => aspect_fit(),
        Fit::Integer => {
            let n = (pw / sw).min(ph / sh);
            if n == 0 {
                // Bigger than the screen: as large as fits instead.
                return aspect_fit();
            }
            let (w, h) = (sw * n, sh * n);
            ((pw - w) / 2, (ph - h) / 2, w, h)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_formats_come_out_as_the_same_colours() {
        // Pure red, green, blue and white in each format.
        assert_eq!(rgb565(0xf800), 0xff0000);
        assert_eq!(rgb565(0x07e0), 0x00ff00);
        assert_eq!(rgb565(0x001f), 0x0000ff);
        assert_eq!(rgb565(0xffff), 0xffffff);
        assert_eq!(rgb1555(0x7c00), 0xff0000);
        assert_eq!(rgb1555(0x03e0), 0x00ff00);
        assert_eq!(rgb1555(0x001f), 0x0000ff);
        assert_eq!(rgb1555(0x7fff), 0xffffff);
        let mut f = Frame::default();
        convert(&mut f, &[0x56, 0x34, 0x12, 0xff], 1, 1, 4, super::super::host::PIXEL_XRGB8888, 0);
        assert_eq!(f.px[0], 0x123456, "the X byte is dropped");
    }

    #[test]
    fn a_quarter_turn_counter_clockwise_puts_the_top_right_corner_at_the_top_left() {
        // 3 x 2 frame, XRGB8888: pixel value = its index.
        let mut bytes = Vec::new();
        for i in 0..6u32 {
            bytes.extend_from_slice(&i.to_le_bytes());
        }
        let mut f = Frame::default();
        convert(&mut f, &bytes, 3, 2, 12, super::super::host::PIXEL_XRGB8888, 1);
        assert_eq!((f.w, f.h), (2, 3));
        // The frame turned a quarter to the left: its right column (2, 5) is now the top row.
        assert_eq!(&f.px[..6], &[2, 5, 1, 4, 0, 3]);
    }

    #[test]
    fn places_for_a_gba_frame_on_both_screens() {
        // 240 x 160 (3:2).
        assert_eq!(place(Fit::Integer, 240, 160, 1.5, false, 750, 560), (15, 40, 720, 480));
        assert_eq!(place(Fit::Integer, 240, 160, 1.5, false, 640, 480), (80, 80, 480, 320));
        assert_eq!(place(Fit::Aspect, 240, 160, 1.5, false, 750, 560), (0, 30, 750, 500));
        assert_eq!(place(Fit::Aspect, 240, 160, 1.5, false, 640, 480), (0, 26, 640, 427));
        assert_eq!(place(Fit::Full, 240, 160, 1.5, false, 640, 480), (0, 0, 640, 480));
        // A 4:3 game on 4:3: the whole screen; a frame bigger than the screen in Integer: as large as fits.
        assert_eq!(place(Fit::Aspect, 320, 240, 4.0 / 3.0, false, 640, 480), (0, 0, 640, 480));
        assert_eq!(place(Fit::Integer, 800, 600, 4.0 / 3.0, false, 640, 480), (0, 0, 640, 480));
    }
}
