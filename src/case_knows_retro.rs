//! "The case knows where you are" for more N64, SNES, NES, Game Boy and Mega Drive classics
//! (`case_knows::read_with_card` calls these). As there: the game's own checks first, then only values the game can have,
//! else nothing. A file is told by its fields only after all of them are possible, so an impossible file never takes part
//! in the choice of the one played. Where a layout depends on the region, the ROM's own CRC-32 names it, never a guess
//! from the save. A file cut short has lost some of its saves, and one that is left may be older than the one played: where
//! a chip holds several, only the whole chip is read.
//!
//! Where the layouts come from (facts only, no code taken): the header of `case_knows`.

use crate::case_knows::{bits_lsb, pick, print, rare_sums, u16le, Counted, CupClass, Goal, Memory, Part, Progress};

fn u16be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn u32be(b: &[u8], at: usize) -> Option<u32> {
    Some((u16be(b, at)? as u32) << 16 | u16be(b, at + 2)? as u32)
}

/// The bytes of `b` added up in 16 bits.
fn sum16(b: &[u8]) -> u16 {
    b.iter().fold(0, |a, x| a.wrapping_add(*x as u16))
}

fn sum8(b: &[u8]) -> u8 {
    b.iter().fold(0, |a, x| a.wrapping_add(*x))
}

/// Binary-coded decimal bytes, the highest first; None when a digit is past 9.
fn bcd(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0, |n, x| (x >> 4 <= 9 && x & 15 <= 9).then(|| n * 100 + (x >> 4) as u32 * 10 + (x & 15) as u32))
}

fn hours_minutes(seconds: u32) -> Option<(u16, u8)> {
    Some((u16::try_from(seconds / 3600).ok()?, (seconds / 60 % 60) as u8))
}

/// A line that opens with so many of so many, which is its measure too.
fn counted_to(goal: Goal, done: u32, of: u16, then: [Option<Part>; 2], clock: Option<(u16, u8)>) -> Progress {
    let done = done as u16;
    let [second, third] = then;
    Progress::Tally { parts: [Some(Part::Of(goal, done, of)), second, third], meter: Some((done, of)), clock }
}

/// A name in plain ASCII of at most `b`'s length, a shorter one filled up with zeros. None for an empty one, another
/// filling or a letter that isn't plain.
fn ascii_name(b: &[u8]) -> Option<String> {
    let len = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    let (name, rest) = b.split_at(len);
    let edges = [name.first()?, name.last()?];
    let plain = name.iter().all(|c| (b' '..=b'~').contains(c)) && !edges.contains(&&b' ') && rest.iter().all(|c| *c == 0);
    plain.then(|| String::from_utf8_lossy(name).into_owned())
}

/// Of two ways to read the same bytes: the one that says something, or what both say alike. Two that differ say nothing.
fn agreed<T: PartialEq>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(a), Some(b)) => (a == b).then_some(a),
        (a, b) => a.or(b),
    }
}

/// A good block of a save that keeps its files in any order: its file's number, its bytes, what it says (None: the file
/// is empty).
type Block<'a> = (usize, &'a [u8], Option<Progress>);

/// File `n` among the good `blocks`. Two of one number that differ leave that file out: nothing says which is the newer.
fn numbered(blocks: &[Block], n: usize) -> Option<(u32, Progress)> {
    let mut own = blocks.iter().filter(|(number, ..)| *number == n);
    let (_, first, progress) = own.next()?;
    let progress = progress.clone()?;
    own.all(|(_, other, _)| other == first).then(|| (print(first), progress))
}

/// A cartridge's 8 KiB of battery-backed RAM, all of it there.
const CHIP_8K: usize = 0x2000;

/// The answer of the file being played, among those whose every check passed (`file`: fingerprint and line).
fn played(files: usize, before: Option<&Memory>, file: impl Fn(usize) -> Option<(u32, Progress)>) -> (Option<Progress>, Memory) {
    let mut read: Vec<Option<(u32, Progress)>> = (0..files).map(file).collect();
    let valid: Vec<(usize, u32)> = read.iter().enumerate().filter_map(|(i, f)| Some((i, f.as_ref()?.0))).collect();
    let memory = pick(&valid, files, before);
    let progress = memory.current.and_then(|i| read.get_mut(i)?.take()).map(|(_, p)| p);
    (progress, memory)
}

