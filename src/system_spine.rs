//! A console's logo on the spine of its system's book: which picture a system has, and that picture made to fit.
//!
//! * **Two places, never mixed.** The player's own `system-spines/<key>.png` always wins and nothing here writes it. What
//!   ScreenScraper sent is kept unchanged as `system-spines/cache/<key>.png`; `<data>/screenscraper/system-spines.tsv` says
//!   which kind and region it is and its checksum, and only a file that matches its line is shown. Both folders are
//!   where the artwork is (`media_place`).
//! * **A system by the name it is shown under** ([`key`]): Mega Drive and Genesis are one id at ScreenScraper and two
//!   logos, so are `msx2` and `msx2+`. No alias is resolved before the file name and the regions ([`regions`]).
//! * **[`load`] reads and decodes: a worker's job.** [`render`] only computes and may run in any thread that paints.
//! * **A logo in one colour is a stencil** ([`Source::Monochrome`]): its alpha is the shape, its colour is the ink that
//!   reads best on the spine ([`ink`]). A few of these files carry stray colour at their edges, which must not show.
//!
//! No file, an unreadable one or an empty picture is `None`: the caller paints the system's name as before.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::cabinet_art::Pic;
use crate::palette::contrast;

/// The folder of the player's own logos, among the artwork (`media_place::folders`).
pub const FOLDER: &str = "system-spines";
/// Inside it: the logos ScreenScraper sent, as they came.
pub(crate) const CACHE: &str = "cache";
/// `<data>/screenscraper/system-spines.tsv`: `key  kind  region  sha256`, a line per file in [`CACHE`].
const RECORDS: &str = "screenscraper/system-spines.tsv";
/// The largest logo file that is read or downloaded.
pub const MAX_FILE: u64 = 2 << 20;

/// The two inks of a logo: the ones the spines' titles are printed in.
const LIGHT: u32 = 0xf2eee6;
const DARK: u32 = 0x1a1714;

/// From this alpha on a pixel belongs to the logo's shape.
const VISIBLE: u32 = 16;
/// From this alpha on a pixel's colour counts for how a coloured logo reads.
const SOLID: u32 = 32;
/// Room left on each side of the spine, in percent of its width and height.
const MARGIN: i32 = 9;
/// The least contrast at which a coloured logo keeps its own colours (WCAG 2, graphics).
const READABLE: f64 = 3.0;
/// The largest spine [`render`] makes, a side.
const MAX_SPINE: i32 = 8192;

/// Where a logo came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The player's own picture.
    User,
    /// ScreenScraper's `logo-monochrome`: a stencil whatever colours its pixels carry.
    Monochrome,
    /// ScreenScraper's `wheel`: the logo in its colours.
    Wheel,
}

impl Source {
    /// ScreenScraper's media type; None for the player's own.
    pub fn media(self) -> Option<&'static str> {
        match self {
            Source::User => None,
            Source::Monochrome => Some("logo-monochrome"),
            Source::Wheel => Some("wheel"),
        }
    }

    fn from_media(media: &str) -> Option<Source> {
        [Source::Monochrome, Source::Wheel].into_iter().find(|s| s.media() == Some(media))
    }
}

/// How large a picture may be, checked on the file's header before its pixels get any memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limits {
    /// What every picture in the program keeps to (`image::size_ok`).
    Main,
    /// pocket-ui mini: at most 1024 pixels a side and 1 MiB of pixels.
    Mini,
}

impl Limits {
    fn fits(self, w: u32, h: u32) -> bool {
        match self {
            Limits::Main => crate::image::size_ok(w, h),
            Limits::Mini => w > 0 && h > 0 && w <= 1024 && h <= 1024 && w as u64 * h as u64 * 4 <= 1 << 20,
        }
    }
}

/// A logo as its file has it: lying, untrimmed, straight alpha.
#[derive(Clone)]
pub struct Logo {
    pub source: Source,
    pub pic: Pic,
}

/// The file name of `system`'s logo, from the name its shelf is shown under (`region_pairs::current`, else the system's
/// own). None for a name that is no plain file name: a character is refused, never dropped, so that no two systems
/// share a file.
pub fn key(system: &str) -> Option<String> {
    let ok = !system.is_empty() && system.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'));
    ok.then(|| system.to_ascii_lowercase())
}

/// ScreenScraper's regions for `key`'s logo, best first: the one whose logo has the name the console is shown under.
pub fn regions(key: &str) -> &'static [&'static str] {
    match key {
        "genesis" | "tg16" | "odyssey2" | "segacd" | "tg16cd" | "snes-us" => &["us", "wor", "eu", "jp"],
        "famicom" | "fc" | "sfc" | "megacdjp" | "megadrivejp" | "megadrive-japan" | "sufami" => &["jp", "wor", "us", "eu"],
        "videopac" | "megacd" => &["wor", "eu", "us", "jp"],
        // It has none for Europe.
        "megadrive" => &["wor", "us", "jp"],
        _ => &["wor", "us", "eu", "jp"],
    }
}

