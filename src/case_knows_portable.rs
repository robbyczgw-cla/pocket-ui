//! "The case knows where you are" for more Game Boy Advance and DS classics (`case_knows::read_with_card` calls these).
//! As there: the game's own checks first, then only values the game can have, else nothing. Each is a plain count, a
//! level or a stage, so the box's back shows the generic card (`ProgressCard::from_progress`).
//!
//! Where the layouts come from (facts only, no code taken): the header of `case_knows`.

use crate::case_knows::{bits_lsb, folded_u16le, golden_sun_name, named_pokemon, pick, print, sum_u32le, u16le, u32le, Counted, Goal, Memory, Part, Progress, Stage};

/// Pokémon Mystery Dungeon: Explorers of Sky (USA and Europe share the layout): the game's save at 0 and again at
/// 0xC800, 0xB65C bytes: the sum of its 32-bit words from 4 at 0, "POKE_DUN_SORA" at 4 and the version word the game
/// itself compares at 0x24; the second copy only when the first one fails. The exploration team from bit 0x83D9 * 8 + 1:
/// four records of 546 bits (bit 0 in use, bit 4 the leader, the level 7 bits from bit 5, the name 10 bytes from bit
/// 466). The team's name at 0x994E (10 bytes). The team of a special episode is a block of its own and never read.
pub(crate) fn explorers_of_sky(s: &[u8]) -> Option<Progress> {
    const SIZE: usize = 0xB65C;
    const TEAM: usize = 0x83D9 * 8 + 1;
    const RECORD: usize = 546;
    let copy = |at: usize| -> Option<&[u8]> {
        let c = s.get(at..at + SIZE)?;
        (c[4..].starts_with(b"POKE_DUN_SORA") && u32le(c, 0x24) == 0x0901_1416 && sum_u32le(&c[4..])? == u32le(c, 0)).then_some(c)
    };
    let c = copy(0).or_else(|| copy(0xC800))?;
    let mut leaders = (0..4).map(|i| TEAM + RECORD * i).filter(|at| bits_lsb(c, *at, 1) == Some(1) && bits_lsb(c, at + 4, 1) == Some(1));
    let (Some(at), None) = (leaders.next(), leaders.next()) else { return None };
    let (name, level) = named_pokemon(c, at + 5, at + 466)?;
    let team = golden_sun_name(&c[0x994E..0x9958]).map(Part::Team);
    Some(Progress::Tally { parts: [Some(Part::Lead(name, level)), team, None], meter: None, clock: None })
}

/// Sonic Rush (USA, Europe): "sonic_rush_" at 0, then ten copies of 0x320 bytes from 0, two and two alike: CRC-32 of the
/// bytes from 0x10 at 0x0C, how often it was saved at 0x10, the last ending at 0x15 bit 4, per hero the stages opened
/// (16 bits) and the lives (Sonic 0x18 and 0x1A, Blaze 0x70 and 0x72), the emeralds' bits at 0x1B. Chosen as the game
/// does: of each pair the first good copy, else the second one's count all the same; the pair with the highest count,
/// the first of equals. Pair p is written every fifth save, from count p on.
pub(crate) fn sonic_rush(s: &[u8]) -> Option<Progress> {
    const COPY: usize = 0x320;
    if !s.starts_with(b"sonic_rush_\0") || s.len() < 10 * COPY {
        return None;
    }
    let copy = |i: usize| &s[i * COPY..(i + 1) * COPY];
    let good = |i: usize| Some(copy(i)).filter(|c| crc32fast::hash(&c[0x10..]) == u32le(c, 0x0C));
    let mut newest = (0, 0, None);
    for pair in 0..5 {
        let read = good(2 * pair).or_else(|| good(2 * pair + 1));
        let count = u32le(read.unwrap_or(copy(2 * pair + 1)), 0x10);
        if pair == 0 || count > newest.1 {
            newest = (pair as u32, count, read);
        }
    }
    let (pair, count, Some(c)) = newest else { return None };
    if count.checked_sub(pair)? % 5 != 0 {
        return None;
    }
    let (sonic, blaze, ending, emeralds) = (u16le(c, 0x18), u16le(c, 0x70), c[0x15] & 0x10 != 0, c[0x1B]);
    if sonic > 26 || c[0x1A] > 99 || blaze > 28 || c[0x72] > 99 || emeralds > 0x7F {
        return None;
    }
    if sonic == 0 && blaze == 0 && emeralds == 0 && !ending {
        return None;
    }
    let got = emeralds.count_ones() as u16;
    let parts = [Some(Part::Of(Goal::Emeralds, got, 7)), ending.then_some(Part::Stage(Stage::Cleared)), None];
    Some(Progress::Tally { parts, meter: Some((got, 7)), clock: None })
}