/// The N64's 32 KiB of SRAM, alone or inside mupen64plus's combined file, read in both byte orders it is kept in (its
/// 32-bit words as the console has them, or each turned round).
fn n64_sram(s: &[u8], view: impl Fn(&[u8]) -> Option<Progress>) -> Option<Progress> {
    let sram = s.get(0x20800..0x28800).or_else(|| s.get(..0x8000))?;
    let turned: Vec<u8> = sram.chunks_exact(4).flat_map(|w| [w[3], w[2], w[1], w[0]]).collect();
    agreed(view(sram), view(&turned))
}

/// Banjo-Tooie (EEPROM, 2 KiB): four blocks of 0x1C0 bytes from 0x100, three files and a spare, each "KHJC", the file's
/// number (1 to 3) at 0x0A and Rare's two sums over its first 0x1B8 bytes after them, side by side. The Jiggies' 90 bits, lowest
/// first, from 0xCC bit 0 (USA) or 0xC8 bit 2 (Europe, Australia); the 153 bits of the notes from 0x10B bit 7 or 0x108
/// bit 1, every 17th a treble clef of 20 notes, the others 5. The sums pass with the other region's places too, so only
/// the ROM decides. The seconds of the places as big-endian 16-bit words from 0x0D: whether they are 13 or 14 is not
/// confirmed, so a file whose 14th word isn't 0 says nothing.
pub(crate) fn banjo_tooie(s: &[u8], crc: u32, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x1C0;
    let (jiggies_at, notes_at) = match crc {
        0xBAB8_03EF | 0x0E0D_C5A5 => (0xCC * 8, 0x10B * 8 + 7),
        0x1EC1_2F5A | 0x5EE6_20FB | 0x2736_266A | 0x38EC_4A6E => (0xC8 * 8 + 2, 0x108 * 8 + 1),
        _ => return (None, Memory::default()),
    };
    if s.len() < 0x800 {
        return (None, Memory::default());
    }
    let block = |i: usize| -> Option<Block> {
        let f = s.get(0x100 + i * SIZE..0x100 + (i + 1) * SIZE)?;
        let sums = (u32be(f, 0x1B8)?, u32be(f, 0x1BC)?);
        if !f.starts_with(b"KHJC") || !(1..=3).contains(&f[0x0A]) || rare_sums(&f[..0x1B8]) != sums || f[0x27..0x29] != [0, 0] {
            return None;
        }
        let bit = |at: usize| bits_lsb(f, at, 1) == Some(1);
        let seconds = (0..13).filter_map(|w| u16be(f, 0x0D + 2 * w)).map(u32::from).sum();
        let (hours, minutes) = hours_minutes(seconds)?;
        let done = (0..90).filter(|n| bit(jiggies_at + n)).count() as u8;
        let notes = (0..153).filter(|n| bit(notes_at + n)).map(|n| if n % 17 == 16 { 20 } else { 5 }).sum();
        Some((f[0x0A] as usize - 1, f, Some(Progress::Jiggies { done, of: 90, notes, hours, minutes })))
    };
    let blocks: Vec<Block> = (0..4).filter_map(block).collect();
    played(3, before, |i| numbered(&blocks, i))
}

/// Donkey Kong 64 (USA, Europe; EEPROM): the game's own block at 0x6B0 with its CRC-32 at 0x6EC, and four of 0x1AC bytes
/// from 0, three files and a spare, each with the CRC-32 of its first 0x1A8 bytes after them. 0x19E bit 3: in use; 0x1A0
/// bits 2 and 3: the file's number, 3 the spare. The keys are flags of the block as it is. The golden bananas are what the
/// game itself adds up: a field of three bits per Kong and level, read with each 32-bit word turned round, lowest bit
/// first; at most 5 each, 6 in one (Lanky, the last level), 201 in all. The seconds are 22 bits further on.
pub(crate) fn donkey_kong_64(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x1AC;
    const KEYS: [usize; 8] = [26, 74, 138, 168, 236, 292, 317, 380];
    let checked = |from: usize, sum_at: usize| s.get(from..sum_at).is_some_and(|b| u32be(s, sum_at) == Some(crc32fast::hash(b)));
    if !checked(0x6B0, 0x6EC) {
        return (None, Memory::default());
    }
    let block = |i: usize| -> Option<Block> {
        let f = s.get(i * SIZE..(i + 1) * SIZE).filter(|_| checked(i * SIZE, i * SIZE + 0x1A8))?;
        let number = (f[0x1A0] >> 2 & 3) as usize;
        if f[0x19E] & 8 == 0 {
            return Some((number, f, None));
        }
        let turned: Vec<u8> = f.chunks_exact(4).flat_map(|w| [w[3], w[2], w[1], w[0]]).collect();
        let mut bananas = 0;
        for (kong, level) in (0..5).flat_map(|k| (0..8).map(move |l| (k, l))) {
            let n = bits_lsb(&turned, 2612 + 161 * kong + 3 * level, 3)?;
            if n > if (kong, level) == (3, 7) { 6 } else { 5 } {
                return None;
            }
            bananas += n;
        }
        let keys = KEYS.iter().filter(|k| bits_lsb(f, **k, 1) == Some(1)).count() as u16;
        let clock = hours_minutes(bits_lsb(&turned, 3308, 22)?)?;
        let keys = Some(Part::Of(Goal::BossKeys, keys, 8));
        (bananas <= 201).then(|| (number, f, Some(counted_to(Goal::GoldenBananas, bananas, 201, [keys, None], Some(clock)))))
    };
    let blocks: Vec<Block> = (0..4).filter_map(block).collect();
    played(3, before, |i| numbered(&blocks, i))
}

