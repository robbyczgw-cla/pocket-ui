//! Box art read small: a cover is never decoded at full size when it is big. The shelf shows a front at most 330
//! pixels high (the game card), so a picture whose long side is more than `MAX_EDGE` is read at an integer fraction of
//! its size: a JPEG through the decoder's own DCT scaling (1/2, 1/4, 1/8), a PNG row by row into a box average, so
//! only one row of the original is ever in memory. A 1500 x 2100 cover from a scraper took ~25 MiB for a moment
//! (decoder buffer + pixels); read this way it takes well under 1 MiB. Covers of Allium's usual 250 px and the
//! libretro thumbnails' 512 px are read as before, pixel for pixel. An interlaced (Adam7) PNG comes in seven passes of
//! part rows, so it has no whole rows to average: a big one has no picture here (the game keeps its placeholder).

use std::path::Path;

use pocket_ui::image::Image;

/// The longest side a cover is decoded at (or the smallest fraction above it).
pub const MAX_EDGE: u32 = 512;

/// The integer step that brings `w` x `h` to at most `max_edge` on its long side (1: as it is).
pub fn step_for_max(w: u32, h: u32, max_edge: u32) -> u32 {
    w.max(h).div_ceil(max_edge.max(1)).max(1)
}

/// The integer step that brings `w` x `h` to at most `MAX_EDGE` on its long side (1: as it is).
#[cfg(test)]
pub fn step_for(w: u32, h: u32) -> u32 {
    step_for_max(w, h, MAX_EDGE)
}

/// A cover by its extension, small (see the module).
pub fn load(path: &Path) -> Option<Image> {
    load_with_max(path, MAX_EDGE)
}

/// The largest file read as a game's picture (a screenshot, a state's picture, the system's own shot). Such a picture
/// is a few hundred KiB at most; a bigger file is damaged or not a picture and is never read: no picture, no memory.
pub const MAX_PREVIEW_FILE_BYTES: u64 = 4 << 20;