/// The Chaos Emeralds a Sonic Advance game keeps in a byte, one bit each; the eighth is another mark.
fn emeralds_in(byte: u8) -> u16 {
    (byte & 0x7F).count_ones() as u16
}

/// Flash sectors a Sonic Advance game writes its save to in turn.
const SECTORS: usize = 10;

fn sector(s: &[u8], i: usize) -> &[u8] {
    &s[i * 0x1000..(i + 1) * 0x1000]
}

/// Whether the sum of a sector's 32-bit words before `sum_at` is the one there.
fn sector_sum_good(sector: &[u8], sum_at: usize) -> bool {
    sum_u32le(&sector[..sum_at]) == Some(u32le(sector, sum_at))
}

/// The hero who came furthest and how far (the first of equals), from each hero's own progress value; None when one of
/// the values is none the game has.
fn furthest(heroes: &[&'static str], values: impl Iterator<Item = u16>, stage: impl Fn(usize, u16) -> Option<Stage>) -> Option<(usize, u16, Part, Part)> {
    let mut best: Option<(usize, u16, Stage)> = None;
    for (i, value) in values.enumerate().take(heroes.len()) {
        let at = stage(i, value)?;
        if best.is_none_or(|(_, most, _)| value > most) {
            best = Some((i, value, at));
        }
    }
    best.map(|(i, value, at)| (i, value, Part::Hero(heroes[i]), Part::Stage(at)))
}

/// Sonic Advance (USA, Europe): 64 KiB flash, ten sectors of 0x1000 bytes written in turn, each "PIRO" with the sum of
/// its words at 0x42C. The game erases the sector after the one it writes, so the newest is the last good one of the
/// unbroken run from sector 0, or from 1 when 0 is the erased one. Per hero 16 bits from 8 on (Sonic, Tails, Knuckles,
/// Amy): two acts a zone, 0xC the Final Zone, 0xD its end, and for Sonic 0xE the Moon Zone, 0xF its end. The emeralds'
/// bits at 0x1D.
pub(crate) fn sonic_advance(s: &[u8]) -> Option<Progress> {
    const SUM: usize = 0x42C;
    if s.len() < SECTORS * 0x1000 {
        return None;
    }
    let marked = |i: &usize| sector(s, *i).starts_with(b"PIRO");
    let first = if marked(&0) { 0 } else { 1 };
    let c = (first..SECTORS).take_while(marked).map(|i| sector(s, i)).filter(|c| sector_sum_good(c, SUM)).last()?;
    let (_, value, hero, stage) = furthest(&["Sonic", "Tails", "Knuckles", "Amy"], (0..4).map(|i| u16le(c, 8 + 2 * i)), |i, value| match value {
        0..=0xB => Some(Stage::Zone(value as u8 / 2 + 1)),
        0xC => Some(Stage::FinalZone),
        0xD => Some(Stage::Cleared),
        0xE if i == 0 => Some(Stage::MoonZone),
        0xF if i == 0 => Some(Stage::Cleared),
        _ => None,
    })?;
    let got = emeralds_in(c[0x1D]);
    if value == 0 && got == 0 {
        return None;
    }
    let parts = [Some(hero), Some(stage), Some(Part::Of(Goal::Emeralds, got, 7))];
    Some(Progress::Tally { parts, meter: Some((got, 7)), clock: None })
}

/// Sonic Advance 2 (USA, Europe): ten sectors as Sonic Advance, each "MGGE", a count of saves at 4 and the sum of its
/// words at 0x374. The newest as the game finds it: the highest count, the first of equals; once a count of 0 says the
/// numbers have started over, the highest met before one past 0xFFFF; with a wrong sum the sector before it, after 0
/// the last. Per hero one byte from 0x1F (Sonic, Cream, Tails, Knuckles, Amy): three steps in zone 1, four in 2 to 7, two
/// in the Final Zone, then its end and the bonus zone's. The emeralds' bits per hero from 0x24, bit 7 another mark.
pub(crate) fn sonic_advance_2(s: &[u8]) -> Option<Progress> {
    const SUM: usize = 0x374;
    if s.len() < SECTORS * 0x1000 {
        return None;
    }
    let marked = |i: usize| sector(s, i).starts_with(b"MGGE");
    let count = |i: usize| u32le(sector(s, i), 4);
    let (mut newest, mut most, mut least) = (0, 0, u32::MAX);
    for i in (0..SECTORS).filter(|i| marked(*i)) {
        if count(i) > most {
            (newest, most) = (i, count(i));
        }
        least = least.min(count(i));
    }
    if least == 0 {
        most = 0;
        for i in 0..SECTORS {
            if most <= 0xFFFF && count(i) > most {
                (newest, most) = (i, count(i));
            }
        }
    }
    let at = (0..SECTORS).map(|back| (newest + SECTORS - back) % SECTORS).find(|i| sector_sum_good(sector(s, *i), SUM))?;
    if !marked(at) {
        return None;
    }
    let c = sector(s, at);
    let (i, value, hero, stage) = furthest(&["Sonic", "Cream", "Tails", "Knuckles", "Amy"], c[0x1F..0x24].iter().map(|b| *b as u16), |_, value| match value {
        0..=0x1A => Some(Stage::Zone((value as u8 + 1) / 4 + 1)),
        0x1B | 0x1C => Some(Stage::FinalZone),
        0x1D | 0x1E => Some(Stage::Cleared),
        _ => None,
    })?;
    let got = emeralds_in(c[0x24 + i]);
    if value == 0 && got == 0 {
        return None;
    }
    let parts = [Some(hero), Some(stage), Some(Part::Of(Goal::Emeralds, got, 7))];
    Some(Progress::Tally { parts, meter: Some((got, 7)), clock: None })
}

/// Sonic Advance 3 (USA, Europe): ten sectors as Sonic Advance 2, each "LNTG", a count at 4 and the sum of its words at
/// 0x368; the good one with the highest count. How the game goes on once the counts start over isn't known, so a save
/// that holds both ends of the numbers says nothing. The zones opened for all heroes together at 0x1A (1 to 7, 8 the
/// Final Zone, 9 its end), the emeralds' bits at 0x3C. A new game has zone 1 open already: that alone says nothing.
pub(crate) fn sonic_advance_3(s: &[u8]) -> Option<Progress> {
    const SUM: usize = 0x368;
    if s.len() < SECTORS * 0x1000 {
        return None;
    }
    let good = || (0..SECTORS).map(|i| sector(s, i)).filter(|c| c.starts_with(b"LNTG") && sector_sum_good(c, SUM));
    let count = |c: &[u8]| u32le(c, 4);
    if good().any(|c| count(c) <= 0xFFFF) && good().any(|c| count(c) >= 0xFFFF_0000) {
        return None;
    }
    let c = good().reduce(|best, c| if count(c) > count(best) { c } else { best })?;
    let stage = match c[0x1A] {
        zone @ 1..=7 => Stage::Zone(zone),
        8 => Stage::FinalZone,
        9 => Stage::Cleared,
        _ => return None,
    };
    let got = emeralds_in(c[0x3C]);
    if stage == Stage::Zone(1) && got == 0 {
        return None;
    }
    let parts = [Some(Part::Stage(stage)), Some(Part::Of(Goal::Emeralds, got, 7)), None];
    Some(Progress::Tally { parts, meter: Some((got, 7)), clock: None })
}

/// Wario Land 4 (USA, Europe): "AGBWarioLand" at 0x0C, the game's own block 0x08 to 0x40 with its sum at 0 (from
/// 0xFFFFFFFF) and the complement at 4. Two files 0x400 apart, 0x100 to 0x2E0 with sum and complement at 0x110 and 0x114,
/// each with a copy 0x200 on that the game loads when the first is damaged. A file's first word is its mark, zeroed when
/// it is deleted (the sum is left as it was): such a file is empty, whatever its copy still holds. Per level 4 bytes from
/// 0x124, 0x18 a passage: bit 4 the level's CD (levels 0 to 3 of the four middle passages), bit 5 of level 4 the boss.
pub(crate) fn wario_land_4(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const FILE: usize = 0x1E0;
    if s.len() < 0x700 + FILE || &s[0x0C..0x18] != b"AGBWarioLand" {
        return (None, Memory::default());
    }
    let checked = |sum: Option<u32>, at: usize| sum.is_some_and(|sum| u32le(s, at) == sum.wrapping_sub(1) && u32le(s, at + 4) == !sum.wrapping_sub(1));
    if !checked(sum_u32le(&s[0x08..0x40]), 0) {
        return (None, Memory::default());
    }
    let copy = |at: usize| -> Option<&[u8]> {
        let c = &s[at..at + FILE];
        let own = u32le(c, 0x10).wrapping_add(u32le(c, 0x14));
        (u32le(c, 0) != 0 && checked(sum_u32le(c).map(|sum| sum.wrapping_sub(own)), at + 0x10)).then_some(c)
    };
    let file = |i: usize| -> Option<&[u8]> {
        let at = 0x100 + 0x400 * i;
        if u32le(s, at) == 0 {
            return None;
        }
        copy(at).or_else(|| copy(at + 0x200))
    };
    let valid: Vec<(usize, u32)> = (0..2).filter_map(|i| file(i).map(|f| (i, print(f)))).collect();
    let memory = pick(&valid, 2, before);
    let Some(f) = memory.current.and_then(file) else { return (None, memory) };
    let level = |passage: usize, level: usize| f[0x24 + 0x18 * passage + 4 * level];
    let bosses = (0..6).filter(|p| level(*p, 4) & 0x20 != 0).count() as u16;
    let discs = (0..16).filter(|n| level(1 + n / 4, n % 4) & 0x10 != 0).count() as u16;
    let parts = [Some(Part::Of(Goal::Bosses, bosses, 6)), Some(Part::Of(Goal::Cds, discs, 16)), None];
    (Some(Progress::Tally { parts, meter: Some((bosses, 6)), clock: None }), memory)
}

/// Kingdom Hearts: Chain of Memories: every block opens with 24 letters of the game's own, the last two its version (USA
/// 12, Europe 13), and its 16-bit words with their sum at 0x18 add up to 0xFFFF. The header at 0x10 and again at 0x50
/// (0x40 bytes) says per file the level and the seconds as the file screen shows them. Sora's two files are 0xF14 bytes,
/// Riku's two 0x418, each with a copy right after it: level at 0x30, seconds at 0xB0, the same as the header's. The game
/// doesn't say which file was played last: the one that changed. Only a file that passes every check counts as one, so
/// that a damaged file never stands in the way of a good one.
pub(crate) fn chain_of_memories(s: &[u8], europe: bool, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const FILES: [(&str, usize, usize); 4] = [("Sora", 0x2F20, 0xF14), ("Sora", 0x4D48, 0xF14), ("Riku", 0x1EC0, 0x418), ("Riku", 0x26F0, 0x418)];
    let opening: &[u8] = if europe { b"KHCOM_BACKUP_VER00000013" } else { b"KHCOM_BACKUP_VER00000012" };
    let block = |at: usize, len: usize| s.get(at..at + len).filter(|b| b.starts_with(opening) && folded_u16le(b) == Some(0xFFFF));
    let Some(header) = block(0x10, 0x40).or_else(|| block(0x50, 0x40)) else { return (None, Memory::default()) };
    let file = |i: usize| -> Option<(u32, Progress)> {
        let (hero, at, len) = FILES[i];
        let f = block(at, len).or_else(|| block(at + len, len))?;
        let (level, seconds) = (f[0x30], u32le(f, 0xB0));
        let shown = &header[0x20 + 8 * i..0x28 + 8 * i];
        let hours = u16::try_from(seconds / 3600).ok()?;
        if (shown[2], u32le(shown, 4)) != (level, seconds) || !(1..=99).contains(&level) {
            return None;
        }
        Some((print(f), Progress::Hero { lead: Some((hero.to_string(), level)), hours, minutes: (seconds / 60 % 60) as u8 }))
    };
    let valid: Vec<(usize, u32)> = (0..4).filter_map(|i| file(i).map(|(print, _)| (i, print))).collect();
    let memory = pick(&valid, 4, before);
    (memory.current.and_then(file).map(|(_, progress)| progress), memory)
}

/// Castlevania: Circle of the Moon (USA; Europe, there just "Castlevania"): "DRACULA AGB" at 0, eight files of 0x3D0
/// bytes from 0x10; a file in use has a first byte that isn't 0 and its byte sum (all but itself) at 9. The player's name
/// 1 to 8 in the game's letters, the clock in frames at 0x90, the map's squares at 0xAC (980 of them make 100 %, and the
/// game shows up to 100.7), health at 0x2C6, level at 0x2FC. A sum of one byte passes too easily by chance, so all of
/// these have to be values the game can have before a file counts as one.
pub(crate) fn circle_of_the_moon(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const FILE: usize = 0x3D0;
    if s.len() < 0x10 + 8 * FILE || !s.starts_with(b"DRACULA AGB") {
        return (None, Memory::default());
    }
    let file = |i: usize| -> Option<(u32, Progress)> {
        let f = &s[0x10 + i * FILE..0x10 + (i + 1) * FILE];
        let sum = f.iter().fold(0u8, |a, b| a.wrapping_add(*b)).wrapping_sub(f[9]);
        if f[0] == 0 || sum != f[9] {
            return None;
        }
        let (name, frames, squares, health, level) = (&f[1..9], u32le(f, 0x90), u16le(f, 0xAC), u16le(f, 0x2C6), f[0x2FC]);
        // 0 a space, then A to Z and seven signs.
        let named = name.iter().all(|c| *c <= 0x21) && name.iter().any(|c| *c != 0);
        let hours = frames / 216_000;
        if !named || !(1..=99).contains(&level) || !(1..=9999).contains(&health) || squares > 987 || hours > 99 {
            return None;
        }
        let parts = [Some(Part::Lead("Nathan".into(), level)), Some(Part::MapTenths((squares as u32 * 1000 / 980) as u16)), None];
        Some((print(f), Progress::Tally { parts, meter: None, clock: Some((hours as u16, (frames / 3600 % 60) as u8)) }))
    };
    let valid: Vec<(usize, u32)> = (0..8).filter_map(|i| file(i).map(|(print, _)| (i, print))).collect();
    let memory = pick(&valid, 8, before);
    (memory.current.and_then(file).map(|(_, progress)| progress), memory)
}

/// Pokémon Pinball: Ruby & Sapphire (USA): the save (0x274 bytes) at 4 and again at 0x2A4, the first good one: "POKEPINAGB"
/// at 0x264, the 16-bit words with their sum at 0x26E add up to 0xFFFF. From 0 a byte per creature of the game's Pokédex
/// (205): 1 seen, 2 only shared over a link, 3 both, 4 caught. The four bonus creatures count like the others, so the
/// line gives no total.
pub(crate) fn pinball_ruby_sapphire(s: &[u8]) -> Option<Progress> {
    const SIZE: usize = 0x274;
    let copy = |at: usize| s.get(at..at + SIZE).filter(|c| c[0x264..].starts_with(b"POKEPINAGB") && folded_u16le(c) == Some(0xFFFF));
    let dex = &copy(4).or_else(|| copy(0x2A4))?[..205];
    if dex.iter().any(|state| *state > 4) {
        return None;
    }
    let caught = dex.iter().filter(|state| **state == 4).count() as u32;
    let seen = dex.iter().filter(|state| matches!(state, 1 | 3 | 4)).count() as u32;
    let parts = [Some(Part::Count(Counted::Caught, caught)), Some(Part::Count(Counted::Seen, seen)), None];
    (seen > 0).then_some(Progress::Tally { parts, meter: None, clock: None })
}