/// F-Zero X (USA, Europe; SRAM): "F-ZERO X", at 0x0E the sum of the 14 bytes before it, big-endian, and the same again at
/// 0x19E0, which the game takes when the first is damaged. From 0x0A how many classes of the Jack, Queen, King and Joker
/// Cup are won, 0 to 4. The line names the hardest class and the cups won in it.
pub(crate) fn f_zero_x(s: &[u8]) -> Option<Progress> {
    let copy = |c: &[u8]| -> Option<Progress> {
        let cups = c.get(0x0A..0x0E)?;
        if !c.starts_with(b"F-ZERO X") || u16be(c, 0x0E)? != sum16(&c[..0x0E]) || cups.iter().any(|n| *n > 4) {
            return None;
        }
        let hardest = *cups.iter().max()?;
        let class = [CupClass::Novice, CupClass::Standard, CupClass::Expert, CupClass::Master].get((hardest as usize).wrapping_sub(1)).copied();
        let won = class.map_or(0, |_| cups.iter().filter(|n| **n == hardest).count());
        Some(counted_to(Goal::Cups, won as u32, 4, [class.map(Part::Class), None], None))
    };
    n64_sram(s, |sram| copy(sram).or_else(|| copy(sram.get(0x19E0..)?)))
}

/// Super Smash Bros. (USA only; SRAM): a block of 0x5F0 bytes and its copy after it. 0x029A at 0x5E4, and at 0x5E8 the sum
/// of each byte before it times its place from 1. Twelve records of one player from 0x45C, 0x20 bytes each: the hardest
/// difficulty, the targets, the platforms, the ending. The fighters won at 0x458 (Luigi, Captain Falcon, Jigglypuff and
/// Ness) join the eight the game starts with. Europe's block is laid out another way and Australia's is not confirmed: their
/// ROMs read nothing, whatever the save. Nothing says which of two good copies that differ is right.
pub(crate) fn smash_bros_64(s: &[u8], crc: u32) -> Option<Progress> {
    if !matches!(crc, 0xEB97_929E | 0xDD2D_F6D9) {
        return None;
    }
    let copy = |c: &[u8]| -> Option<u32> {
        let sum = c.get(..0x5E8)?.iter().zip(1u32..).fold(0u32, |a, (b, place)| a.wrapping_add(*b as u32 * place));
        let records = c[0x45C..0x5DC].chunks_exact(0x20).all(|r| r[0x0C] <= 5 && r[0x14] <= 10 && r[0x1C] <= 10 && r[0x1D] <= 1);
        let good = u16be(c, 0x5E4)? == 0x029A && sum != 0 && u32be(c, 0x5E8)? == sum && records;
        good.then_some(8 + (u16be(c, 0x458)? & 0x0C90).count_ones())
    };
    let fighters = |sram: &[u8]| agreed(copy(sram), copy(sram.get(0x5F0..)?));
    n64_sram(s, |sram| fighters(sram).map(|n| counted_to(Goal::Fighters, n, 12, [None, None], None)))
}

