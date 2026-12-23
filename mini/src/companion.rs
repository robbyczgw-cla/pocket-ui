//! The companion on Home's shelf: a cat, a Jack Russell or a Maltese asleep on the board in the room after the books,
//! as the big pocket-ui's rooms keep one (Settings > Look & sound > Companion: Off, Cat, Jack Russell, Maltese).
//!
//! Small on purpose: one resting picture per animal (45 x 27, under 2 KB each in the program), decoded only when Home
//! paints it, scaled by whole pixels (2x on both screens) and kept once. No frames of its own: the shelf paints no
//! more often with a pet on it. Where the books fill the board the pet has no place that night and is not painted;
//! the Settings row says so ("where there is room").

use pocket_ui::cabinet_art::Pic;

/// The choice in Settings, saved as `"companion"` in `settings.json`. A file without it (or with a value this build
/// does not know) starts with the cat, as the big pocket-ui does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pet {
    #[default]
    Cat,
    JackRussell,
    Maltese,
    Off,
}

impl Pet {
    /// The Settings row's values in order (Left and Right step through them, round at the ends).
    pub const CHOICES: [Pet; 4] = [Pet::Off, Pet::Cat, Pet::JackRussell, Pet::Maltese];

    pub fn step(self, dir: i32) -> Pet {
        let n = Self::CHOICES.len() as i32;
        let at = Self::CHOICES.iter().position(|p| *p == self).unwrap_or(0) as i32;
        Self::CHOICES[(at + dir).rem_euclid(n) as usize]
    }

    /// The value's words (English; `words::t` gives the player's language).
    pub fn label(self) -> &'static str {
        match self {
            Pet::Cat => "Cat",
            Pet::JackRussell => "Jack Russell",
            Pet::Maltese => "Maltese",
            Pet::Off => "Off",
        }
    }

    /// The resting picture's PNG (`assets/media/props`, the big pocket-ui's own); `None` for Off.
    fn png(self) -> Option<&'static [u8]> {
        Some(match self {
            Pet::Cat => include_bytes!("../../assets/media/props/cat_sleep_tabby_0.png"),
            Pet::JackRussell => include_bytes!("../../assets/media/props/jack_russell_sleep_0.png"),
            Pet::Maltese => include_bytes!("../../assets/media/props/maltese_sleep_0.png"),
            Pet::Off => return None,
        })
    }
}

/// How many screen pixels one pixel of the picture takes: whole pixels only, 2 on the Flip's 750 x 560 and on the
/// Plus's 640 x 480 alike (1 below 400 lines).
pub fn scale_for(screen_h: i32) -> i32 {
    if screen_h >= 400 { 2 } else { 1 }
}

/// The picture of `pet` at `k` (each pixel a k x k block, no smoothing); `None` for Off.
pub fn picture(pet: Pet, k: i32) -> Option<Pic> {
    let s = pocket_ui::system_art::decode(pet.png()?)?;
    let k = k.max(1) as usize;
    let (w, h) = (s.w as usize, s.h as usize);
    let mut px = vec![0u32; w * k * h * k];
    for y in 0..h * k {
        let src = &s.px[(y / k) * w..(y / k + 1) * w];
        let row = &mut px[y * w * k..(y + 1) * w * k];
        for (x, p) in row.iter_mut().enumerate() {
            *p = src[x / k];
        }
    }
    Some(Pic::of((w * k) as i32, (h * k) as i32, px))
}

/// Where the pet lies on a board at `board` (its top) whose books end at `books_end` (their right edge, gap
/// included): at the board's right end `right`, its feet on the board. `None` when it would touch a book.
pub fn spot(pic_w: i32, pic_h: i32, books_end: i32, right: i32, board: i32, gap: i32) -> Option<(i32, i32)> {
    let x = right - pic_w;
    (x >= books_end + gap).then_some((x, board - pic_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_row_steps_off_cat_jack_russell_maltese_and_round_and_a_file_without_it_has_the_cat() {
        let mut seen = vec![Pet::Off];
        for _ in 0..4 {
            seen.push(seen.last().unwrap().step(1));
        }
        assert_eq!(seen, [Pet::Off, Pet::Cat, Pet::JackRussell, Pet::Maltese, Pet::Off]);
        assert_eq!(Pet::Off.step(-1), Pet::Maltese);
        for (pet, key) in [(Pet::JackRussell, "\"jack_russell\""), (Pet::Maltese, "\"maltese\""), (Pet::Off, "\"off\""), (Pet::Cat, "\"cat\"")] {
            assert_eq!(serde_json::to_string(&pet).unwrap(), key);
            assert_eq!(serde_json::from_str::<Pet>(key).unwrap(), pet);
        }
        assert_eq!(Pet::default(), Pet::Cat);
    }

    /// Every animal's picture comes whole-pixel: each source pixel a solid k x k block on both screens, the same size
    /// for all three (they share the cat's grid), and Off paints nothing.
    #[test]
    fn every_pet_is_painted_in_whole_pixels_at_the_same_size_and_off_is_nothing() {
        assert!(picture(Pet::Off, 2).is_none());
        for h in [480, 560] {
            let k = scale_for(h);
            assert_eq!(k, 2, "{h} lines");
            for pet in [Pet::Cat, Pet::JackRussell, Pet::Maltese] {
                let p = picture(pet, k).unwrap();
                assert_eq!((p.w, p.h), (90, 54), "{pet:?}");
                let solid = p.px.iter().filter(|q| *q >> 24 == 0xff).count();
                assert!(solid > p.px.len() / 3, "{pet:?}: an animal, not a few pixels ({solid})");
                for by in 0..p.h / k {
                    for bx in 0..p.w / k {
                        let first = p.px[((by * k) * p.w + bx * k) as usize];
                        for dy in 0..k {
                            for dx in 0..k {
                                assert_eq!(p.px[((by * k + dy) * p.w + bx * k + dx) as usize], first, "{pet:?}: block {bx},{by} is not one pixel");
                            }
                        }
                    }
                }
                // Its feet on the board: the lowest row holds the animal.
                let last = &p.px[((p.h - 1) * p.w) as usize..];
                assert!(last.iter().any(|q| *q >> 24 == 0xff), "{pet:?}: floats above the board");
            }
        }
    }

    #[test]
    fn the_pet_lies_at_the_boards_right_end_and_never_over_a_book() {
        assert_eq!(spot(90, 54, 300, 722, 450, 16), Some((632, 396)));
        assert_eq!(spot(90, 54, 616, 722, 450, 16), Some((632, 396)), "just room");
        assert_eq!(spot(90, 54, 617, 722, 450, 16), None, "a book in its place");
    }
}