/// Systems ScreenScraper would answer with another one's logo (it files every arcade set under MAME): they keep their
/// printed name unless the player has a picture.
pub fn borrows_a_logo(key: &str) -> bool {
    matches!(key, "fbneo" | "fbn" | "arcade")
}

fn root(data_dir: &Path) -> PathBuf {
    crate::media_place::dir(data_dir).join(FOLDER)
}

/// The player's own logo of `key`, whether or not there is one.
pub fn own_path(data_dir: &Path, key: &str) -> PathBuf {
    root(data_dir).join(format!("{key}.png"))
}

/// The logo ScreenScraper sent for `key`, whether or not there is one.
pub fn cache_path(data_dir: &Path, key: &str) -> PathBuf {
    root(data_dir).join(CACHE).join(format!("{key}.png"))
}

/// Something of the player's is at [`own_path`], readable or not: nothing is asked for or shown in its place.
pub fn own_there(data_dir: &Path, key: &str) -> bool {
    match std::fs::symlink_metadata(own_path(data_dir, key)) {
        Ok(_) => true,
        // Below the stand-in of a card that is out there is nothing either (`media_place::dir`).
        Err(e) => e.kind() != io::ErrorKind::NotFound && e.raw_os_error() != Some(libc::ENOTDIR),
    }
}

/// The logo of `key` (see [`key`]): the player's own, else with `show_cached` the one ScreenScraper sent. Reads the card.
pub fn load(data_dir: &Path, key: &str, show_cached: bool, limits: Limits) -> Option<Logo> {
    let key = self::key(key)?;
    if own_there(data_dir, &key) {
        let pic = decode(&read(&own_path(data_dir, &key))?, limits)?;
        return Some(Logo { source: Source::User, pic });
    }
    if show_cached { cached(data_dir, &key, limits) } else { None }
}

/// The logo ScreenScraper sent for `key`, if it is the very file that was checked when it came.
pub fn cached(data_dir: &Path, key: &str, limits: Limits) -> Option<Logo> {
    if borrows_a_logo(key) {
        return None;
    }
    let record = records(data_dir).remove(key)?;
    let bytes = read(&cache_path(data_dir, key))?;
    if crate::fsutil::sha256_hex(&bytes) != record.sha256 {
        return None;
    }
    Some(Logo { source: record.source, pic: decode(&bytes, limits)? })
}

/// A regular file's bytes, never through a link.
fn read(path: &Path) -> Option<Vec<u8>> {
    let file = crate::background_io::open_regular_until(path, true, || false).ok()??;
    crate::background_io::read_bounded(file, MAX_FILE).ok()?
}

/// A PNG with something to see in it, decoded whole.
pub fn decode(png: &[u8], limits: Limits) -> Option<Pic> {
    let img = crate::image::read_png_argb(png, |w, h| limits.fits(w, h))?;
    let pic = Pic::of(img.w as i32, img.h as i32, img.px);
    bounds(&pic).is_some().then_some(pic)
}

/// Whether what ScreenScraper sent as `source` can be shown: not a picture with nothing in it, one over `limits`, or a
/// stencil without holes, which is a plain block. None for a file that is no whole picture.
pub fn usable(png: &[u8], source: Source, limits: Limits) -> Option<bool> {
    let mut over = false;
    let img = crate::image::read_png_argb(png, |w, h| {
        over = !limits.fits(w, h);
        !over
    });
    if over {
        return Some(false);
    }
    let pic = img.map(|i| Pic::of(i.w as i32, i.h as i32, i.px))?;
    Some(bounds(&pic).is_some_and(|b| source != Source::Monochrome || shaped(&pic, b)))
}

// ---- what is in the cache ----------------------------------------------------------------------------------------

struct Record {
    source: Source,
    region: String,
    sha256: String,
}

/// One writer of the records at a time.
static WRITING: Mutex<()> = Mutex::new(());

/// The records on the card; a line that can't be read is a logo that is not there.
fn records(data_dir: &Path) -> BTreeMap<String, Record> {
    let Ok(text) = std::fs::read_to_string(data_dir.join(RECORDS)) else { return BTreeMap::new() };
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (k, media, region, sha256) = (f.next()?, f.next()?, f.next()?, f.next()?);
            let ok = key(k).as_deref() == Some(k) && f.next().is_none();
            let source = Source::from_media(media).filter(|_| ok)?;
            Some((k.to_string(), Record { source, region: region.to_string(), sha256: sha256.to_string() }))
        })
        .collect()
}