/// Mario Party (USA, Europe; the EEPROM's first 0x200 bytes): "HUDSON", at 0x1F8 the big-endian sum of the bytes from 8 on.
/// The byte at 8 is 0x12 in this game and 0x05 in the second one, whose saves are otherwise alike. Coins at 0x48, stars at
/// 0x4C. A new save already has 300 coins.
pub(crate) fn mario_party(s: &[u8]) -> Option<Progress> {
    let e = s.get(..0x200)?;
    let (coins, stars) = (u32be(e, 0x48)?, u16be(e, 0x4C)? as u32);
    if !e.starts_with(b"HUDSON\0\0\x12") || u16be(e, 0x1F8)? != sum16(&e[8..0x1F8]) || coins > 99_999 || stars > 100 {
        return None;
    }
    let parts = [Some(Part::Count(Counted::Stars, stars)), Some(Part::Count(Counted::Coins, coins)), None];
    Some(Progress::Tally { parts, meter: None, clock: None })
}

/// Super Mario Kart (USA, Europe): the cups at 0x7F2 (Mushroom, Flower, Star, Special), two bits a class: 100cc, 50cc, 150cc
/// from the lowest, 1 gold, 2 silver, 3 bronze; the Special Cup has no 50cc. The word at 0x7F0 is the sum of their two. As
/// that alone is a weak check, the 20 records from 0x660 have to be there too: a word with the sum of their 18 bytes, never
/// 0, six times of three bytes, `99 59 0A` for none. The game writes them when Time Trial is first opened: a save of the
/// Grand Prix alone can't be told from a damaged one and says nothing.
pub(crate) fn super_mario_kart(s: &[u8]) -> Option<Progress> {
    let s = s.get(..0x800)?;
    let time = |t: &[u8]| t == [0x99, 0x59, 0x0A] || (bcd(&t[..1]).is_some() && bcd(&t[1..2]).is_some_and(|seconds| seconds < 60) && t[2] & 15 <= 9);
    let records = s[0x660..0x7F0].chunks_exact(0x14).all(|r| {
        let sum = sum16(&r[2..]);
        sum != 0 && u16le(r, 0) == sum && r[2..].chunks_exact(3).all(time)
    });
    let cups = &s[0x7F2..0x7F6];
    let sum = u16le(cups, 0).wrapping_add(u16le(cups, 2));
    if !records || u16le(s, 0x7F0) != sum || cups.iter().any(|c| c & 0xC0 != 0) || cups[3] & 0x0C != 0 || cups.iter().all(|c| *c == 0) {
        return None;
    }
    let gold = cups.iter().flat_map(|c| [c & 3, c >> 2 & 3, c >> 4 & 3]).filter(|cup| *cup == 1).count();
    Some(Progress::GoldCups { done: gold as u8, of: 11 })
}

/// Super Punch-Out!! (USA, Europe; 8 KiB): eight profiles of 0x80 bytes from 0x100. Byte 0 says in use but stands outside
/// the sum at 1: the bytes from 4 on, each after the first with its own place in the file less 4, the low byte turned
/// round. An unused profile passes that sum, so its name has to be one the game writes: 0 to 9, A to Z, filled up with 0xEF.
/// From 0x10 a byte per circuit, wins above losses: won with four wins.
pub(crate) fn super_punch_out(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < CHIP_8K {
        return (None, Memory::default());
    }
    played(8, before, |i| {
        let at = 0x100 + 0x80 * i;
        let f = &s[at..at + 0x80];
        let places = (at + 5..at + 0x80).fold(0u16, |a, place| a.wrapping_add((place - 4) as u16));
        let sum = sum16(&f[4..]).wrapping_add(places) ^ 0xFF;
        let name = &f[8..0x10];
        let letters = name.iter().position(|c| *c == 0xEF).unwrap_or(name.len());
        let named = letters > 0 && name[..letters].iter().all(|c| *c <= 0x23) && name[letters..].iter().all(|c| *c == 0xEF);
        let circuits = &f[0x10..0x14];
        let possible = circuits.iter().all(|c| c >> 4 <= 4 && c & 15 <= 3);
        if f[0] != 1 || u16le(f, 1) != sum || f[4..].iter().all(|b| *b == 0) || !named || !possible {
            return None;
        }
        let won = circuits.iter().filter(|c| *c >> 4 == 4).count() as u32;
        Some((print(f), counted_to(Goal::Circuits, won, 4, [None, None], None)))
    })
}