/// A game's picture (see [`MAX_PREVIEW_FILE_BYTES`]), read small as a cover is; None for a file over the limit. The
/// limit holds for the read itself, not only for the size the file says it has: the file is opened once and read
/// through a reader that ends after the limit, so a file that grows, or one that is no plain file, is never read
/// further (a picture it cuts short is no picture).
pub fn load_preview(path: &Path) -> Option<Image> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_PREVIEW_FILE_BYTES {
        return None;
    }
    let source = std::io::BufReader::new(file.take(MAX_PREVIEW_FILE_BYTES));
    match extension(path).as_deref() {
        Some("png") => read_png(source, MAX_EDGE),
        Some("jpg" | "jpeg") => read_jpeg(source, MAX_EDGE),
        _ => None,
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// Loads a PNG or JPEG bounded so its decoded long side is at most `max_edge` (never allocating the full
/// source raster when larger than `max_edge`).
pub fn load_with_max(path: &Path, max_edge: u32) -> Option<Image> {
    match extension(path).as_deref() {
        Some("png") => load_png(path, max_edge),
        Some("jpg" | "jpeg") => read_jpeg(std::io::BufReader::new(std::fs::File::open(path).ok()?), max_edge),
        _ => None,
    }
}

fn load_png(path: &Path, max_edge: u32) -> Option<Image> {
    let (w, h) = pocket_ui::image::png_size(path)?;
    if step_for_max(w, h, max_edge) == 1 {
        return pocket_ui::image::load_png(path);
    }
    read_png(std::io::BufReader::new(std::fs::File::open(path).ok()?), max_edge)
}

/// A PNG from `source`, its long side at most `max_edge` (an integer fraction, box averaged; 1: pixel for pixel).
/// None unless every row arrives whole: an interlaced picture (its passes are part rows, and putting them together
/// takes the full raster), one cut short, or a damaged one.
fn read_png<R: std::io::Read>(source: R, max_edge: u32) -> Option<Image> {
    let mut reader = pocket_ui::image::png_reader(source)?;
    let (w, h) = (reader.info().width, reader.info().height);
    if reader.info().interlaced {
        return None;
    }
    let k = step_for_max(w, h, max_edge);
    let (ct, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight {
        return None;
    }
    let ch = match ct {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => return None,
    };
    let (ow, oh) = (w / k, h / k);
    if ow == 0 || oh == 0 {
        return None;
    }
    // One output row's sums (r, g, b, count), filled by k source rows, then written out.
    let mut acc = vec![[0u32; 4]; ow as usize];
    let mut px = Vec::with_capacity((ow * oh) as usize);
    for y in 0..h {
        let row = reader.next_row().ok()??;
        let data = row.data();
        if data.len() != w as usize * ch {
            return None;
        }
        if y / k < oh {
            for (ox, a) in acc.iter_mut().enumerate() {
                for sx in ox as u32 * k..(ox as u32 + 1) * k {
                    let p = &data[sx as usize * ch..sx as usize * ch + ch];
                    // As pocket-ui's own reader: transparent parts on black, without hardware division.
                    let (r, g, b, al) = match ch {
                        4 => (p[0], p[1], p[2], p[3]),
                        3 => (p[0], p[1], p[2], 255),
                        2 => (p[0], p[0], p[0], p[1]),
                        _ => (p[0], p[0], p[0], 255),
                    };
                    if al == 255 {
                        a[0] += r as u32;
                        a[1] += g as u32;
                        a[2] += b as u32;
                    } else if al != 0 {
                        let s = |c: u8| {
                            let x = c as u32 * al as u32;
                            (x + 1 + (x >> 8)) >> 8
                        };
                        a[0] += s(r);
                        a[1] += s(g);
                        a[2] += s(b);
                    }
                    a[3] += 1;
                }
            }
        }
        if (y + 1) % k == 0 {
            for a in acc.iter_mut() {
                let n = a[3].max(1);
                px.push((a[0] / n) << 16 | (a[1] / n) << 8 | a[2] / n);
                *a = [0; 4];
            }
        }
    }
    (px.len() == (ow * oh) as usize).then_some(Image { w: ow, h: oh, px })
}

fn read_jpeg<R: std::io::Read>(source: R, max_edge: u32) -> Option<Image> {
    let max_edge = max_edge.max(1);
    let mut d = jpeg_decoder::Decoder::new(source);
    d.read_info().ok()?;
    let info = d.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    if !pocket_ui::image::size_ok(w, h) {
        return None;
    }
    // The DCT's own scaling (1/2, 1/4, 1/8): the strongest that still leaves the long side at least max_edge.
    let s = [8u32, 4, 2].into_iter().find(|s| w.max(h) / s >= max_edge).unwrap_or(1);
    if s > 1 {
        let _ = d.scale((w / s).max(1) as u16, (h / s).max(1) as u16).ok()?;
    }
    let data = d.decode().ok()?;
    let info = d.info()?;
    let px: Vec<u32> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data.chunks_exact(3).map(|p| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().map(|g| (*g as u32) * 0x010101).collect(),
        _ => return None,
    };
    let img = Image { w: info.width as u32, h: info.height as u32, px };
    // The rest down to max_edge by a box average.
    Some(if img.w.max(img.h) > max_edge {
        let (fw, fh) = img.fit(max_edge as i32, max_edge as i32);
        img.resized(fw, fh)
    } else {
        img
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path, w: u32, h: u32, rgba: bool) {
        let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut e = png::Encoder::new(f, w, h);
        e.set_color(if rgba { png::ColorType::Rgba } else { png::ColorType::Rgb });
        e.set_depth(png::BitDepth::Eight);
        let mut wr = e.write_header().unwrap();
        let ch = if rgba { 4 } else { 3 };
        // Left half red, right half blue; opaque.
        let data: Vec<u8> = (0..h).flat_map(|_| (0..w).flat_map(move |x| if x < w / 2 { [255u8, 0, 0, 255] } else { [0, 0, 255, 255] }.into_iter().take(ch))).collect();
        wr.write_image_data(&data).unwrap();
    }

    #[test]
    fn a_huge_png_is_read_small_a_normal_one_as_it_is() {
        let dir = std::env::temp_dir().join(format!("mini-cover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.png");
        png(&big, 1500, 2100, true);
        let img = load(&big).unwrap();
        assert_eq!((img.w, img.h), (300, 420), "1500 x 2100 read at a fifth");
        assert_eq!(img.px[0], 0xff0000);
        assert_eq!(img.px[299], 0x0000ff);
        let small = dir.join("small.png");
        png(&small, 250, 350, false);
        let a = load(&small).unwrap();
        let b = pocket_ui::image::load_png(&small).unwrap();
        assert_eq!((a.w, a.h, a.px == b.px), (250, 350, true), "a 250 px cover pixel for pixel");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The test picture's colour at (x, y): a gradient both ways, so a part row in the wrong place shows.
    fn pattern(x: u32, y: u32) -> [u8; 3] {
        [(x * 255 / 800) as u8, (y * 255 / 800) as u8, 64]
    }

    /// An RGB PNG of [`pattern`], plain or interlaced (the encoder writes no interlaced ones), its image data cut to
    /// `keep` percent of its rows (100: whole).
    fn pattern_png(path: &Path, w: u32, h: u32, interlaced: bool, keep: usize) {
        // Adam7's passes: first column and row, then the steps between them.
        let passes: &[(u32, u32, u32, u32)] = if interlaced {
            &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
        } else {
            &[(0, 0, 1, 1)]
        };
        let mut raw = Vec::new();
        for &(x0, y0, dx, dy) in passes {
            if x0 >= w {
                continue;
            }
            for y in (y0..h).step_by(dy as usize) {
                raw.push(0);
                raw.extend((x0..w).step_by(dx as usize).flat_map(|x| pattern(x, y)));
            }
        }
        raw.truncate(raw.len() * keep / 100);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8; 4], data: &[u8]| {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [&kind[..], data].concat();
            out.extend(&body);
            out.extend(crc32fast::hash(&body).to_be_bytes());
        };
        let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
        head.extend([8, 2, 0, 0, interlaced as u8]);
        chunk(b"IHDR", &head);
        chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6));
        chunk(b"IEND", &[]);
        std::fs::write(path, out).unwrap();
    }

    fn neighbour(cover: &Path) -> crate::preload::Job {
        let item = crate::art::Item {
            system: "gba".into(),
            title: "Game".into(),
            path: cover.with_extension("gba"),
            cover: Some(cover.to_path_buf()),
            spine: None,
            sealed: false,
            stickers: Default::default(),
            patina: Default::default(),
        };
        crate::preload::Job { item, front_k: 1.0, spine_k: 1.0, label_w: 100, label_h: 100, need_front: true, need_spine: false, need_colours: false }
    }

    /// Covers and pictures the player put on the card, as a shelf's neighbours: an interlaced or cut-off one is a
    /// placeholder, time after time, and the covers after it still arrive.
    #[test]
    fn an_interlaced_or_cut_off_png_is_a_placeholder_and_the_next_cover_still_loads() {
        let dir = std::env::temp_dir().join(format!("mini-interlaced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, side: u32, interlaced: bool, keep: usize| {
            let p = dir.join(name);
            pattern_png(&p, side, side, interlaced, keep);
            p
        };
        let plain = file("plain.png", 800, false, 100);
        let adam7 = file("adam7.png", 800, true, 100);
        let cut = file("cut.png", 800, false, 60);
        let small_adam7 = file("small.png", 200, true, 100);
        for p in [&adam7, &small_adam7] {
            // A real interlaced picture: the full decoder puts it together.
            let img = pocket_ui::image::load_png(p).unwrap();
            let want = |x: u32, y: u32| pattern(x, y).iter().fold(0, |v, c| v << 8 | *c as u32);
            assert!((0..img.h).all(|y| (0..img.w).all(|x| img.px[(y * img.w + x) as usize] == want(x, y))));
        }

        let mut preloader = crate::preload::Preloader::new();
        let mut shown = |cover: &Path| {
            preloader.set_targets(vec![neighbour(cover)]);
            preloader.settle(10_000);
            let mut ready = preloader.drain();
            assert_eq!(ready.len(), 1, "{}: the neighbour is answered", cover.display());
            ready.remove(0).fitted
        };
        for _ in 0..2 {
            assert!(shown(&adam7).is_none(), "an interlaced cover: the placeholder");
            assert!(shown(&cut).is_none(), "a cut-off cover: the placeholder");
        }
        let img = shown(&plain).expect("a plain cover after them");
        assert_eq!((img.w, img.h), (100, 100));
        for (x, y) in [(2u32, 2u32), (97, 2), (2, 97), (97, 97), (50, 25)] {
            let (got, want) = (img.px[(y * 100 + x) as usize], pattern(x * 8 + 4, y * 8 + 4));
            for (i, w) in want.into_iter().enumerate() {
                let g = (got >> (16 - 8 * i)) as u8;
                assert!(g.abs_diff(w) <= 4, "({x}, {y}): {got:06x}, wanted {want:?}");
            }
        }

        // A small interlaced cover still reads whole; as a game's picture it is a placeholder like the big one.
        assert!(load(&small_adam7).is_some_and(|i| (i.w, i.h) == (200, 200)));
        assert!(load_preview(&small_adam7).is_none());
        assert!(load_preview(&adam7).is_none());
        assert!(load_preview(&cut).is_none());
        assert!(load_preview(&plain).is_some_and(|i| (i.w, i.h) == (400, 400)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_huge_jpeg_is_read_small() {
        let dir = std::env::temp_dir().join(format!("mini-coverj-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.png");
        png(&p, 1500, 2100, false);
        let j = dir.join("big.jpg");
        // ImageMagick makes the JPEG; without it this test only says so.
        if !std::process::Command::new("convert").arg(&p).arg(&j).status().is_ok_and(|s| s.success()) {
            eprintln!("no ImageMagick: JPEG scaling not checked");
            return;
        }
        let img = load(&j).unwrap();
        assert!(img.w.max(img.h) <= MAX_EDGE, "{} x {}", img.w, img.h);
        assert_eq!(img.w.max(img.h), MAX_EDGE, "{} x {}", img.w, img.h);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A picture file over the limit is never read (a damaged or huge file costs no memory); one at the limit is.
    /// (Revert-proof: without the size check the padded PNG reads as a picture.)
    #[test]
    fn a_preview_over_the_size_limit_is_not_read() {
        let dir = std::env::temp_dir().join(format!("mini-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("shot.png");
        png(&p, 320, 240, false);
        assert!(load_preview(&p).is_some(), "a usual screenshot reads");
        // The same picture with bytes after its end: the decoder would still read it, the size says no.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, &vec![0u8; MAX_PREVIEW_FILE_BYTES as usize]).unwrap();
        drop(f);
        assert!(load(&p).is_some(), "the decoder alone takes it");
        assert!(load_preview(&p).is_none(), "over the limit: not read");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The limit holds for the bytes read, not only for the size a file says it has: a picture that comes through a
    /// pipe (size 0) is read up to the limit and no further, so one that needs more is no picture, while a small one
    /// still reads. (Revert-proof: without the reader that ends at the limit the big picture reads whole.)
    #[cfg(unix)]
    #[test]
    fn a_preview_is_never_read_past_the_limit() {
        let dir = std::env::temp_dir().join(format!("mini-preview-pipe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Noise does not pack: this PNG is more than the limit on its own, not padded after its end.
        let (w, h) = (1400u32, 1400u32);
        let mut seed = 0x2545_f491u32;
        let noise: Vec<u8> = (0..w * h * 3)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut big = Vec::new();
        {
            let mut e = png::Encoder::new(&mut big, w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&noise).unwrap();
        }
        assert!(big.len() as u64 > MAX_PREVIEW_FILE_BYTES, "{} bytes", big.len());
        let small_path = dir.join("small.png");
        png(&small_path, 320, 240, false);
        let small = std::fs::read(&small_path).unwrap();
        let through_pipe = |bytes: Vec<u8>| {
            let fifo = dir.join("shot.png");
            let _ = std::fs::remove_file(&fifo);
            assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
            let to = fifo.clone();
            let writer = std::thread::spawn(move || {
                let mut f = std::fs::OpenOptions::new().write(true).open(&to).unwrap();
                // The reader may stop early: the rest is refused, which is the point.
                let _ = std::io::Write::write_all(&mut f, &bytes);
            });
            let got = load_preview(&fifo);
            writer.join().unwrap();
            got
        };
        assert!(through_pipe(small).is_some_and(|i| (i.w, i.h) == (320, 240)), "a usual picture reads through a pipe");
        assert!(through_pipe(big).is_none(), "a picture that needs more than the limit is not read");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_step() {
        assert_eq!(step_for(250, 350), 1);
        assert_eq!(step_for(512, 512), 1);
        assert_eq!(step_for(513, 400), 2);
        assert_eq!(step_for(1500, 2100), 5);
    }

    #[test]
    fn division_free_rgba_premultiply_matches_integer_division_for_all_bytes() {
        for c in 0u32..=255 {
            for a in 0u32..=255 {
                let exact = (c * a) / 255;
                let fast = if a == 255 {
                    c
                } else if a == 0 {
                    0
                } else {
                    let x = c * a;
                    (x + 1 + (x >> 8)) >> 8
                };
                assert_eq!(fast, exact, "mismatch for c={c}, a={a}");
            }
        }
    }
}
