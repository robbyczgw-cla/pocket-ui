//! Software pictures retained by the Android player, including the bootstrap run before playback.
use pocket_ui::{image::Image, libretro::Frame};
use std::sync::Arc;
use std::path::Path;

/// A held moment and its matching picture, for both the session start and periodic Earlier captures.
pub(super) fn moment(path: &Path, bytes: &[u8], image: Option<&Image>) -> Result<(), String> {
    let preview = pocket_ui::slots::preview_path(path);
    match std::fs::remove_file(&preview) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    pocket_ui::state_file::write(path, bytes).map_err(|e| e.to_string())?;
    if let Some(image) = image { png(&preview, image)?; }
    Ok(())
}

pub(super) fn image(frame: Frame) -> Arc<Image> {
    image_ref(&frame)
}

pub(super) fn image_ref(frame: &Frame) -> Arc<Image> {
    let rgb = frame.to_rgb();
    Arc::new(Image {
        w: frame.width,
        h: frame.height,
        px: rgb.chunks_exact(3).map(|p| (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2])).collect(),
    })
}

pub(super) fn startup(initial: Option<Frame>, resumed: Option<Frame>) -> Option<Arc<Image>> {
    // The timing/geometry bootstrap is already a real video delivery. A core may
    // duplicate that picture forever; prefer a newer post-resume picture when supplied.
    resumed.or(initial).map(image)
}

pub(super) fn png(path: &Path, image: &Image) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    pocket_ui::fsutil::write_atomic(path, &encode(image)?).map_err(|e| e.to_string())
}

pub(super) fn encode(image: &Image) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.w, image.h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let rgb: Vec<u8> = image.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        writer.write_image_data(&rgb).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

/// A DS boot can clear both panels to white and then black. A solid clear
/// (even a different one on each half) has no picture yet. Ignore row padding
/// and unused XRGB bits, which can vary across a single clear.
fn has_picture(frame: &Frame) -> bool {
    use pocket_ui::libretro::{PIXEL_XRGB8888, PIXEL_0RGB1555};
    let (bytes, mask) = match frame.format {
        PIXEL_XRGB8888 => (4, 0x00ff_ffff),
        PIXEL_0RGB1555 => (2, 0x7fff),
        _ => (2, 0xffff),
    };
    let mut first = None;
    for (y, row) in frame.data.chunks(frame.pitch.max(1)).take(frame.height as usize).enumerate() {
        if y * 2 == frame.height as usize { first = None; }
        let row = &row[..row.len().min(frame.width as usize * bytes)];
        for p in row.chunks_exact(bytes) {
            let rgb = if bytes == 4 {
                u32::from_le_bytes([p[0], p[1], p[2], p[3]])
            } else {
                u16::from_le_bytes([p[0], p[1]]) as u32
            } & mask;
            if *first.get_or_insert(rgb) != rgb { return true; }
        }
    }
    false
}

/// The game's own box art for the start view (`launch_start::cover`).
pub(super) fn launch_cover(places: &[(std::path::PathBuf, std::path::PathBuf)], system: &str, max: i32) -> Option<Image> {
    pocket_ui::launch_start::cover(places, system, max)
}

/// Retain the start view only through the initial blank software frames.
/// Never mask a later fade, the pause menu, a resumed game or a shared GPU texture.
#[derive(Default)]
pub(super) struct Opening {
    since: Option<std::time::Instant>,
    size: Option<(u32, u32)>,
    finished: bool,
    /// The game's box art (`launch_cover`), decoded once for every size the view is painted at.
    cover: Option<Image>,
}

impl Opening {
    pub(super) fn with_cover(cover: Option<Image>) -> Self {
        Self { cover, ..Self::default() }
    }

    pub(super) fn waiting(&mut self, now: std::time::Instant, frame: Option<&Frame>, bypass: bool) -> bool {
        if self.finished { return false; }
        let elapsed = now.saturating_duration_since(*self.since.get_or_insert(now));
        if bypass || elapsed.as_secs() >= 20 || frame.is_some_and(has_picture) {
            self.finished = true;
            #[cfg(target_os = "android")]
            log::info!("player start view released after {elapsed:?}, bypass={bypass}");
        }
        !self.finished
    }

    /// The game's cover, large and centred, with its title and "Starting" under it; without a cover the title alone
    /// (`launch_start`, the same view the Handheld view fades into while this window opens). Render once per surface
    /// size at panel resolution. This buffer belongs to the overlay, never to a save or a preview.
    pub(super) fn paint(&mut self, pixels: &mut Vec<u32>, text: &mut pocket_ui::text::Text, size: (u32, u32), title: &str) -> bool {
        if self.size == Some(size) { return false; }
        self.size = Some(size);
        *pixels = pocket_ui::launch_start::render(text, size, self.cover.as_ref(), title);
        true
    }
}