/// ActRaiser (8 KiB): the little-endian words up to 0x1FEC with their sum there and all of them XORed after it. The master's
/// name (8 letters) at 0x1439 and the level (1 to 17) at 0x1442 in the USA, both two bytes further on in Europe, France and
/// Germany: the sums pass with the other region's places too, so only the ROM decides.
pub(crate) fn actraiser(s: &[u8], crc: u32) -> Option<Progress> {
    let (name_at, level_at) = match crc {
        0xEAC3_358D => (0x1439, 0x1442),
        0x0909_7B2B | 0xA27E_2664 | 0x29A7_8AF9 => (0x143B, 0x1444),
        _ => return None,
    };
    let s = s.get(..0x2000)?;
    let (sum, xor) = (0..0x1FEC / 2).map(|w| u16le(s, 2 * w)).fold((0u16, 0u16), |(sum, xor), w| (sum.wrapping_add(w), xor ^ w));
    let level = s[level_at];
    if (u16le(s, 0x1FEC), u16le(s, 0x1FEE)) != (sum, xor) || !(1..=17).contains(&level) {
        return None;
    }
    let lead = Part::Lead(ascii_name(&s[name_at..name_at + 8])?, level);
    Some(Progress::Tally { parts: [Some(lead), None, None], meter: None, clock: None })
}

/// Final Fantasy (USA, NES): the save from 0x400 to 0x800, `55 AA` at 0x4FE. The check byte at 0x4FD makes the game's loop
/// over all of it end at 0xFF: each byte added in 8 bits with the carry of the one before, the last carry dropped. The orbs
/// a byte each from 0x432; the first of the party at 0x500: class (0 to 11), name of four letters at 2, level less one at 0x26.
pub(crate) fn final_fantasy_1(s: &[u8]) -> Option<Progress> {
    let b = s.get(0x400..0x800)?;
    let (sum, _) = b.iter().fold((0u16, 0u16), |(sum, carry), x| {
        let next = sum + *x as u16 + carry;
        (next & 0xFF, next >> 8)
    });
    let hero = &b[0x100..];
    if b[0xFE..0x100] != [0x55, 0xAA] || sum != 0xFF || hero[0] > 11 || hero[0x26] > 49 {
        return None;
    }
    let letter = |c: &u8| match *c {
        c @ 0x80..=0x89 => Some((b'0' + (c - 0x80)) as char),
        c @ 0x8A..=0xA3 => Some((b'A' + (c - 0x8A)) as char),
        c @ 0xA4..=0xBD => Some((b'a' + (c - 0xA4)) as char),
        0xFF => Some(' '),
        _ => None,
    };
    let name = hero[2..6].iter().map(letter).collect::<Option<String>>()?.trim().to_string();
    let orbs = b[0x32..0x36].iter().filter(|orb| **orb != 0).count() as u16;
    let parts = [Some(Part::Lead(name, hero[0x26] + 1)), Some(Part::Of(Goal::Orbs, orbs, 4)), None];
    (!matches!(&parts[0], Some(Part::Lead(name, _)) if name.is_empty())).then_some(Progress::Tally { parts, meter: Some((orbs, 4)), clock: None })
}

/// Kirby's Adventure (USA, Europe; 8 KiB): three files, each 0x26 bytes and their copy: the sum and the XOR of the bytes from 2
/// on, the doors (2) and the level reached (3), and each door's own bit, which have to add up to the count as the game counts
/// them. The first copy whose sums are right is the file, an empty one too. The share is the doors of 64; all 63 say 100 %
/// once the level says so. The file chosen last stands behind the files. The USA's first version keeps all of it 0x12 bytes
/// further on than its Rev 1 and Europe.
pub(crate) fn kirbys_adventure(s: &[u8], crc: u32, before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const SIZE: usize = 0x26;
    let (files_at, chosen_at) = match crc {
        0xD779_4AFC | 0x4F20_B058 => (0x1915, 0x19FA),
        0x5ED6_F221 | 0xC68F_0885 | 0x2C08_8DC5 | 0xE0B3_A241 => (0x1903, 0x19E8),
        _ => return (None, Memory::default()),
    };
    if s.len() < CHIP_8K {
        return (None, Memory::default());
    }
    let copy = |at: usize| s.get(at..at + SIZE).filter(|c| c[0] == sum8(&c[2..]) && c[1] == c[2..].iter().fold(0, |a, b| a ^ b));
    let file = |i: usize| -> Option<(u32, Progress)> {
        let at = files_at + 2 * SIZE * i;
        let f = copy(at).or_else(|| copy(at + SIZE))?;
        let whole: u32 = f[0x04..0x0A].iter().chain(&f[0x0C..0x12]).map(|b| b.count_ones()).sum();
        let single = f[0x14..0x1A].iter().filter(|b| **b & 0x80 != 0).count() as u32 + (f[3] >> 3 & 1) as u32;
        let doors = f[2] as u32;
        let percent = match doors {
            1..=62 => (doors * 100 / 64).max(1) as u8,
            63 if matches!(f[3], 8 | 9) => 100,
            _ => return None,
        };
        (whole + single == doors).then(|| (print(f), Progress::Complete { percent, of: 100, clock: None }))
    };
    let (progress, mut memory) = played(3, before, file);
    let chosen = s.get(chosen_at).map(|c| *c as usize).filter(|c| memory.prints.get(*c).is_some_and(|p| *p != 0));
    match chosen {
        Some(c) => {
            memory.current = Some(c);
            (file(c).map(|(_, p)| p), memory)
        }
        None => (progress, memory),
    }
}