/// The folder ScreenScraper's logos go to, made if needed; an error where a link or a file is in the way or the card is out.
pub fn cache_folder(data_dir: &Path) -> io::Result<PathBuf> {
    let media = crate::media_place::dir(data_dir);
    std::fs::create_dir_all(&media)?;
    let root = media.join(FOLDER);
    let cache = root.join(CACHE);
    for dir in [&root, &cache] {
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(io::Error::other(format!("{} is not a folder", dir.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(dir)?,
            Err(e) => return Err(e),
        }
    }
    Ok(cache)
}

/// Keeps `png` as ScreenScraper's logo of `key`: the whole file first, then its record. Cut off in between, the file
/// doesn't count and is fetched again.
pub fn keep(data_dir: &Path, key: &str, source: Source, region: &str, png: &[u8]) -> io::Result<()> {
    if source == Source::User {
        // The player's own logos are never written.
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    cache_folder(data_dir)?;
    crate::fsutil::write_atomic(&cache_path(data_dir, key), png)?;
    let mut all = records(data_dir);
    all.insert(key.to_string(), Record { source, region: region.to_string(), sha256: crate::fsutil::sha256_hex(png) });
    let line = |(k, r): (&String, &Record)| Some(format!("{k}\t{}\t{}\t{}\n", r.source.media()?, r.region, r.sha256));
    let text: String = all.iter().filter_map(line).collect();
    crate::fsutil::write_atomic(&data_dir.join(RECORDS), text.as_bytes())
}

// ---- pixels ------------------------------------------------------------------------------------------------------

/// The ink that reads better on `bg`, of the light and the dark one the spines are printed with.
pub fn ink(bg: u32) -> u32 {
    let bg = bg & 0xff_ffff;
    if contrast(LIGHT, bg) >= contrast(DARK, bg) { LIGHT } else { DARK }
}

fn channels(p: u32) -> [u32; 3] {
    [p >> 16 & 0xff, p >> 8 & 0xff, p & 0xff]
}

/// The logo inside its picture, (x, y, width, height): many files touch their edges, others have wide borders.
fn bounds(pic: &Pic) -> Option<(usize, usize, usize, usize)> {
    let w = usize::try_from(pic.w).ok().filter(|w| *w > 0)?;
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, usize::MAX, 0);
    for (y, row) in pic.px.chunks_exact(w).enumerate() {
        let Some(first) = row.iter().position(|p| p >> 24 >= VISIBLE) else { continue };
        let last = row.iter().rposition(|p| p >> 24 >= VISIBLE).unwrap_or(first);
        (x0, x1) = (x0.min(first), x1.max(last));
        (y0, y1) = (y0.min(y), y);
    }
    (y0 != usize::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// At least a fiftieth of the logo's own box is see-through.
fn shaped(pic: &Pic, (x, y, w, h): (usize, usize, usize, usize)) -> bool {
    let rows = pic.px.chunks_exact(pic.w as usize).skip(y).take(h);
    let clear: usize = rows.map(|row| row[x..x + w].iter().filter(|p| *p >> 24 < VISIBLE).count()).sum();
    clear * 50 >= w * h
}

/// Whether the player's picture is a black stencil, as ScreenScraper's one-colour logos are: see-through around the
/// logo, dark and without colour. Colour is the distance between a pixel's channels, not its saturation: a
/// near-black pixel's saturation is 1 for a rounding error.
fn black_stencil(pic: &Pic) -> bool {
    let clear = pic.px.iter().filter(|p| *p >> 24 == 0).count();
    if clear * 50 < pic.px.len() {
        return false;
    }
    let (mut luma, mut chroma, mut n) = (0f64, 0f64, 0f64);
    for &p in pic.px.iter().filter(|p| *p >> 24 >= VISIBLE) {
        let [r, g, b] = channels(p);
        luma += 0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64;
        chroma += (r.max(g).max(b) - r.min(g).min(b)) as f64;
        n += 1.0;
    }
    n > 0.0 && luma / n / 255.0 <= 0.05 && chroma / n / 255.0 <= 0.05
}

/// A coloured logo's mean colour, of the pixels solid enough to be read.
fn mean_colour(pic: &Pic) -> Option<u32> {
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for &p in pic.px.iter().filter(|p| *p >> 24 >= SOLID) {
        for (s, c) in sum.iter_mut().zip(channels(p)) {
            *s += c as u64;
        }
        n += 1;
    }
    let mean = |s: u64| ((s + n / 2) / n) as u32;
    (n > 0).then(|| mean(sum[0]) << 16 | mean(sum[1]) << 8 | mean(sum[2]))
}

/// The one colour the logo is printed in on `bg`; None: its own colours.
fn tint(logo: &Logo, bg: u32) -> Option<u32> {
    let stencil = match logo.source {
        Source::Monochrome => true,
        Source::User if black_stencil(&logo.pic) => true,
        // Colours that melt into the spine: the shape in ink instead.
        Source::User | Source::Wheel => mean_colour(&logo.pic).is_none_or(|c| contrast(c, bg & 0xff_ffff) < READABLE),
    };
    stencil.then(|| ink(bg))
}

/// The source pixels each of `n` pixels covers along a side of `len`, with how much of each: the first one's index and the
/// weights. Smaller, the exact share; larger, a blend of the two nearest.
fn shares(len: usize, n: usize) -> Vec<(usize, Vec<f32>)> {
    let step = len as f32 / n as f32;
    (0..n)
        .map(|i| {
            let (mid, half) = ((i as f32 + 0.5) * step, step.max(1.0) / 2.0);
            let (a, b) = ((mid - half).max(0.0), (mid + half).min(len as f32));
            let first = (a as usize).min(len - 1);
            let end = (b.ceil() as usize).clamp(first + 1, len);
            (first, (first..end).map(|s| (b.min(s as f32 + 1.0) - a.max(s as f32)).max(0.0)).collect())
        })
        .collect()
}

/// `logo` standing on a spine of `w` x `h` in the colour `bg`, see-through around it: cut to its shape, turned a quarter
/// clockwise (read top to bottom, as the titles are), as large as fits inside [`MARGIN`] with its proportions kept, in
/// the middle. None for a size nothing fits in and for an empty picture.
pub fn render(logo: &Logo, w: i32, h: i32, bg: u32) -> Option<Pic> {
    if !(1..=MAX_SPINE).contains(&w) || !(1..=MAX_SPINE).contains(&h) {
        return None;
    }
    let src = &logo.pic;
    let (x0, y0, long, thick) = bounds(src)?;
    let room = |side: i32| side - 2 * ((side * MARGIN + 99) / 100);
    let (room_w, room_h) = (room(w), room(h));
    if room_w < 1 || room_h < 1 {
        return None;
    }
    let scale = (room_w as f32 / thick as f32).min(room_h as f32 / long as f32);
    let size = |side: usize, room: i32| ((side as f32 * scale).round() as i32).clamp(1, room);
    let (dw, dh) = (size(thick, room_w), size(long, room_h));
    let (left, top) = ((w - dw) / 2, (h - dh) / 2);
    let ink = tint(logo, bg);
    // Down the spine runs the logo's length; across it its height, the top of the letters at the right.
    let (along, across) = (shares(long, dh as usize), shares(thick, dw as usize));
    let mut px = vec![0u32; (w * h) as usize];
    for (dy, (sx, wx)) in along.iter().enumerate() {
        for (dx, (sy, wy)) in across.iter().rev().enumerate() {
            let (mut rgb, mut alpha, mut area) = ([0f32; 3], 0f32, 0f32);
            for (j, share_y) in wy.iter().enumerate() {
                let row = (y0 + sy + j) * src.w as usize + x0 + sx;
                for (&p, share_x) in src.px[row..row + wx.len()].iter().zip(wx) {
                    let share = share_x * share_y;
                    let a = share * (p >> 24) as f32;
                    area += share;
                    alpha += a;
                    if ink.is_none() {
                        for (s, c) in rgb.iter_mut().zip(channels(p)) {
                            *s += a * c as f32;
                        }
                    }
                }
            }
            let a = (alpha / area.max(f32::MIN_POSITIVE)).round().min(255.0) as u32;
            if a == 0 {
                continue;
            }
            let colour = ink.unwrap_or_else(|| rgb.iter().fold(0, |c, s| c << 8 | (s / alpha).round().min(255.0) as u32));
            px[(top as usize + dy) * w as usize + left as usize + dx] = a << 24 | colour;
        }
    }
    Some(Pic::of(w, h, px))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const DARK_SPINE: u32 = 0x1f1f22;
    const LIGHT_SPINE: u32 = 0xe6e1d6;

    fn picture(w: i32, h: i32, at: impl Fn(i32, i32) -> u32) -> Pic {
        Pic::of(w, h, (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect())
    }

    fn png(pic: &Pic) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, pic.w as u32, pic.h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let rgba: Vec<u8> = pic.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        out
    }

    fn logo(source: Source, pic: Pic) -> Logo {
        Logo { source, pic }
    }

    /// Two bars with a gap, inside a wide clear border: `colour` at full alpha.
    fn bars(w: i32, h: i32, (x, y, bw, bh): (i32, i32, i32, i32), colour: u32) -> Pic {
        picture(w, h, move |px, py| {
            let inside = (x..x + bw).contains(&px) && (y..y + bh).contains(&py);
            let gap = (x + bw / 3..x + bw * 2 / 3).contains(&px) && (y + bh / 4..y + bh * 3 / 4).contains(&py);
            if inside && !gap { 0xff00_0000 | colour } else { 0 }
        })
    }

    fn visible(p: &Pic) -> impl Iterator<Item = u32> + '_ {
        p.px.iter().copied().filter(|p| p >> 24 > 0)
    }

    fn box_of(p: &Pic) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = bounds(p).expect("something to see");
        (x as i32, y as i32, w as i32, h as i32)
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_name_is_a_plain_file_name_or_nothing_and_no_two_systems_share_one() {
        assert_eq!(key("MSX2+").as_deref(), Some("msx2+"));
        assert_ne!(key("msx2"), key("msx2+"));
        assert_eq!(key("sg-1000").as_deref(), Some("sg-1000"));
        for bad in ["", "..", "a/b", "../snes", "snes.png", "sn es", "snes\0", "süfami", "a\tb"] {
            assert_eq!(key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn each_console_asks_first_where_its_own_name_is_on_the_logo() {
        for k in ["genesis", "tg16", "odyssey2", "segacd", "tg16cd", "snes-us"] {
            assert_eq!(regions(k), ["us", "wor", "eu", "jp"], "{k}");
        }
        for k in ["famicom", "fc", "sfc", "megacdjp", "megadrivejp", "megadrive-japan", "sufami"] {
            assert_eq!(regions(k), ["jp", "wor", "us", "eu"], "{k}");
        }
        assert_eq!(regions("videopac"), ["wor", "eu", "us", "jp"]);
        assert_eq!(regions("megacd"), ["wor", "eu", "us", "jp"]);
        assert_eq!(regions("megadrive"), ["wor", "us", "jp"]);
        assert_eq!(regions("snes"), ["wor", "us", "eu", "jp"]);
    }

    /// The Sega 32X's file carries reddish pixels, the 3DS's near-black ones: the spine shows one ink and the file's alpha.
    #[test]
    fn a_one_colour_logo_is_a_stencil_whatever_colour_its_pixels_carry() {
        let stray = picture(200, 60, |x, y| match (x / 20 + y / 20) % 3 {
            0 => 0,
            1 => 0xff73_475b,
            _ => 0x80bc_b174,
        });
        for (bg, want) in [(DARK_SPINE, LIGHT), (LIGHT_SPINE, DARK)] {
            let spine = render(&logo(Source::Monochrome, stray.clone()), 60, 200, bg).unwrap();
            assert!(visible(&spine).count() > 500);
            assert!(visible(&spine).all(|p| p & 0xff_ffff == want), "one ink on {bg:06x}");
        }
        // The alpha itself comes through: solid and half-solid parts are both there.
        let spine = render(&logo(Source::Monochrome, stray), 60, 200, DARK_SPINE).unwrap();
        assert!(visible(&spine).any(|p| p >> 24 == 255) && visible(&spine).any(|p| p >> 24 == 0x80));
    }

    /// Left end to the top, the letters' top to the right.
    #[test]
    fn a_logo_stands_a_quarter_turned_clockwise() {
        // Red at the left end, blue at the right end, green along the top edge.
        let pic = picture(300, 100, |x, y| {
            if y < 20 { 0xff00_ff00 } else if x < 60 { 0xffff_0000 } else if x >= 240 { 0xff00_00ff } else { 0 }
        });
        let spine = render(&logo(Source::Wheel, pic), 100, 300, 0xffffff).unwrap();
        let (x, y, w, h) = box_of(&spine);
        let at = |x: i32, y: i32| spine.px[(y * spine.w + x) as usize];
        assert_eq!(at(x + 2, y + 2), 0xffff_0000, "the left end is at the top");
        assert_eq!(at(x + 2, y + h - 3), 0xff00_00ff, "the right end is at the bottom");
        assert_eq!(at(x + w - 3, y + h / 2), 0xff00_ff00, "the top edge is at the right");
        assert_eq!(at(x + 2, y + h / 2) >> 24, 0, "the clear middle stays clear");
    }

    /// The SuperGrafx's file is 600x301, many logos touch their picture's edges and others float in it: only the logo's own
    /// shape counts.
    #[test]
    fn the_logo_is_cut_to_its_shape_and_keeps_nine_percent_free_on_every_side() {
        let floating = render(&logo(Source::Monochrome, bars(600, 301, (200, 100, 240, 60), 0)), 100, 400, DARK_SPINE).unwrap();
        let touching = render(&logo(Source::Monochrome, bars(240, 60, (0, 0, 240, 60), 0)), 100, 400, DARK_SPINE).unwrap();
        assert_eq!(floating.px, touching.px, "the border in the file changes nothing");
        assert_eq!((floating.w, floating.h), (100, 400));
        assert_eq!(box_of(&floating), (9, 36, 82, 328), "4:1 fills the room inside the margins");
        // A square one is as wide as the spine lets it, in the middle.
        let square = render(&logo(Source::Monochrome, bars(600, 301, (100, 50, 200, 200), 0)), 100, 400, DARK_SPINE).unwrap();
        assert_eq!(box_of(&square), (9, 159, 82, 82));
        // The narrowest spine there is.
        let (x, y, w, h) = box_of(&render(&logo(Source::Monochrome, bars(600, 300, (0, 100, 600, 73), 0)), 17, 115, DARK_SPINE).unwrap());
        assert!(x >= 2 && x + w <= 15 && y >= 11 && y + h <= 104, "{:?}", (x, y, w, h));
        assert!(w >= 11, "a very wide logo is still {w} pixels high");
    }

    #[test]
    fn a_faint_haze_around_a_logo_is_not_its_shape() {
        let pic = picture(400, 200, |x, y| if (150..250).contains(&x) && (80..120).contains(&y) { 0xff00_0000 } else { 15 << 24 });
        assert_eq!(bounds(&pic), Some((150, 80, 100, 40)));
        let edge = picture(400, 200, |x, _| if x == 10 { 16 << 24 } else { 0 });
        assert_eq!(bounds(&edge), Some((10, 0, 1, 200)));
    }

    /// Thin lines get thinner, not broken up; a half-covered pixel is half there; a clear pixel's colour never bleeds in.
    #[test]
    fn scaling_down_weighs_every_pixel_by_its_area_and_alpha() {
        // One solid line in four, the pixels between them clear but bright green underneath.
        let lines = picture(400, 400, |_, y| if y % 4 == 0 || y == 399 { 0xffd0_2020 } else { 0x0000_ff00 });
        let spine = render(&logo(Source::Wheel, lines), 122, 122, 0xffffff).unwrap();
        for p in visible(&spine) {
            let [r, g, b] = channels(p);
            assert!((r as i32 - 0xd0).abs() <= 1 && (g as i32 - 0x20).abs() <= 1 && (b as i32 - 0x20).abs() <= 1, "{p:08x}");
        }
        let (x, y, w, h) = box_of(&spine);
        assert_eq!((w, h), (100, 100));
        let inner: Vec<u32> = (y + 2..y + h - 2).flat_map(|r| (x + 2..x + w - 2).map(move |c| (c, r))).map(|(c, r)| spine.px[(r * spine.w + c) as usize] >> 24).collect();
        assert!(inner.iter().all(|a| a.abs_diff(64) <= 1), "a quarter covered everywhere: {:?}", &inner[..8]);
    }

    #[test]
    fn the_ink_is_the_one_that_reads_better_on_the_spine() {
        // The Nintendo DS's, Mega Drive's, PC-98's, PlayStation's and Wii's middle tones: light ink stays under 4:1 there.
        for bg in [0x84888d, 0x9e832c, 0x877f6c, 0x747a81, 0x457f9f] {
            let spine = render(&logo(Source::Monochrome, bars(600, 300, (0, 0, 600, 300), 0)), 60, 240, bg).unwrap();
            let shown = visible(&spine).next().unwrap() & 0xff_ffff;
            assert_eq!(shown, DARK, "{bg:06x}");
            assert!(contrast(shown, bg) > 4.0, "{bg:06x}: {:.2}", contrast(shown, bg));
        }
        assert!(contrast(ink(0x84888d), 0x84888d) >= 4.99);
        for bg in 0..=255u32 {
            let bg = bg * 0x010101;
            assert!(contrast(ink(bg), bg) >= contrast(LIGHT, bg).max(contrast(DARK, bg)), "{bg:06x}");
        }
    }

    /// The player's own black logo is recognised though its near-black pixels are "saturated" (the 3DS's file: 2,0,0).
    #[test]
    fn a_players_black_logo_takes_the_ink_and_a_coloured_one_keeps_its_colours() {
        let near_black = logo(Source::User, bars(600, 300, (20, 20, 560, 200), 0x020000));
        // On a mid grey black itself reads at 3:1 and more, so only knowing the stencil makes it light or dark ink.
        for (bg, want) in [(DARK_SPINE, LIGHT), (LIGHT_SPINE, DARK), (0x84888d, DARK)] {
            let spine = render(&near_black, 60, 240, bg).unwrap();
            assert!(visible(&spine).all(|p| p & 0xff_ffff == want), "{bg:06x}");
        }
        let yellow = logo(Source::User, bars(600, 300, (20, 20, 560, 200), 0xffcc00));
        let spine = render(&yellow, 60, 240, DARK_SPINE).unwrap();
        assert!(visible(&spine).all(|p| p & 0xff_ffff == 0xffcc00), "readable: its own yellow");
        // Dark but clearly coloured, on a light spine: a navy logo stays navy.
        let navy = logo(Source::User, bars(600, 300, (20, 20, 560, 200), 0x000060));
        assert!(visible(&render(&navy, 60, 240, LIGHT_SPINE).unwrap()).all(|p| p & 0xff_ffff == 0x000060));
        // Dark grey is no black stencil: where it reads it stays grey.
        let grey = logo(Source::User, bars(600, 300, (20, 20, 560, 200), 0x303030));
        assert!(visible(&render(&grey, 60, 240, LIGHT_SPINE).unwrap()).all(|p| p & 0xff_ffff == 0x303030));
    }

    #[test]
    fn colours_that_melt_into_the_spine_become_ink() {
        for source in [Source::User, Source::Wheel] {
            let blue = logo(source, bars(600, 300, (20, 20, 560, 200), 0x203070));
            assert!(visible(&render(&blue, 60, 240, DARK_SPINE).unwrap()).all(|p| p & 0xff_ffff == LIGHT), "{source:?}");
            assert!(visible(&render(&blue, 60, 240, LIGHT_SPINE).unwrap()).all(|p| p & 0xff_ffff == 0x203070), "{source:?}");
        }
        // Under 3:1 there is no exception, not for a picture without a clear pixel either; from 3:1 on it keeps its colours.
        for source in [Source::User, Source::Wheel] {
            let full = |a: u32, b: u32| logo(source, picture(300, 100, move |x, _| if x < 150 { 0xff00_0000 | a } else { 0xff00_0000 | b }));
            let close = full(0x8e9297, 0x9a9ea3);
            assert!(contrast(mean_colour(&close.pic).unwrap(), 0x84888d) < 1.3);
            let spine = render(&close, 60, 240, 0x84888d).unwrap();
            assert!(visible(&spine).count() > 500 && visible(&spine).all(|p| p == 0xff00_0000 | DARK), "{source:?}");
            let reads = render(&full(0xf0e060, 0xe0f060), 60, 240, DARK_SPINE).unwrap();
            assert!(visible(&reads).any(|p| p & 0xff_ffff == 0xf0e060) && visible(&reads).any(|p| p & 0xff_ffff == 0xe0f060), "{source:?}");
        }
    }

    #[test]
    fn a_size_nothing_fits_in_and_an_empty_picture_give_nothing() {
        let some = logo(Source::Monochrome, bars(60, 30, (0, 0, 60, 30), 0));
        for (w, h) in [(0, 100), (100, 0), (-4, 100), (1, 1), (2, 100), (i32::MAX, i32::MAX)] {
            assert!(render(&some, w, h, 0).is_none(), "{w}x{h}");
        }
        assert!(render(&some, 3, 3, 0).is_some());
        assert!(render(&logo(Source::Monochrome, picture(60, 30, |_, _| 0x0f00_0000)), 60, 240, 0).is_none());
        assert!(render(&logo(Source::User, Pic::of(0, 0, Vec::new())), 60, 240, 0).is_none());
    }

    #[test]
    fn mini_refuses_a_large_picture_by_its_header() {
        let ok = png(&bars(1024, 256, (0, 0, 500, 200), 0));
        assert!(decode(&ok, Limits::Mini).is_some(), "exactly 1 MiB of pixels");
        for (w, h) in [(1024, 257), (1025, 10), (10, 1025)] {
            let big = png(&bars(w, h, (0, 0, w.min(9), h.min(9)), 0));
            assert!(decode(&big, Limits::Mini).is_none(), "{w}x{h}");
            assert!(decode(&big, Limits::Main).is_some(), "{w}x{h}");
        }
        // A header that claims a huge picture, with nothing behind it: refused in both, no memory taken for it.
        let mut claims = png(&bars(16, 16, (0, 0, 16, 16), 0));
        claims[16..24].copy_from_slice(&[0, 0, 0x40, 0, 0, 0, 0x40, 0]);
        let sum = crc32fast::hash(&claims[12..29]);
        claims[29..33].copy_from_slice(&sum.to_be_bytes());
        assert!(decode(&claims, Limits::Main).is_none() && decode(&claims, Limits::Mini).is_none());
    }

    #[test]
    fn the_players_logo_comes_before_screenscrapers_and_stays_when_those_are_hidden() {
        let dir = TestDir::new("system-spine-load");
        let sent = png(&bars(60, 30, (0, 0, 60, 30), 0));
        let own = png(&bars(80, 30, (0, 0, 80, 30), 0xffcc00));
        let load = |shown| load(&dir, "SNES", shown, Limits::Main);
        assert!(load(true).is_none(), "nothing there: the printed name");
        keep(&dir, "snes", Source::Monochrome, "wor", &sent).unwrap();
        assert_eq!(std::fs::read(dir.join("system-spines/cache/snes.png")).unwrap(), sent, "kept as it came");
        assert!(load(true).is_some_and(|l| l.source == Source::Monochrome && l.pic.w == 60));
        assert!(load(false).is_none(), "Real spines off hides what was downloaded");
        put(&dir.join("system-spines/snes.png"), &own);
        for shown in [true, false] {
            assert!(load(shown).is_some_and(|l| l.source == Source::User && l.pic.w == 80));
        }
        keep(&dir, "snes", Source::Wheel, "us", &sent).unwrap();
        assert_eq!(std::fs::read(dir.join("system-spines/snes.png")).unwrap(), own, "the player's file is never written");
        std::fs::remove_file(dir.join("system-spines/snes.png")).unwrap();
        assert!(load(true).is_some_and(|l| l.source == Source::Wheel), "gone again: the downloaded one");
    }

    #[test]
    fn a_file_that_cannot_be_trusted_shows_nothing() {
        let dir = TestDir::new("system-spine-bad");
        let good = png(&bars(60, 30, (0, 0, 60, 30), 0));
        let own = dir.join("system-spines/gba.png");
        let shows = || load(&dir, "gba", true, Limits::Main).is_some();
        // The player's: broken, cut, empty, far too large, a folder, a link. Never replaced by the downloaded one.
        keep(&dir, "gba", Source::Monochrome, "wor", &good).unwrap();
        let mut large = good.clone();
        large.resize(MAX_FILE as usize + 1, 0);
        for bad in [&b"no picture"[..], &good[..good.len() / 2], &b""[..], &png(&picture(60, 30, |_, _| 0))[..], &large[..]] {
            put(&own, bad);
            assert!(!shows());
        }
        std::fs::remove_file(&own).unwrap();
        std::fs::create_dir(&own).unwrap();
        assert!(!shows());
        std::fs::remove_dir(&own).unwrap();
        put(&dir.join("elsewhere.png"), &good);
        std::os::unix::fs::symlink(dir.join("elsewhere.png"), &own).unwrap();
        assert!(!shows());
        std::fs::remove_file(&own).unwrap();
        assert!(shows());
        // ScreenScraper's: only the very file that was checked, and never one without a record.
        put(&dir.join("system-spines/cache/gba.png"), &png(&bars(61, 30, (0, 0, 61, 30), 0)));
        assert!(!shows(), "another file under its name");
        put(&dir.join("system-spines/cache/gb.png"), &good);
        assert!(load(&dir, "gb", true, Limits::Main).is_none(), "no record");
        // MAME's logo never stands on another arcade shelf.
        for k in ["fbneo", "fbn", "arcade", "mame"] {
            keep(&dir, k, Source::Monochrome, "wor", &good).unwrap();
            assert_eq!(load(&dir, k, true, Limits::Main).is_some(), k == "mame", "{k}");
            put(&dir.join(format!("system-spines/{k}.png")), &good);
            assert!(load(&dir, k, true, Limits::Main).is_some_and(|l| l.source == Source::User), "{k}: the player's own shows");
        }
    }

    /// The records cut, flipped, empty or missing: no panic, and a logo either is the checked one or doesn't show.
    #[test]
    fn file_source_rule_system_spine_records() {
        let dir = TestDir::new("system-spine-faults");
        let good = png(&bars(60, 30, (0, 0, 60, 30), 0));
        for k in ["gba", "msx2", "msx2+"] {
            keep(&dir, k, Source::Monochrome, "wor", &good).unwrap();
        }
        let seed = std::fs::read(dir.join(RECORDS)).unwrap();
        for (label, bytes) in crate::file_faults::faults(&seed) {
            let _ = std::fs::remove_file(dir.join(RECORDS));
            if let Some(b) = &bytes {
                std::fs::write(dir.join(RECORDS), b).unwrap();
            }
            let shown = ["gba", "msx2", "msx2+"].map(|k| load(&dir, k, true, Limits::Main).is_some());
            match label.as_str() {
                "valid" => assert_eq!(shown, [true; 3]),
                "missing" | "empty" | "encoding" => assert_eq!(shown, [false; 3], "{label}"),
                _ => {}
            }
            // Whatever was there, a new logo is kept and shows.
            keep(&dir, "snes", Source::Wheel, "us", &good).unwrap();
            assert!(load(&dir, "snes", true, Limits::Main).is_some(), "{label}");
        }
    }
}