/// Wario Land: Super Mario Land 3 (8 KiB): three files of 0x20 bytes, 0x40 apart, each with a copy right after it: `19 64 39 57`,
/// and the sum of either copy's bytes in the same byte from 0xC0 on. Byte 0x0B is 0 in an empty file. Six digits of coins at 5,
/// the treasures' 15 bits at 0x0E, whose lowest is none of them.
pub(crate) fn wario_land_1(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    if s.len() < CHIP_8K {
        return (None, Memory::default());
    }
    played(3, before, |i| {
        let copy = |at: usize| s.get(at..at + 0x20).filter(|c| c.starts_with(&[0x19, 0x64, 0x39, 0x57]) && s.get(0xC0 + i) == Some(&sum8(c)));
        let f = copy(0x40 * i).or_else(|| copy(0x40 * i + 0x20)).filter(|f| f[0x0B] != 0)?;
        let coins = Some(Part::Count(Counted::Coins, bcd(&f[5..8])?));
        let treasures = (f[0x0E] & 0xFE).count_ones() + f[0x0F].count_ones();
        Some((print(f), counted_to(Goal::Treasures, treasures, 15, [coins, None], None)))
    })
}

/// Wario Land II (the Game Boy cartridge; the Game Boy Color one marks its saves otherwise): three saves, each with a copy
/// 0x1000 on: `05 07 05 12`, how often it was saved (big-endian, 0 for none), the 50 treasures' bits. The sum of the bytes
/// from the count on is kept three times, 0x100 apart, and one right one will do, as in the game; the last two saves go on
/// in a part of their own with such a sum too, never 0. The highest count wins, the first of equals. A save the game has
/// emptied stays empty, whatever its copy still holds. The last save goes on up to the end of the 32 KiB: in a shorter file
/// it may be the newest one and missing, so none of them counts.
pub(crate) fn wario_land_2(s: &[u8]) -> Option<Progress> {
    /// Where the save is, its sum, how many bytes that covers; the part it goes on in and that part's sum.
    type Save = (usize, usize, usize, Option<(usize, usize)>);
    const SAVES: [Save; 3] = [(0x400, 1, 0x33, None), (0x600, 5, 0x159, Some((0x2000, 0x0D))), (0x800, 9, 0x159, Some((0x5000, 0x13)))];
    if s.len() < 0x8000 {
        return None;
    }
    let summed = |bytes: &[u8], at: usize| {
        let sum = sum16(bytes);
        (0..3).any(|i| u16be(s, at + 0x100 * i) == Some(sum)).then_some(sum)
    };
    let mut newest: Option<(u32, u64)> = None;
    for (at, sum_at, len, more) in SAVES {
        let goes_on = more.is_none_or(|(from, sum_at)| s.get(from..from + 0x3000).and_then(|b| summed(b, sum_at)).is_some_and(|sum| sum != 0));
        for copy in 0..2 {
            let Some(save) = s.get(at + 0x1000 * copy..at + 0x1000 * copy + 4 + len) else { continue };
            if !save.starts_with(&[5, 7, 5, 0x12]) || summed(&save[4..], sum_at + 2 * copy).is_none() {
                continue;
            }
            let count = u32::from_be_bytes([save[4], save[5], save[6], save[7]]);
            if count == 0 && copy == 0 {
                break;
            }
            let treasures = save[8..15].iter().rev().fold(0u64, |bits, b| bits << 8 | *b as u64);
            if count != 0 && goes_on && treasures >> 50 == 0 && newest.is_none_or(|(most, _)| count > most) {
                newest = Some((count, treasures));
            }
        }
    }
    newest.map(|(_, treasures)| counted_to(Goal::Treasures, treasures.count_ones(), 50, [None, None], None))
}

/// Wario Land 3: "war3" at 0x380, the sum of the 0x6C bytes after it, big-endian, at 0x791; the copy 0x800 on has its sum at
/// 0x793 and counts when the first is damaged. The treasures' 100 bits from 0x5F bit 1 on have to be as many as the game's
/// own count of them (four digits at 0x3D).
pub(crate) fn wario_land_3(s: &[u8]) -> Option<Progress> {
    let copy = |at: usize, sum_at: usize| s.get(at..at + 0x70).filter(|c| c.starts_with(b"war3") && u16be(s, sum_at) == Some(sum16(&c[4..])));
    let c = copy(0x380, 0x791).or_else(|| copy(0xB80, 0x793))?;
    let treasures = (c[0x5F] & 0xFE).count_ones() + c[0x60..0x6B].iter().map(|b| b.count_ones()).sum::<u32>() + (c[0x6B] & 0x1F).count_ones();
    (bcd(&c[0x3D..0x3F])? == treasures).then(|| counted_to(Goal::Treasures, treasures, 100, [None, None], None))
}

/// Pokémon Trading Card Game (USA, Europe): the save at 0x5800, `08 00 B3 00` (a deleted one opens otherwise, its sum left
/// right), the little-endian sum of the 179 bytes from 8 on at 4. The medals (0 to 8) at 8, the clock's minutes at 0x0C and
/// its hours after them.
pub(crate) fn pokemon_trading_card_game(s: &[u8]) -> Option<Progress> {
    let b = s.get(0x5800..0x58BB)?;
    let (medals, minutes) = (b[8], b[0x0C]);
    if !b.starts_with(&[8, 0, 0xB3, 0]) || u16le(b, 4) != sum16(&b[8..]) || medals > 8 || minutes > 59 {
        return None;
    }
    let parts = [Some(Part::Count(Counted::Medals, medals as u32)), None, None];
    Some(Progress::Tally { parts, meter: Some((medals as u16, 8)), clock: Some((u16le(b, 0x0D), minutes)) })
}

/// Shining Force (USA, Europe; Mega Drive): the cartridge's 8 KiB as they are, or in the odd bytes of 16 KiB. At 0x100
/// "YASUHIROHIROKOinSERA " and the sum of those letters, then twice which of the three files are in use (bits 1 to 3). A
/// file is 0x8B6 bytes with their sum right after: the chapter (1 to 8) and, at 0x92, the first of the force: name of 8
/// letters, level at 0x0B. A save that reads both ways has to say the same of the same file.
pub(crate) fn shining_force(s: &[u8], before: Option<&Memory>) -> (Option<Progress>, Memory) {
    const MARK: &[u8] = b"YASUHIROHIROKOinSERA \x62";
    const FILES: [usize; 3] = [0x118, 0xA14, 0x1310];
    let packed = |p: &[u8]| -> Option<(Option<Progress>, Memory)> {
        let p = p.get(..0x2000)?;
        if &p[0x100..0x116] != MARK || p[0x116] != p[0x117] {
            return None;
        }
        let read = played(3, before, |i| {
            let f = &p[FILES[i]..FILES[i] + 0x8B6];
            let (chapter, level) = (f[0], f[0x92 + 0x0B]);
            if p[0x116] >> (i + 1) & 1 == 0 || p[FILES[i] + 0x8B6] != sum8(f) || !(1..=8).contains(&chapter) || !(1..=99).contains(&level) {
                return None;
            }
            let lead = Part::Lead(ascii_name(&f[0x92..0x9A])?, level);
            Some((print(f), Progress::Tally { parts: [Some(Part::Chapter(chapter)), Some(lead), None], meter: None, clock: None }))
        });
        read.1.prints.iter().any(|print| *print != 0).then_some(read)
    };
    let odd: Vec<u8> = s.chunks_exact(2).map(|pair| pair[1]).collect();
    agreed(packed(s), packed(&odd)).unwrap_or_default()
}
