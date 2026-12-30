//! `case_knows_portable` on saves made here byte by byte, as each game writes them (no one's save is in the repository).
//! The sums are worked out here once more, not with the reader's helpers, so a mistake in one doesn't hide in both.
use crate::case_knows::{self, read, read_with_card, Kind, Kind::*, Memory, Release, RELEASES};
use crate::case_knows_card::{CardSection, CheckItem, CheckStyle, ProgressCard};
use crate::case_knows_ps1::test_support as ps1;
use crate::case_knows_read::Reading;
use crate::case_knows_rpg_tests::{mystery_dungeon_save, put_bits};

const SKY: u32 = u32::from_be_bytes(*b"C2SE");
const BLUE: u32 = u32::from_be_bytes(*b"APHE");
const RUSH: u32 = u32::from_be_bytes(*b"ASCE");
const ADVANCE_1: u32 = 0x63F7_0FD8;
const ADVANCE_2: u32 = 0x7EFE_E7F7;
const ADVANCE_3: u32 = 0x49DD_A5E6;
const WARIO: u32 = 0xD614_1609;
const HEARTS_USA: u32 = 0xD031_CE67;
const HEARTS_EUROPE: u32 = 0x772D_97FB;
const MOON: u32 = 0x1CC0_59A4;
const PINBALL: u32 = 0xB992_A3C0;

/// The kinds read here, each with how many releases it has.
const KINDS: [(Kind, usize); 10] = [
    (ExplorersOfSky, 2),
    (MysteryDungeonBlue, 1),
    (SonicRush, 2),
    (SonicAdvance, 2),
    (SonicAdvance2, 2),
    (SonicAdvance3, 2),
    (WarioLand4, 1),
    (ChainOfMemories, 2),
    (CircleOfTheMoon, 2),
    (PinballRubySapphire, 1),
];

fn rel(key: u32) -> &'static Release {
    case_knows::release(key, None).unwrap_or_else(|| panic!("{key:08X} is not a release"))
}

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn sum32(b: &[u8]) -> u32 {
    b.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).fold(0, u32::wrapping_add)
}

/// The value at `at` that makes all 16-bit words of `b` add up to 0xFFFF, carries added back in.
fn put_folded(b: &mut [u8], at: usize) {
    put16(b, at, 0);
    let mut sum: u64 = b.chunks_exact(2).map(|w| u16::from_le_bytes([w[0], w[1]]) as u64).sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    put16(b, at, !(sum as u16));
}

/// The save says exactly `line`, and the card on the box's back the same words and the same clock.
#[track_caller]
fn says(key: u32, save: &[u8], line: &str) -> ProgressCard {
    says_after(key, save, None, line).0
}

#[track_caller]
fn says_after(key: u32, save: &[u8], before: Option<&Memory>, line: &str) -> (ProgressCard, Memory) {
    let (progress, card, memory) = read_with_card(rel(key), save, before);
    let progress = progress.unwrap_or_else(|| panic!("no line, not {line:?}"));
    let card = card.expect("a line comes with its card");
    assert_eq!(progress.parts().join(" · "), line);
    assert_eq!(card.header_parts, progress.parts());
    assert_eq!(card.clock, progress.clock());
    assert_ne!(card.fingerprint, 0);
    (card, memory)
}

/// The save says nothing: no line and no card.
#[track_caller]
fn nothing(key: u32, save: &[u8], why: &str) {
    let (progress, card, _) = read_with_card(rel(key), save, None);
    assert_eq!((progress, card), (None, None), "{why}");
}

/// The card's row of marks: `done` of `of`.
fn marks(done: usize, of: usize) -> Vec<CardSection> {
    let items = (0..of).map(|i| CheckItem { code: "", got: i < done, color: None }).collect();
    vec![CardSection::Checklist { title: None, items, style: CheckStyle::Marks }]
}

fn flip(save: &[u8], bits: &[(usize, u8)]) -> Vec<u8> {
    let mut s = save.to_vec();
    for &(at, bit) in bits {
        s[at] ^= 1 << bit;
    }
    s
}

// Pokémon Mystery Dungeon: Explorers of Sky

/// A Pokémon of the team: in use, the leader, level, name.
pub(crate) type SkyMember<'a> = (bool, bool, u8, &'a str);

const SKY_TEAM: usize = 0x83D9 * 8 + 1;

/// Explorers of Sky's 128 KiB: the exploration team, its name, a special episode's leader; both copies.
pub(crate) fn sky_save(team: &[SkyMember], team_name: &[u8], episode: Option<SkyMember>) -> Vec<u8> {
    let mut c = vec![0u8; 0xB65C];
    c[4..0x11].copy_from_slice(b"POKE_DUN_SORA");
    put32(&mut c, 0x24, 0x0901_1416);
    c[0x994E..0x994E + team_name.len()].copy_from_slice(team_name);
    let blocks = team.iter().enumerate().map(|(i, m)| (SKY_TEAM + 546 * i, m));
    for (at, &(in_use, leader, level, name)) in blocks.chain(episode.iter().map(|m| (0x84F4 * 8 + 2, m))) {
        put_bits(&mut c, at, 1, in_use as u32);
        put_bits(&mut c, at + 4, 1, leader as u32);
        put_bits(&mut c, at + 5, 7, level as u32);
        for (k, b) in name.bytes().enumerate() {
            put_bits(&mut c, at + 466 + 8 * k, 8, b as u32);
        }
    }
    let mut s = vec![0u8; 0x20000];
    for at in [0, 0xC800] {
        s[at..at + c.len()].copy_from_slice(&c);
    }
    sky_sums(&mut s);
    s
}

fn sky_sums(s: &mut [u8]) {
    for at in [0, 0xC800] {
        let sum = sum32(&s[at + 4..at + 0xB65C]);
        put32(s, at, sum);
    }
}

const EVAN: SkyMember = (true, true, 60, "Evan");
const PARTNER: SkyMember = (true, false, 58, "Pikachu");

#[test]
fn explorers_of_sky_names_the_leader_and_the_team() {
    let save = sky_save(&[EVAN, PARTNER], b"Blue", None);
    for key in [SKY, u32::from_be_bytes(*b"C2SP")] {
        assert_eq!(says(key, &save, "Evan Lv. 60 · Team: Blue").sections, []);
    }
    // The leader is not always the first of the team.
    says(SKY, &sky_save(&[PARTNER, EVAN], b"Blue", None), "Evan Lv. 60 · Team: Blue");
    says(SKY, &sky_save(&[PARTNER, PARTNER, PARTNER, EVAN], b"Blue", None), "Evan Lv. 60 · Team: Blue");
    // The ends of the level, the longest name, letters with accents.
    says(SKY, &sky_save(&[(true, true, 1, "Bulbasaur")], b"Pok\xE9pals", None), "Bulbasaur Lv. 1 · Team: Poképals");
    says(SKY, &sky_save(&[(true, true, 100, "Feraligatr")], b"Blue", None), "Feraligatr Lv. 100 · Team: Blue");
    // A team name that isn't plain letters leaves only itself out.
    says(SKY, &sky_save(&[EVAN], b"\x01\x02", None), "Evan Lv. 60");
    says(SKY, &sky_save(&[EVAN], b"", None), "Evan Lv. 60");
}

#[test]
fn explorers_of_sky_wants_exactly_one_leader_of_the_exploration_team() {
    nothing(SKY, &sky_save(&[(true, false, 60, "Evan"), PARTNER], b"Blue", None), "no leader");
    nothing(SKY, &sky_save(&[EVAN, (true, true, 58, "Pikachu")], b"Blue", None), "two leaders");
    nothing(SKY, &sky_save(&[(false, true, 60, "Evan")], b"Blue", None), "a leader not in use");
    says(SKY, &sky_save(&[EVAN, (false, true, 9, "Old")], b"Blue", None), "Evan Lv. 60 · Team: Blue");
    nothing(SKY, &sky_save(&[], b"Blue", Some((true, true, 20, "Bidoof"))), "only a special episode's team");
    says(SKY, &sky_save(&[EVAN], b"Blue", Some((true, true, 20, "Bidoof"))), "Evan Lv. 60 · Team: Blue");
    nothing(SKY, &sky_save(&[(true, true, 0, "Evan")], b"Blue", None), "level 0");
    nothing(SKY, &sky_save(&[(true, true, 101, "Evan")], b"Blue", None), "level 101");
    nothing(SKY, &sky_save(&[(true, true, 60, "")], b"Blue", None), "no name");
    nothing(SKY, &sky_save(&[(true, true, 60, "Ev\u{7}n")], b"Blue", None), "a name of other signs");
}

#[test]
fn explorers_of_sky_checks_sum_name_and_version_of_each_copy() {
    let save = sky_save(&[EVAN], b"Blue", None);
    for first in [0x9000, 0, 0x26, 5] {
        says(SKY, &flip(&save, &[(first, 3)]), "Evan Lv. 60 · Team: Blue");
        nothing(SKY, &flip(&save, &[(first, 3), (0xC800 + first, 3)]), "both copies damaged");
    }
    // The version word and the name with the sums set right again.
    for at in [0x24, 0x04, 0x10] {
        let mut s = flip(&save, &[(at, 0), (0xC800 + at, 0)]);
        sky_sums(&mut s);
        nothing(SKY, &s, "another version or another game");
        s[0xC800 + at] ^= 1;
        sky_sums(&mut s);
        says(SKY, &s, "Evan Lv. 60 · Team: Blue");
    }
}

// Pokémon Mystery Dungeon: Blue Rescue Team

#[test]
fn blue_rescue_team_reads_as_red_but_says_nothing_without_its_leader() {
    let save = mystery_dungeon_save(295, 25, "Evan", (5, 45, 9), false);
    assert_eq!(says(BLUE, &save, "Evan Lv. 25 · game clock 5:45").sections, []);
    says(BLUE, &mystery_dungeon_save(412, 100, "Evan", (5, 45, 9), false), "Evan Lv. 100 · game clock 5:45");
    // The first copy damaged: the second at 0x6000.
    says(BLUE, &mystery_dungeon_save(295, 25, "Evan", (5, 45, 9), true), "Evan Lv. 25 · game clock 5:45");
    nothing(BLUE, &flip(&save, &[(0x1000, 0), (0x7000, 0)]), "both copies damaged");
    let red = RELEASES.iter().find(|r| r.kind == MysteryDungeonRed).unwrap().crc;
    for (leader, level, name, why) in [(413, 25, "Evan", "a record past the last"), (295, 0, "Evan", "level 0"), (295, 101, "Evan", "level 101"), (295, 25, "", "no name"), (295, 25, "Ev\u{7}n", "a name of other signs")] {
        let save = mystery_dungeon_save(leader, level, name, (5, 45, 9), false);
        nothing(BLUE, &save, why);
        // Red keeps saying its clock, as its Continue screen was checked to.
        says(red, &save, "game clock 5:45");
    }
    nothing(BLUE, &mystery_dungeon_save(295, 25, "Evan", (5, 60, 0), false), "minute 60");
}

/// Europe's Blue Rescue Team is laid out differently: not a release here, by its game code.
#[test]
fn releases_with_an_unknown_layout_are_not_in_the_table() {
    assert!(case_knows::release(u32::from_be_bytes(*b"APHP"), None).is_none(), "Blue Rescue Team (Europe)");
    assert!(case_knows::release(0xA53A_C14B, None).is_none(), "Pinball: Ruby & Sapphire (Europe)");
}

// Sonic Rush

/// Sets copy `i`'s fields with `f` and its CRC-32 after them.
fn rush_copy(s: &mut [u8], i: usize, count: u32, f: impl FnOnce(&mut [u8])) {
    let c = &mut s[i * 0x320..(i + 1) * 0x320];
    put32(c, 0x10, count);
    f(c);
    let crc = crc32fast::hash(&c[0x10..]);
    put32(c, 0x0C, crc);
}

/// Sonic Rush's 8 KiB: `pairs` (pair, count, emeralds' bits, the last ending seen), the other pairs as a new game has them.
pub(crate) fn rush_save(pairs: &[(usize, u32, u8, bool)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    s[..12].copy_from_slice(b"sonic_rush_\0");
    for i in 0..10 {
        let pair = pairs.iter().find(|p| p.0 == i / 2);
        rush_copy(&mut s, i, pair.map_or(0, |p| p.1), |c| {
            (c[0x1A], c[0x72]) = (2, 2);
            if let Some(&(_, _, emeralds, ending)) = pair {
                put16(c, 0x18, 12);
                put16(c, 0x70, 3);
                c[0x15] = (ending as u8) << 4;
                c[0x1B] = emeralds;
            }
        });
    }
    s
}

#[test]
fn sonic_rush_counts_the_emeralds_and_the_ending() {
    let save = rush_save(&[(0, 5, 0b0000_0111, false), (1, 6, 0b0010_1111, false)]);
    for key in [RUSH, u32::from_be_bytes(*b"ASCP")] {
        assert_eq!(says(key, &save, "5 of 7 emeralds").sections, marks(5, 7));
    }
    assert_eq!(says(RUSH, &rush_save(&[(4, 9, 0x7F, true)]), "7 of 7 emeralds · Cleared").sections, marks(7, 7));
    // Any other bit of the flags at 0x15 is not the last ending.
    let mut other = rush_save(&[(0, 5, 1, false)]);
    for i in [0, 1] {
        rush_copy(&mut other, i, 5, |c| c[0x15] = !0x10);
    }
    says(RUSH, &other, "1 of 7 emeralds");
}

#[test]
fn sonic_rush_says_nothing_of_a_new_or_deleted_game() {
    nothing(RUSH, &rush_save(&[]), "every count 0, nothing played");
    let mut saved = rush_save(&[]);
    for i in [2, 3] {
        rush_copy(&mut saved, i, 1, |_| {});
    }
    nothing(RUSH, &saved, "saved once, nothing played");
    // One stage of either hero is a game begun.
    for hero in [0x18, 0x70] {
        let mut s = saved.clone();
        rush_copy(&mut s, 2, 1, |c| c[hero] = 1);
        says(RUSH, &s, "0 of 7 emeralds");
    }
}

/// The game compares the pairs by the copy it reads of each, never all ten copies.
#[test]
fn sonic_rush_chooses_the_pair_as_the_game_does() {
    let mut s = rush_save(&[(0, 5, 0b1, false), (1, 6, 0b11, false)]);
    rush_copy(&mut s, 1, 10, |c| c[0x1B] = 0b111);
    says(RUSH, &s, "2 of 7 emeralds");
    // The first pair's first copy damaged: now its second one counts, and wins.
    says(RUSH, &flip(&s, &[(0x100, 0)]), "3 of 7 emeralds");
    // The newest pair's first copy damaged: the second says the same.
    says(RUSH, &flip(&s, &[(2 * 0x320 + 0x100, 0)]), "2 of 7 emeralds");
    // Both damaged: that pair is still the newest (its second copy's count), and no older one takes its place.
    nothing(RUSH, &flip(&s, &[(2 * 0x320 + 0x100, 0), (3 * 0x320 + 0x100, 0)]), "the newest pair is damaged");
    // A damaged pair that is older changes nothing.
    says(RUSH, &flip(&rush_save(&[(0, 5, 1, false), (1, 6, 3, false)]), &[(0x100, 0), (0x320 + 0x100, 0)]), "2 of 7 emeralds");
    // Equal counts: the first pair; it could not have been written with a count of 7, though.
    nothing(RUSH, &rush_save(&[(1, 7, 3, false), (2, 7, 7, false)]), "pair 1 is saved at 1, 6, 11 …");
    nothing(RUSH, &rush_save(&[(3, 2, 1, false)]), "pair 3 with a count before its first");
    says(RUSH, &rush_save(&[(0, 0, 1, false)]), "1 of 7 emeralds");
}

#[test]
fn sonic_rush_believes_only_values_the_game_has() {
    let with = |f: &dyn Fn(&mut [u8])| {
        let mut s = rush_save(&[(0, 5, 0b111, false)]);
        for i in [0, 1] {
            rush_copy(&mut s, i, 5, |c| f(c));
        }
        s
    };
    says(RUSH, &with(&|c| (c[0x18], c[0x1A], c[0x70], c[0x72]) = (26, 99, 28, 99)), "3 of 7 emeralds");
    nothing(RUSH, &with(&|c| c[0x18] = 27), "Sonic has 26 steps");
    nothing(RUSH, &with(&|c| c[0x19] = 1), "Sonic's steps are 16 bits");
    nothing(RUSH, &with(&|c| c[0x1A] = 100), "100 lives");
    nothing(RUSH, &with(&|c| c[0x70] = 29), "Blaze has 28 steps");
    nothing(RUSH, &with(&|c| c[0x72] = 100), "100 lives");
    nothing(RUSH, &with(&|c| c[0x1B] = 0x80), "an eighth emerald");
    nothing(RUSH, &flip(&with(&|_| {}), &[(3, 0)]), "another game's name");
    // The CRC itself changed in both copies.
    nothing(RUSH, &flip(&with(&|_| {}), &[(0x0C, 0), (0x32C, 0)]), "neither CRC is right");
}

// Sonic Advance 1, 2 and 3

/// Erased flash of 64 KiB.
fn flash() -> Vec<u8> {
    vec![0xFF; 0x10000]
}

/// Writes sector `i`: the game's mark, zeros, the fields of `f`, the sum of the words before `sum_at`.
fn sector(s: &mut [u8], i: usize, mark: &[u8; 4], sum_at: usize, f: impl FnOnce(&mut [u8])) {
    let c = &mut s[i * 0x1000..(i + 1) * 0x1000];
    c[..sum_at + 4].fill(0);
    c[..4].copy_from_slice(mark);
    f(c);
    let sum = sum32(&c[..sum_at]);
    put32(c, sum_at, sum);
}

fn advance_1(s: &mut [u8], i: usize, progress: [u16; 4], emeralds: u8) {
    sector(s, i, b"PIRO", 0x42C, |c| {
        put32(c, 4, 0x85E);
        for (hero, value) in progress.into_iter().enumerate() {
            put16(c, 8 + 2 * hero, value);
        }
        c[0x1D] = emeralds;
    });
}

fn advance_2(s: &mut [u8], i: usize, count: u32, progress: [u8; 5], emeralds: [u8; 5]) {
    sector(s, i, b"MGGE", 0x374, |c| {
        put32(c, 4, count);
        c[0x1F..0x24].copy_from_slice(&progress);
        c[0x24..0x29].copy_from_slice(&emeralds);
    });
}

fn advance_3(s: &mut [u8], i: usize, count: u32, zones: u8, emeralds: u8) {
    sector(s, i, b"LNTG", 0x368, |c| {
        put32(c, 4, count);
        (c[0x1A], c[0x1B], c[0x3C]) = (zones, 6, emeralds);
    });
}

/// Sonic Advance's save, one per sector from 0: each hero's progress and the emeralds' bits.
pub(crate) fn sonic_advance_save(sectors: &[([u16; 4], u8)]) -> Vec<u8> {
    let mut s = flash();
    for (i, (progress, emeralds)) in sectors.iter().enumerate() {
        advance_1(&mut s, i, *progress, *emeralds);
    }
    s
}

/// Sonic Advance 2's save, one per sector from 0, counted from 1: each hero's progress and emeralds' bits.
pub(crate) fn sonic_advance_2_save(sectors: &[([u8; 5], [u8; 5])]) -> Vec<u8> {
    let mut s = flash();
    for (i, (progress, emeralds)) in sectors.iter().enumerate() {
        advance_2(&mut s, i, i as u32 + 1, *progress, *emeralds);
    }
    s
}

/// Sonic Advance 3's save, one per sector from 0, counted from 1: the zones opened and the emeralds' bits.
pub(crate) fn sonic_advance_3_save(sectors: &[(u8, u8)]) -> Vec<u8> {
    let mut s = flash();
    for (i, (zones, emeralds)) in sectors.iter().enumerate() {
        advance_3(&mut s, i, i as u32 + 1, *zones, *emeralds);
    }
    s
}

#[test]
fn sonic_advance_names_who_came_furthest_the_zone_and_the_emeralds() {
    let save = sonic_advance_save(&[([1, 0, 0, 0], 0), ([6, 2, 0, 0], 0b0000_1011)]);
    for key in [ADVANCE_1, 0x6232_839B] {
        assert_eq!(says(key, &save, "Sonic · Zone 4 · 3 of 7 emeralds").sections, marks(3, 7));
    }
    // Two acts a zone, then the ends.
    for (value, stage) in [(1, "Zone 1"), (2, "Zone 2"), (0xB, "Zone 6"), (0xC, "Final Zone"), (0xD, "Cleared"), (0xE, "Moon Zone"), (0xF, "Cleared")] {
        says(ADVANCE_1, &sonic_advance_save(&[([value, 0, 0, 0], 1)]), &format!("Sonic · {stage} · 1 of 7 emeralds"));
    }
    // Another hero further on; of equals the first in the game's order, Sonic or not.
    says(ADVANCE_1, &sonic_advance_save(&[([4, 5, 0xD, 1], 0)]), "Knuckles · Cleared · 0 of 7 emeralds");
    says(ADVANCE_1, &sonic_advance_save(&[([3, 3, 3, 3], 0)]), "Sonic · Zone 2 · 0 of 7 emeralds");
    says(ADVANCE_1, &sonic_advance_save(&[([1, 7, 2, 7], 0)]), "Tails · Zone 4 · 0 of 7 emeralds");
    says(ADVANCE_1, &sonic_advance_save(&[([0, 0, 0, 0], 1)]), "Sonic · Zone 1 · 1 of 7 emeralds");
    // The eighth bit is no emerald.
    says(ADVANCE_1, &sonic_advance_save(&[([4, 0, 0, 0], 0xFF)]), "Sonic · Zone 3 · 7 of 7 emeralds");
}

#[test]
fn sonic_advance_believes_only_values_the_game_has() {
    nothing(ADVANCE_1, &sonic_advance_save(&[([0; 4], 0)]), "a new game");
    nothing(ADVANCE_1, &sonic_advance_save(&[([0; 4], 0x80)]), "a new game, the eighth bit set");
    nothing(ADVANCE_1, &flash(), "deleted: every sector erased");
    nothing(ADVANCE_1, &sonic_advance_save(&[([0x10, 0, 0, 0], 1)]), "a step past the last");
    nothing(ADVANCE_1, &sonic_advance_save(&[([0x101, 0, 0, 0], 1)]), "the values are 16 bits");
    for hero in 1..4 {
        for value in [0xE, 0xF] {
            let mut progress = [4; 4];
            progress[hero] = value;
            nothing(ADVANCE_1, &sonic_advance_save(&[(progress, 1)]), "only Sonic has the Moon Zone");
        }
    }
}

#[test]
fn sonic_advance_reads_the_last_sector_of_the_unbroken_run() {
    let save = sonic_advance_save(&[([2, 0, 0, 0], 0), ([4, 0, 0, 0], 0), ([6, 0, 0, 0], 0)]);
    says(ADVANCE_1, &save, "Sonic · Zone 4 · 0 of 7 emeralds");
    // The last one damaged, in its words or in the sum: the one before. All damaged: nothing.
    says(ADVANCE_1, &flip(&save, &[(0x2300, 5)]), "Sonic · Zone 3 · 0 of 7 emeralds");
    says(ADVANCE_1, &flip(&save, &[(0x242C, 0)]), "Sonic · Zone 3 · 0 of 7 emeralds");
    nothing(ADVANCE_1, &flip(&save, &[(0x300, 0), (0x1300, 0), (0x2300, 0)]), "every sector damaged");
    // A damaged one in the middle doesn't end the run, an erased one does.
    says(ADVANCE_1, &flip(&save, &[(0x1300, 0)]), "Sonic · Zone 4 · 0 of 7 emeralds");
    let mut gap = save.clone();
    gap[0x1000..0x2000].fill(0xFF);
    says(ADVANCE_1, &gap, "Sonic · Zone 2 · 0 of 7 emeralds");
    // Sector 9 just written: 0 is erased, the run starts at 1.
    let mut nine = flash();
    for i in 1..10 {
        advance_1(&mut nine, i, [i as u16, 0, 0, 0], 0);
    }
    says(ADVANCE_1, &nine, "Sonic · Zone 5 · 0 of 7 emeralds");
    // Then 0 again: 1 is erased, 2 to 9 are old.
    advance_1(&mut nine, 0, [10, 0, 0, 0], 0);
    nine[0x1000..0x2000].fill(0xFF);
    says(ADVANCE_1, &nine, "Sonic · Zone 6 · 0 of 7 emeralds");
    // Neither 0 nor 1 written: the game finds nothing.
    let mut later = flash();
    advance_1(&mut later, 2, [4, 0, 0, 0], 0);
    nothing(ADVANCE_1, &later, "the run starts at 0 or 1");
}

#[test]
fn sonic_advance_2_names_the_zone_and_that_heros_own_emeralds() {
    let one = |progress, emeralds| sonic_advance_2_save(&[(progress, emeralds)]);
    let save = one([9, 3, 0, 0, 0], [0b111, 0b1, 0, 0, 0]);
    for key in [ADVANCE_2, 0x8950_9891] {
        assert_eq!(says(key, &save, "Sonic · Zone 3 · 3 of 7 emeralds").sections, marks(3, 7));
    }
    for (value, stage) in [
        (1, "Zone 1"), (2, "Zone 1"), (3, "Zone 2"), (6, "Zone 2"), (7, "Zone 3"), (0xA, "Zone 3"), (0xB, "Zone 4"), (0xE, "Zone 4"), (0xF, "Zone 5"), (0x12, "Zone 5"),
        (0x13, "Zone 6"), (0x16, "Zone 6"), (0x17, "Zone 7"), (0x1A, "Zone 7"), (0x1B, "Final Zone"), (0x1C, "Final Zone"), (0x1D, "Cleared"), (0x1E, "Cleared"),
    ] {
        says(ADVANCE_2, &one([value, 0, 0, 0, 0], [0; 5]), &format!("Sonic · {stage} · 0 of 7 emeralds"));
    }
    nothing(ADVANCE_2, &one([0x1F, 0, 0, 0, 0], [1; 5]), "a step past the bonus zone");
    nothing(ADVANCE_2, &one([4, 0, 0, 0, 0x1F], [1; 5]), "another hero's too");
    // Each hero has emeralds of their own, and bit 7 is none.
    let masks = [0b1, 0b11, 0b111, 0xFF, 0b11111];
    for (hero, (name, count)) in [("Sonic", 1), ("Cream", 2), ("Tails", 3), ("Knuckles", 7), ("Amy", 5)].into_iter().enumerate() {
        let mut progress = [2; 5];
        progress[hero] = 12;
        says(ADVANCE_2, &one(progress, masks), &format!("{name} · Zone 4 · {count} of 7 emeralds"));
    }
    says(ADVANCE_2, &one([5; 5], masks), "Sonic · Zone 2 · 1 of 7 emeralds");
    nothing(ADVANCE_2, &one([0; 5], [0; 5]), "a new game, as a deleted one is written");
    nothing(ADVANCE_2, &flash(), "erased flash");
}

#[test]
fn sonic_advance_2_finds_the_newest_sector_as_the_game_does() {
    let write = |sectors: &[(usize, u32)]| {
        let mut s = flash();
        for &(i, count) in sectors {
            advance_2(&mut s, i, count, [0xB, 0, 0, 0, 0], [(1u8 << (i % 8)) - 1, 0, 0, 0, 0]);
        }
        s
    };
    let line = |i: usize| format!("Sonic · Zone 4 · {} of 7 emeralds", i % 8);
    says(ADVANCE_2, &write(&[(0, 11), (1, 12), (2, 3), (3, 4)]), &line(1));
    says(ADVANCE_2, &write(&[(2, 7), (3, 7)]), &line(2));
    // Damaged: the sector before it, not the next highest count; before 0 comes 9.
    let save = write(&[(0, 11), (1, 12), (2, 3), (7, 10), (9, 9)]);
    says(ADVANCE_2, &flip(&save, &[(0x1200, 0)]), &line(0));
    says(ADVANCE_2, &flip(&save, &[(0x1374, 0)]), &line(0));
    says(ADVANCE_2, &flip(&save, &[(0x1200, 0), (0x200, 0)]), &line(9));
    says(ADVANCE_2, &flip(&save, &[(0x1200, 0), (0x200, 0), (0x9200, 0)]), &line(7));
    nothing(ADVANCE_2, &flip(&save, &[(0x200, 0), (0x1200, 0), (0x2200, 0), (0x7200, 0), (0x9200, 0)]), "every sector damaged");
    // The counts start over: 0 is there, so the small numbers are the new ones.
    let over: Vec<(usize, u32)> = (0..10).map(|i| (i, if i < 3 { i as u32 } else { u32::MAX - 9 + i as u32 })).collect();
    let mut ahead = write(&over);
    // (From sector 0 on the game takes the first count past 0xFFFF it meets, here sector 3's.)
    says(ADVANCE_2, &ahead, &line(3));
    // Started over in the middle of the flash: met from the front, the old counts stop the search at once.
    let turned: Vec<(usize, u32)> = (0..10).map(|i| (i, if i < 5 { 0xFFFF_FFF0 + i as u32 } else { i as u32 - 5 })).collect();
    ahead = write(&turned);
    says(ADVANCE_2, &ahead, &line(0));
    // Without a 0 among them the plain highest count counts.
    says(ADVANCE_2, &write(&[(4, 1), (5, 2), (6, u32::MAX)]), &line(6));
    // An erased sector is met too once the counts start over: its count is past the last, its sum is not right, and
    // the sector before it is read.
    says(ADVANCE_2, &write(&[(0, 0), (1, 1), (2, 2)]), &line(2));
}

#[test]
fn sonic_advance_3_says_the_zone_for_all_heroes_together() {
    let save = sonic_advance_3_save(&[(2, 0), (4, 0b11)]);
    for key in [ADVANCE_3, 0x5BF8_3456] {
        assert_eq!(says(key, &save, "Zone 4 · 2 of 7 emeralds").sections, marks(2, 7));
    }
    for (value, stage) in [(2, "Zone 2"), (7, "Zone 7"), (8, "Final Zone"), (9, "Cleared")] {
        says(ADVANCE_3, &sonic_advance_3_save(&[(value, 0)]), &format!("{stage} · 0 of 7 emeralds"));
    }
    says(ADVANCE_3, &sonic_advance_3_save(&[(1, 1)]), "Zone 1 · 1 of 7 emeralds");
    says(ADVANCE_3, &sonic_advance_3_save(&[(9, 0xFF)]), "Cleared · 7 of 7 emeralds");
    for (zones, why) in [(0, "no zone open"), (10, "a zone past the last")] {
        nothing(ADVANCE_3, &sonic_advance_3_save(&[(zones, 1)]), why);
    }
    nothing(ADVANCE_3, &sonic_advance_3_save(&[(1, 0)]), "a new game, as a deleted one is written");
    nothing(ADVANCE_3, &flash(), "erased flash");
}

#[test]
fn sonic_advance_3_reads_the_good_sector_saved_last() {
    let mut s = sonic_advance_3_save(&[(2, 0), (3, 0), (4, 0)]);
    says(ADVANCE_3, &s, "Zone 4 · 0 of 7 emeralds");
    says(ADVANCE_3, &flip(&s, &[(0x2100, 0)]), "Zone 3 · 0 of 7 emeralds");
    says(ADVANCE_3, &flip(&s, &[(0x2368, 0)]), "Zone 3 · 0 of 7 emeralds");
    nothing(ADVANCE_3, &flip(&s, &[(0x100, 0), (0x1100, 0), (0x2100, 0)]), "every sector damaged");
    advance_3(&mut s, 0, 11, 5, 0);
    says(ADVANCE_3, &s, "Zone 5 · 0 of 7 emeralds");
    advance_3(&mut s, 9, 11, 6, 0);
    says(ADVANCE_3, &s, "Zone 5 · 0 of 7 emeralds");
    // The counts starting over: how the game goes on isn't known, so nothing is said.
    advance_3(&mut s, 8, 0xFFFE_FFFF, 7, 0);
    says(ADVANCE_3, &s, "Zone 7 · 0 of 7 emeralds");
    advance_3(&mut s, 8, 0xFFFF_0000, 7, 0);
    nothing(ADVANCE_3, &s, "both ends of the numbers");
    says(ADVANCE_3, &flip(&s, &[(0x8100, 0)]), "Zone 5 · 0 of 7 emeralds");
    let mut far = flash();
    advance_3(&mut far, 0, u32::MAX, 7, 0);
    advance_3(&mut far, 1, 0x1_0000, 3, 0);
    says(ADVANCE_3, &far, "Zone 7 · 0 of 7 emeralds");
}

// Wario Land 4

const LEVELS: usize = 0x124;

/// Writes one copy of a file at `at` (0x100, 0x500, the second copies 0x200 on): the passages whose boss is beaten and
/// the CDs found, as bits.
fn wario_copy(s: &mut [u8], at: usize, bosses: u8, discs: u16) {
    s[at..at + 0x1E0].fill(0);
    s[at..at + 4].copy_from_slice(b"Auto");
    let levels = at + LEVELS - 0x100;
    for passage in (0..6).filter(|p| bosses >> p & 1 != 0) {
        s[levels + 0x18 * passage + 16] = 0x27;
    }
    for disc in (0..16).filter(|d| discs >> d & 1 != 0) {
        s[levels + 0x18 * (1 + disc / 4) + 4 * (disc % 4)] = 0x1F;
    }
    wario_sum(s, at);
}

fn wario_sum(s: &mut [u8], at: usize) {
    s[at + 0x10..at + 0x18].fill(0);
    let sum = sum32(&s[at..at + 0x1E0]).wrapping_sub(1);
    put32(s, at + 0x10, sum);
    put32(s, at + 0x14, !sum);
}

/// Wario Land 4's 32 KiB: `files` (0 or 1, bosses, CDs), each in both copies; a file never made is zeros.
pub(crate) fn wario_land_4_save(files: &[(usize, u8, u16)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    s[0x0C..0x18].copy_from_slice(b"AGBWarioLand");
    let sum = sum32(&s[8..0x40]).wrapping_sub(1);
    put32(&mut s, 0, sum);
    put32(&mut s, 4, !sum);
    for &(i, bosses, discs) in files {
        for copy in [0, 0x200] {
            wario_copy(&mut s, 0x100 + 0x400 * i + copy, bosses, discs);
        }
    }
    s
}

#[test]
fn wario_land_4_counts_the_bosses_and_the_cds() {
    let card = says(WARIO, &wario_land_4_save(&[(0, 0b01_1110, 0b0111_1111)]), "4 of 6 bosses · 7 of 16 CDs");
    assert_eq!(card.sections, marks(4, 6));
    says(WARIO, &wario_land_4_save(&[(1, 0x3F, 0xFFFF)]), "6 of 6 bosses · 16 of 16 CDs");
    says(WARIO, &wario_land_4_save(&[(0, 0, 0)]), "0 of 6 bosses · 0 of 16 CDs");
    for passage in 0..6 {
        says(WARIO, &wario_land_4_save(&[(0, 1 << passage, 0)]), "1 of 6 bosses · 0 of 16 CDs");
    }
    for disc in 0..16 {
        says(WARIO, &wario_land_4_save(&[(0, 0, 1 << disc)]), "0 of 6 bosses · 1 of 16 CDs");
    }
    // The first and the last passage have no CDs, and a jewel piece or a Keyzer is none.
    let mut other = wario_land_4_save(&[(0, 0, 0)]);
    for level in 0..4 {
        (other[LEVELS + 4 * level], other[LEVELS + 0x18 * 5 + 4 * level], other[LEVELS + 0x18 + 4 * level]) = (0xFF, 0xFF, 0xEF);
    }
    wario_sum(&mut other, 0x100);
    says(WARIO, &other, "0 of 6 bosses · 0 of 16 CDs");
}

#[test]
fn wario_land_4_loads_the_second_copy_of_a_damaged_file_never_of_a_deleted_one() {
    let mut save = wario_land_4_save(&[(0, 0b111, 0b11)]);
    wario_copy(&mut save, 0x300, 0b11, 0b1);
    says(WARIO, &save, "3 of 6 bosses · 2 of 16 CDs");
    // A bit in the levels, in the sum, in its complement: each check for itself.
    for at in [0x130, 0x110, 0x114] {
        says(WARIO, &flip(&save, &[(at, 1)]), "2 of 6 bosses · 1 of 16 CDs");
        nothing(WARIO, &flip(&save, &[(at, 1), (at + 0x200, 1)]), "both copies damaged");
    }
    // Deleted as the game does it (the mark zeroed, the sum left), and with a sum that is right: empty both times.
    let mut deleted = save.clone();
    deleted[0x100..0x104].fill(0);
    nothing(WARIO, &deleted, "deleted, the old copy still whole");
    wario_sum(&mut deleted, 0x100);
    nothing(WARIO, &deleted, "deleted with its sum, the old copy still whole");
    nothing(WARIO, &wario_land_4_save(&[]), "no file made");
    // The game's own block: name, sum, complement.
    for at in [0x0C, 0x20, 0, 4] {
        nothing(WARIO, &flip(&save, &[(at, 0)]), "the game's own block is damaged");
    }
}

#[test]
fn wario_land_4_shows_the_file_that_changed() {
    let save = wario_land_4_save(&[(0, 0b1, 0), (1, 0b111, 0)]);
    let (progress, card, memory) = read_with_card(rel(WARIO), &save, None);
    assert_eq!((progress, card), (None, None), "two files, none known as the one played");
    let (_, memory) = says_after(WARIO, &wario_land_4_save(&[(0, 0b1, 0), (1, 0b1111, 0)]), Some(&memory), "4 of 6 bosses · 0 of 16 CDs");
    says_after(WARIO, &wario_land_4_save(&[(0, 0b11, 0), (1, 0b1111, 0)]), Some(&memory), "2 of 6 bosses · 0 of 16 CDs");
    // Both copies of the first damaged: the other file is the only one.
    says(WARIO, &flip(&save, &[(0x130, 0), (0x330, 0)]), "3 of 6 bosses · 0 of 16 CDs");
}

// Kingdom Hearts: Chain of Memories

/// Where Sora's two files and Riku's two start, and how long they are (a copy right after each).
const HEARTS: [(usize, usize); 4] = [(0x2F20, 0xF14), (0x4D48, 0xF14), (0x1EC0, 0x418), (0x26F0, 0x418)];

fn hearts_block(s: &mut [u8], at: usize, len: usize, version: &[u8; 2], f: impl FnOnce(&mut [u8])) {
    let b = &mut s[at..at + len];
    b.fill(0);
    b[..22].copy_from_slice(b"KHCOM_BACKUP_VER000000");
    b[22..24].copy_from_slice(version);
    f(b);
    put_folded(b, 0x18);
}

fn hearts_header(s: &mut [u8], at: usize, version: &[u8; 2], files: &[(usize, u8, u32)]) {
    hearts_block(s, at, 0x40, version, |b| {
        for &(i, level, seconds) in files {
            b[0x20 + 8 * i..0x23 + 8 * i].copy_from_slice(&[1, 0, level]);
            put32(b, 0x24 + 8 * i, seconds);
        }
    });
}

fn hearts_file(s: &mut [u8], at: usize, len: usize, version: &[u8; 2], level: u8, seconds: u32) {
    hearts_block(s, at, len, version, |b| {
        b[0x30] = level;
        put32(b, 0xB0, seconds);
        b[0x100..0x110].fill(0xA5);
    });
}

/// Chain of Memories' 32 KiB: `files` (0 and 1 Sora's, 2 and 3 Riku's; level, seconds) in both copies, the header twice,
/// the rest erased.
pub(crate) fn chain_of_memories_save(europe: bool, files: &[(usize, u8, u32)]) -> Vec<u8> {
    let version = if europe { b"13" } else { b"12" };
    let mut s = vec![0xFF; 0x8000];
    for at in [0x10, 0x50] {
        hearts_header(&mut s, at, version, files);
    }
    for &(i, level, seconds) in files {
        let (at, len) = HEARTS[i];
        for at in [at, at + len] {
            hearts_file(&mut s, at, len, version, level, seconds);
        }
    }
    s
}

#[test]
fn chain_of_memories_names_sora_or_riku_and_the_clock() {
    const TIME: u32 = 31 * 3600 + 12 * 60 + 5;
    for (key, europe) in [(HEARTS_USA, false), (HEARTS_EUROPE, true)] {
        for (i, line) in ["Sora Lv. 72 · game clock 31:12", "Sora Lv. 72 · game clock 31:12", "Riku Lv. 72 · game clock 31:12", "Riku Lv. 72 · game clock 31:12"].iter().enumerate() {
            let save = chain_of_memories_save(europe, &[(i, 72, TIME)]);
            assert_eq!(says(key, &save, line).sections, []);
            // The other region's game writes another version, its sums as right as ours.
            nothing(if europe { HEARTS_USA } else { HEARTS_EUROPE }, &save, "the other region's save");
        }
    }
    says(HEARTS_USA, &chain_of_memories_save(false, &[(0, 1, 0)]), "Sora Lv. 1 · game clock 0:00");
    says(HEARTS_USA, &chain_of_memories_save(false, &[(0, 99, 3599)]), "Sora Lv. 99 · game clock 0:59");
    nothing(HEARTS_USA, &chain_of_memories_save(false, &[(0, 0, TIME)]), "level 0");
    nothing(HEARTS_USA, &chain_of_memories_save(false, &[(0, 100, TIME)]), "level 100");
    nothing(HEARTS_USA, &chain_of_memories_save(false, &[(0, 9, u32::MAX)]), "more hours than a clock can say");
    nothing(HEARTS_USA, &chain_of_memories_save(false, &[]), "no file made");
}

#[test]
fn chain_of_memories_checks_every_block_and_its_copy() {
    let save = chain_of_memories_save(false, &[(1, 13, 7500)]);
    let line = "Sora Lv. 13 · game clock 2:05";
    let (at, len) = HEARTS[1];
    // In the header and in the file: a bit in the block, in its sum, in the opening letters.
    for (first, second) in [(0x10, 0x50), (at, at + len)] {
        for bit in [0x33, 0x18, 0x02] {
            says(HEARTS_USA, &flip(&save, &[(first + bit, 2)]), line);
            nothing(HEARTS_USA, &flip(&save, &[(first + bit, 2), (second + bit, 2)]), "both copies damaged");
        }
    }
    // Erased blocks add up to 0xFFFF too: only the letters tell them.
    let mut erased = save.clone();
    erased[at..at + 2 * len].fill(0xFF);
    nothing(HEARTS_USA, &erased, "an erased file");
    // The last letters of the other version, the sums set right, in one kind of block at a time.
    for blocks in [&[(0x10, 0x40), (0x50, 0x40)], &[(at, len), (at + len, len)]] {
        let mut s = save.clone();
        for &(at, len) in blocks {
            s[at + 23] = b'3';
            put_folded(&mut s[at..at + len], 0x18);
        }
        nothing(HEARTS_USA, &s, "another version in the header or the file");
    }
}

#[test]
fn chain_of_memories_believes_a_file_only_as_the_file_screen_shows_it() {
    let save = chain_of_memories_save(false, &[(2, 40, 7500)]);
    for shown in [(2, 41, 7500), (2, 40, 7501), (3, 40, 7500)] {
        let mut s = save.clone();
        hearts_header(&mut s, 0x10, b"12", &[shown]);
        nothing(HEARTS_USA, &s, "the header says something else");
        // The second header is only read when the first is damaged.
        s[0x10] ^= 1;
        says(HEARTS_USA, &s, "Riku Lv. 40 · game clock 2:05");
    }
}

#[test]
fn chain_of_memories_shows_the_file_that_changed() {
    let files = |second: (usize, u8, u32)| chain_of_memories_save(false, &[(0, 10, 3600), second]);
    let (progress, card, memory) = read_with_card(rel(HEARTS_USA), &files((1, 20, 7200)), None);
    assert_eq!((progress, card), (None, None), "two files, none known as the one played");
    let (_, memory) = says_after(HEARTS_USA, &files((1, 21, 9000)), Some(&memory), "Sora Lv. 21 · game clock 2:30");
    // Read again unchanged: still that one.
    says_after(HEARTS_USA, &files((1, 21, 9000)), Some(&memory), "Sora Lv. 21 · game clock 2:30");
}

/// A file further on than the good one, its sums right but one value impossible, never hides the good one: neither on
/// the first read nor as the only file that changed.
#[test]
fn chain_of_memories_reads_the_good_file_beside_an_impossible_one() {
    const LINE: &str = "Sora Lv. 10 · game clock 1:00";
    for (key, europe, version) in [(HEARTS_USA, false, b"12"), (HEARTS_EUROPE, true, b"13")] {
        let two_good = chain_of_memories_save(europe, &[(0, 10, 3600), (1, 19, 7000)]);
        let (_, _, seen) = read_with_card(rel(key), &two_good, None);
        // The header a second off, then a level and hours the game can't have, the header saying the same.
        let mut off = chain_of_memories_save(europe, &[(0, 10, 3600), (1, 20, 7200)]);
        for at in [0x10, 0x50] {
            hearts_header(&mut off, at, version, &[(0, 10, 3600), (1, 20, 7201)]);
        }
        for save in [off, chain_of_memories_save(europe, &[(0, 10, 3600), (1, 100, 7200)]), chain_of_memories_save(europe, &[(0, 10, 3600), (1, 20, u32::MAX)])] {
            let (_, memory) = says_after(key, &save, None, LINE);
            says_after(key, &save, Some(&memory), LINE);
            says_after(key, &save, Some(&seen), LINE);
        }
    }
}

// Castlevania: Circle of the Moon

/// One file: number, level, health, clock in frames, squares of the map.
pub(crate) type MoonFile = (usize, u8, u16, u32, u16);

/// Circle of the Moon's 32 KiB with `files`; the places are those of the first file in the whole save.
pub(crate) fn circle_of_the_moon_save(files: &[MoonFile]) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    s[..11].copy_from_slice(b"DRACULA AGB");
    for &(i, level, health, frames, squares) in files {
        let at = i * 0x3D0;
        s[at + 0x10] = 0xFF;
        s[at + 0x11..at + 0x17].copy_from_slice(&[14, 1, 20, 8, 1, 14]);
        put32(&mut s, at + 0xA0, frames);
        put16(&mut s, at + 0xBC, squares);
        put16(&mut s, at + 0x2D6, health);
        s[at + 0x30C] = level;
        moon_sum(&mut s, i);
    }
    s
}

fn moon_sum(s: &mut [u8], i: usize) {
    let f = &mut s[0x10 + i * 0x3D0..0x10 + (i + 1) * 0x3D0];
    f[9] = 0;
    f[9] = f.iter().map(|b| *b as u32).sum::<u32>() as u8;
}

const MOON_TIME: u32 = ((23 * 60 + 45) * 60 + 12) * 60;

#[test]
fn circle_of_the_moon_says_level_map_and_clock() {
    let save = circle_of_the_moon_save(&[(0, 57, 640, MOON_TIME, 499)]);
    for key in [MOON, 0x6115_35DC] {
        assert_eq!(says(key, &save, "Nathan Lv. 57 · 50.9% map · game clock 23:45").sections, []);
    }
    // The map as the game's own screen showed it, past 100 % too.
    for (squares, map) in [(0, "0.0"), (23, "2.3"), (980, "100.0"), (987, "100.7")] {
        says(MOON, &circle_of_the_moon_save(&[(0, 57, 640, MOON_TIME, squares)]), &format!("Nathan Lv. 57 · {map}% map · game clock 23:45"));
    }
    nothing(MOON, &circle_of_the_moon_save(&[(0, 57, 640, MOON_TIME, 988)]), "more squares than the castle has");
    // Every file, the last one too.
    for i in 0..8 {
        says(MOON, &circle_of_the_moon_save(&[(i, 9, 120, 3600, 23)]), "Nathan Lv. 9 · 2.3% map · game clock 0:01");
    }
}

#[test]
fn circle_of_the_moon_believes_only_values_the_game_has() {
    let one = |level, health, frames| circle_of_the_moon_save(&[(0, level, health, frames, 23)]);
    says(MOON, &one(1, 1, 0), "Nathan Lv. 1 · 2.3% map · game clock 0:00");
    says(MOON, &one(99, 9999, 100 * 216_000 - 1), "Nathan Lv. 99 · 2.3% map · game clock 99:59");
    nothing(MOON, &one(0, 100, 0), "level 0");
    nothing(MOON, &one(100, 100, 0), "level 100");
    nothing(MOON, &one(1, 0, 0), "no health");
    nothing(MOON, &one(1, 10_000, 0), "health past 9999");
    nothing(MOON, &one(1, 100, 100 * 216_000), "100 hours");
    for (name, why) in [([0u8; 8], "no name"), ([0x22; 8], "a letter the game doesn't have")] {
        let mut s = one(1, 100, 0);
        s[0x11..0x19].copy_from_slice(&name);
        moon_sum(&mut s, 0);
        nothing(MOON, &s, why);
    }
    let mut deleted = one(9, 100, 0);
    deleted[0x10] = 0;
    nothing(MOON, &deleted, "deleted");
    moon_sum(&mut deleted, 0);
    nothing(MOON, &deleted, "deleted, with a sum that is right");
    let save = one(9, 100, 0);
    nothing(MOON, &flip(&save, &[(0x200, 0)]), "a bit changed");
    nothing(MOON, &flip(&save, &[(0x19, 0)]), "the sum changed");
    nothing(MOON, &flip(&save, &[(0, 0)]), "another game's name");
}

#[test]
fn circle_of_the_moon_shows_the_file_that_changed() {
    let save = |level| circle_of_the_moon_save(&[(2, 30, 300, 0, 23), (7, level, 300, 0, 23)]);
    let (progress, card, memory) = read_with_card(rel(MOON), &save(40), None);
    assert_eq!((progress, card), (None, None), "two files, none known as the one played");
    says_after(MOON, &save(41), Some(&memory), "Nathan Lv. 41 · 2.3% map · game clock 0:00");
    says(MOON, &flip(&save(40), &[(0x10 + 7 * 0x3D0 + 0x200, 0)]), "Nathan Lv. 30 · 2.3% map · game clock 0:00");
}

/// As for Chain of Memories: a file with a right sum and one impossible value never hides the good one.
#[test]
fn circle_of_the_moon_reads_the_good_file_beside_an_impossible_one() {
    const LINE: &str = "Nathan Lv. 30 · 2.3% map · game clock 0:00";
    let beside = |other: MoonFile| circle_of_the_moon_save(&[(2, 30, 300, 0, 23), other]);
    let (_, _, seen) = read_with_card(rel(MOON), &beside((7, 39, 300, 0, 23)), None);
    let mut nameless = beside((7, 40, 300, 0, 23));
    nameless[0x11 + 7 * 0x3D0..0x19 + 7 * 0x3D0].fill(0);
    moon_sum(&mut nameless, 7);
    let impossible = [(7, 40, 300, 0, 988), (7, 100, 300, 0, 23), (7, 40, 10_000, 0, 23), (7, 40, 300, 100 * 216_000, 23)];
    for save in impossible.map(beside).into_iter().chain([nameless]) {
        let (_, memory) = says_after(MOON, &save, None, LINE);
        says_after(MOON, &save, Some(&memory), LINE);
        says_after(MOON, &save, Some(&seen), LINE);
    }
}

// Pokémon Pinball: Ruby & Sapphire

/// Pinball's 32 KiB with `states` (creature, state) in both copies, and a table left in play behind them.
pub(crate) fn pinball_save(states: &[(usize, u8)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    s[0x544..0x1000].fill(4);
    for at in [4, 0x2A4] {
        for &(creature, state) in states {
            s[at + creature] = state;
        }
        s[at + 0x264..at + 0x26E].copy_from_slice(b"POKEPINAGB");
        s[at + 0x270] = 9;
        put_folded(&mut s[at..at + 0x274], 0x26E);
    }
    s
}

#[test]
fn pinball_counts_the_caught_and_the_seen() {
    let dex: Vec<(usize, u8)> = (0..117).map(|i| (i, if i < 87 { 4 } else { 1 })).collect();
    assert_eq!(says(PINBALL, &pinball_save(&dex), "87 caught · 117 seen").sections, []);
    // Each state once: shared over a link is neither seen nor caught.
    says(PINBALL, &pinball_save(&[(0, 0), (1, 1), (2, 2), (3, 3), (4, 4)]), "1 caught · 3 seen");
    says(PINBALL, &pinball_save(&[(204, 4)]), "1 caught · 1 seen");
    let all: Vec<(usize, u8)> = (0..205).map(|i| (i, 4)).collect();
    says(PINBALL, &pinball_save(&all), "205 caught · 205 seen");
    nothing(PINBALL, &pinball_save(&[]), "a new save");
    nothing(PINBALL, &pinball_save(&[(7, 2)]), "nothing seen, only shared");
    nothing(PINBALL, &pinball_save(&[(0, 4), (204, 5)]), "a state the game doesn't have");
    // The byte after the last creature is something else.
    says(PINBALL, &pinball_save(&[(0, 4), (205, 9)]), "1 caught · 1 seen");
}

#[test]
fn pinball_reads_the_first_good_copy() {
    let mut save = pinball_save(&[(0, 4), (1, 1)]);
    save[0x2A4 + 1] = 0;
    put_folded(&mut save[0x2A4..0x2A4 + 0x274], 0x26E);
    says(PINBALL, &save, "1 caught · 2 seen");
    for at in [0x100, 0x26E, 0x264] {
        says(PINBALL, &flip(&save, &[(4 + at, 0)]), "1 caught · 1 seen");
        nothing(PINBALL, &flip(&save, &[(4 + at, 0), (0x2A4 + at, 0)]), "both copies damaged");
    }
    // Another game's name with the sum set right.
    for at in [4, 0x2A4] {
        save[at + 0x264] = b'Q';
        put_folded(&mut save[at..at + 0x274], 0x26E);
    }
    nothing(PINBALL, &save, "another game's name");
}

// All of them

/// One save of each, with the line it says: (release, save, line).
fn samples() -> Vec<(u32, Vec<u8>, &'static str)> {
    vec![
        (SKY, sky_save(&[PARTNER, EVAN], b"Blue", None), "Evan Lv. 60 · Team: Blue"),
        (BLUE, mystery_dungeon_save(295, 25, "Evan", (5, 45, 9), false), "Evan Lv. 25 · game clock 5:45"),
        (RUSH, rush_save(&[(0, 5, 1, false), (1, 6, 0x7F, true)]), "7 of 7 emeralds · Cleared"),
        (ADVANCE_1, sonic_advance_save(&[([12, 0, 0, 0], 0x7F)]), "Sonic · Final Zone · 7 of 7 emeralds"),
        (ADVANCE_2, sonic_advance_2_save(&[([9, 3, 0, 0, 0], [7, 0, 0, 0, 0])]), "Sonic · Zone 3 · 3 of 7 emeralds"),
        (ADVANCE_3, sonic_advance_3_save(&[(4, 3)]), "Zone 4 · 2 of 7 emeralds"),
        (WARIO, wario_land_4_save(&[(0, 0b01_1110, 0x7F)]), "4 of 6 bosses · 7 of 16 CDs"),
        (HEARTS_USA, chain_of_memories_save(false, &[(1, 72, 112_325)]), "Sora Lv. 72 · game clock 31:12"),
        (HEARTS_EUROPE, chain_of_memories_save(true, &[(2, 72, 112_325)]), "Riku Lv. 72 · game clock 31:12"),
        (MOON, circle_of_the_moon_save(&[(7, 57, 640, MOON_TIME, 499)]), "Nathan Lv. 57 · 50.9% map · game clock 23:45"),
        (PINBALL, pinball_save(&[(0, 4), (3, 1), (204, 4)]), "2 caught · 3 seen"),
    ]
}

/// Blank, erased, random and another game's saves: no line and no card for any release.
#[test]
fn blank_random_and_foreign_saves_say_nothing() {
    let samples = samples();
    for (key, own, line) in &samples {
        says(*key, own, line);
        for len in [0, 1, 0x200, 0x2000, 0x8000, 0x10000, 0x20000, own.len()] {
            nothing(*key, &vec![0; len], "zeros");
            nothing(*key, &vec![0xFF; len], "erased");
            let mut x = 0x2545_F491u32 ^ len as u32;
            let random: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    (x >> 24) as u8
                })
                .collect();
            nothing(*key, &random, "random bytes");
        }
        for (other, save, _) in samples.iter().filter(|(other, ..)| other != key) {
            nothing(*key, save, &format!("{}'s save", rel(*other).name));
        }
    }
}

/// A save cut short says the whole line of a copy before the cut, or nothing; bytes after it (DeSmuME's 122, an
/// emulator's padding) change nothing.
#[test]
fn a_cut_save_says_all_or_nothing_and_a_longer_one_the_same() {
    for (key, save, line) in samples() {
        let whole = read_with_card(rel(key), &save, None);
        let edges = [0x10, 0x18, 0x50, 0x90, 0x274, 0x278, 0x518, 0x2E0, 0x4E0, 0x8E0, 0x320, 0x640, 0x1F40, 0x374, 0x42C, 0x1000, 0x4D48, 0x5C5C, 0x6B70, 0x22D8, 0x26F0, 0x57D4, 0x6000, 0xB7D4, 0xA000, 0x994E, 0x9958, 0xB65C, 0xC800, 0x17E5C, 0x1E90];
        let steps = (0..256).map(|i| save.len() * i / 256);
        for cut in edges.into_iter().flat_map(|e| [e - 1, e, e + 1]).chain(steps).filter(|c| *c < save.len()) {
            let (progress, card, _) = read_with_card(rel(key), &save[..cut], None);
            assert!((progress.is_none() && card.is_none()) || (progress == whole.0 && card == whole.1), "{line} cut to {cut:#x}: {progress:?}");
        }
        for fill in [0x00, 0xFF, 0x52] {
            let mut longer = save.clone();
            longer.resize(save.len() + 122, fill);
            says(key, &longer, line);
        }
    }
}

/// Nothing of these shows on a box before a save the game wrote has confirmed it: the file reader answers only for
/// releases unlocked in `Release::verified`, though the save itself reads.
#[test]
fn a_new_release_stays_dark_until_it_is_unlocked() {
    let samples = samples();
    for (kind, releases) in KINDS {
        let of_kind: Vec<&Release> = RELEASES.iter().filter(|r| r.kind == kind).collect();
        assert_eq!(of_kind.len(), releases, "{kind:?}");
        for release in of_kind {
            let (_, save, _) = samples.iter().find(|(key, ..)| *key == release.crc).or_else(|| samples.iter().find(|(key, ..)| rel(*key).kind == kind)).unwrap();
            assert!(read(release, save, None).0.is_some(), "{}", release.name);
            let shown = on_a_box("gba", release, save);
            assert_eq!(shown.is_some(), release.verified(), "{}", release.name);
        }
    }
}

/// `rom`'s size and time, as the caches keep them.
fn stamp(rom: &std::path::Path) -> String {
    let meta = std::fs::metadata(rom).unwrap();
    let time = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!("{}\t{time}", meta.len())
}

/// The line on the box of a made-up ROM known as `release`, asked of the file reader as the shelf asks it. The card has
/// to say the same, or be missing with it.
#[track_caller]
fn on_a_box(system: &str, release: &Release, save: &[u8]) -> Option<String> {
    let d = crate::testutil::TestDir::new("case-knows-portable");
    let (rom, file) = (d.join("Game.gba"), d.join("Game.sav"));
    std::fs::write(&rom, b"a made-up ROM").unwrap();
    std::fs::write(&file, save).unwrap();
    std::fs::create_dir_all(d.join("identify")).unwrap();
    std::fs::write(d.join("identify/case-knows.tsv"), format!("{}\t{:08X}\t-\t\t{}\n", stamp(&rom), release.crc, rom.display())).unwrap();
    let (progress, card) = Reading::new(&d).progress_from_save_with_card(system, &rom, &file);
    assert_eq!(card.map(|c| (c.header_parts.clone(), c.clock)), progress.as_ref().map(|p| (p.parts(), p.clock())), "{}", release.name);
    progress.map(|p| p.parts().join(" · "))
}

/// The six releases whose saves were compared with the game's own screen, and their lines.
const UNLOCKED: [(u32, &str); 6] = [
    (ADVANCE_1, "Sonic · Final Zone · 7 of 7 emeralds"),
    (ADVANCE_2, "Sonic · Zone 3 · 3 of 7 emeralds"),
    (WARIO, "4 of 6 bosses · 7 of 16 CDs"),
    (HEARTS_USA, "Sora Lv. 72 · game clock 31:12"),
    (MOON, "Nathan Lv. 57 · 50.9% map · game clock 23:45"),
    (PINBALL, "2 caught · 3 seen"),
];

/// The five newest PlayStation games' cards, each release's own, as the reader (not the box) reads them.
fn ps1_samples() -> Vec<(&'static [u8; 4], Vec<u8>, Option<&'static str>)> {
    let card = |write: &dyn Fn(&mut [u8])| {
        let mut mc = ps1::blank_mc();
        write(&mut mc);
        mc
    };
    let crash = |code: &'static [u8]| card(&move |mc| ps1::put_crash1(mc, 0, code, (0x13, 11, 8, 0, 31)));
    let ctr = |code: &'static [u8]| card(&move |mc| ps1::put_ctr(mc, 0, code, &[(0, b"CRASH", 0, 8, 2)]));
    let hill = |code: &'static [u8]| card(&move |mc| ps1::put_silent_hill(mc, 0, code, &[(0, 7, 15_300, 5, 0)]));
    let raider = |code: &'static [u8]| card(&move |mc| ps1::put_tomb_raider_2(mc, 0, code, 9, &[0b111, 0b10]));
    vec![
        (b"CB1U", crash(b"BASCUS-9490012345678"), Some("31% complete · 8 of 26 gems")),
        // Not even read: how Europe's title is written is not confirmed.
        (b"CB1E", crash(b"BESCES-0034412345678"), None),
        (b"CTRU", ctr(b"BASCUS-94426-SLOTS"), Some("8 of 16 trophies · 2 of 4 boss keys")),
        (b"CTRE", ctr(b"BESCES-02105-SLOTS"), Some("8 of 16 trophies · 2 of 4 boss keys")),
        (b"SH1U", hill(b"BASLUS-00707SILENT00"), Some("Normal mode · 5 saves · game clock 4:15")),
        (b"SH1E", hill(b"BESLES-01514SILENT00"), Some("Normal mode · 5 saves · game clock 4:15")),
        (b"CCRU", card(&|mc| ps1::put_chrono_cross(mc, 0, b"BASLUSP01041USCHRO00", (45_240, 5000, 20, 0, 0b1111))), Some("3 friends · game clock 12:34")),
        (b"TR2U", raider(b"BASLUS-00437TOMB2"), Some("Level 9 · 4 of 48 secrets")),
        (b"TR2E", raider(b"BESLES-00718TOMB2"), Some("Level 9 · 4 of 48 secrets")),
    ]
}

/// The gate, written out: exactly these six of the newer handheld games show, with exactly these lines, and nothing of
/// their other regions, of the DS games or of the newest PlayStation games does, though their saves read.
#[test]
fn exactly_the_six_compared_releases_show_on_a_box() {
    let samples = samples();
    let mut shown = Vec::new();
    let mut dark = 0;
    for (kind, _) in KINDS {
        for release in RELEASES.iter().filter(|r| r.kind == kind) {
            let (_, save, _) = samples.iter().find(|(key, ..)| *key == release.crc).or_else(|| samples.iter().find(|(key, ..)| rel(*key).kind == kind)).unwrap();
            match on_a_box("gba", release, save) {
                Some(line) => shown.push((release.crc, line)),
                None => dark += 1,
            }
        }
    }
    assert_eq!(shown.len(), 6, "{shown:?}");
    for (crc, line) in UNLOCKED {
        assert!(shown.contains(&(crc, line.to_string())), "{}: {shown:?}", rel(crc).name);
    }
    // Sonic Advance 3 in the USA, five of Europe, five for the DS.
    assert_eq!(dark, 11);
    for (key, card, line) in ps1_samples() {
        let release = rel(u32::from_be_bytes(*key));
        assert_eq!(read(release, &card, None).0.map(|p| p.parts().join(" · ")).as_deref(), line, "{}", release.name);
        assert_eq!(on_a_box("psx", release, &card), None, "{} is dark", release.name);
    }
}

/// A box looked at before the six were unlocked: "nothing here" was kept in the cache. After the update it is asked once
/// more and says its line, and what the update left dark stays dark; with this table's own cache the answer kept counts.
#[test]
fn an_answer_kept_before_the_unlock_is_asked_again() {
    let samples = samples();
    let before = case_knows::signature_with(|r| r.verified() && !UNLOCKED.iter().any(|(crc, _)| *crc == r.crc));
    let now = case_knows::releases_signature();
    assert_ne!(before, now);
    let all = UNLOCKED.iter().map(|(crc, line)| (*crc, Some(*line))).chain([(ADVANCE_3, None), (HEARTS_EUROPE, None)]);
    for (key, line) in all {
        let d = crate::testutil::TestDir::new("case-knows-unlocked");
        let (rom, file) = (d.join("Game.gba"), d.join("Game.sav"));
        std::fs::write(&rom, b"a made-up ROM").unwrap();
        std::fs::write(&file, &samples.iter().find(|(k, ..)| *k == key).unwrap().1).unwrap();
        std::fs::create_dir_all(d.join("identify")).unwrap();
        let at = stamp(&rom);
        std::fs::write(d.join("identify/checksums.tsv"), format!("gba\t{at}\t{key:08X}\t-\t{}\n", rom.display())).unwrap();
        let ask = || {
            let mut reading = Reading::new(&d);
            let line = reading.progress_from_save("gba", &rom, &file).map(|p| p.parts().join(" · "));
            reading.keep();
            line
        };
        let kept = |signature: u64| {
            std::fs::write(d.join("identify/case-knows.tsv"), format!("# releases\t{signature:016X}\n{at}\t-\t-\t\t{}\n", rom.display())).unwrap();
        };
        kept(before);
        assert_eq!(ask().as_deref(), line, "{}: after the update", rel(key).name);
        assert_eq!(ask().as_deref(), line, "{}: started once more", rel(key).name);
        kept(now);
        assert_eq!(ask(), None, "{}: this table's own answer", rel(key).name);
    }
}

/// Every new word has its line in every language, and the German one reads as it should.
#[test]
fn the_new_lines_speak_every_language() {
    use crate::case_knows::{Counted, Goal, Part, Stage};
    use crate::i18n::Lang;
    let words = [
        Part::Of(Goal::Emeralds, 3, 7),
        Part::Of(Goal::Bosses, 4, 6),
        Part::Of(Goal::Cds, 7, 16),
        Part::Count(Counted::Caught, 87),
        Part::Count(Counted::Seen, 117),
        Part::Stage(Stage::Zone(3)),
        Part::Stage(Stage::FinalZone),
        Part::Stage(Stage::MoonZone),
        Part::Stage(Stage::Cleared),
        Part::Team("Blue".into()),
        Part::MapTenths(509),
        Part::Lead("Evan".into(), 60),
        Part::Percent(31),
        Part::Of(Goal::Gems, 8, 26),
        Part::Count(Counted::Friends, 1),
        Part::Count(Counted::Friends, 43),
        Part::Count(Counted::Saves, 1),
        Part::Count(Counted::Saves, 28),
        Part::Mode("Easy mode"),
        Part::Mode("Normal mode"),
        Part::Mode("Hard mode"),
        Part::Of(Goal::Trophies, 12, 16),
        Part::Of(Goal::BossKeys, 3, 4),
        Part::Of(Goal::Secrets, 24, 48),
        Part::Level(9),
    ];
    let say = |lang: Lang| -> Vec<String> {
        let table = lang.table().unwrap();
        words.iter().map(|w| table.translate(&w.text()).unwrap_or_else(|| panic!("{lang:?} has no line for {:?}", w.text())).into_owned()).collect()
    };
    for lang in [Lang::De, Lang::Fr, Lang::Es, Lang::It, Lang::Pt, Lang::Ja, Lang::Ko, Lang::Vi, Lang::Zh] {
        let said = say(lang);
        for (said, number) in said.iter().zip(["3", "4", "7", "87", "117", "3", "", "", "", "Blue", "50", "Evan", "31", "8", "1", "43", "1", "28", "", "", "", "12", "3", "24", "9"]) {
            assert!(said.contains(number), "{lang:?}: {said}");
        }
    }
    assert_eq!(say(Lang::De).join(" · "), "3 von 7 Emeralds · 4 von 6 Bossen · 7 von 16 CDs · 87 gefangen · 117 gesehen · Zone 3 · Final Zone · Moon Zone · Geschafft · Team: Blue · 50,9 % Karte · Evan Lv. 60 \
        · 31 % geschafft · 8 von 26 Edelsteinen · 1 Freund · 43 Freunde · 1 Spielspeicher · 28 Spielspeicher · Modus Leicht · Modus Normal · Modus Schwer \
        · 12 von 16 Pokalen · 3 von 4 Boss-Schlüsseln · 24 von 48 Geheimnissen · Level 9");
}

/// The English lines themselves: each number beside its own word, and one of a thing without the plural.
#[test]
fn the_newest_words_name_their_own_numbers() {
    use crate::case_knows::{Counted, Goal, Part};
    let words = [
        (Part::Percent(12), "12% complete"),
        (Part::Of(Goal::Gems, 3, 26), "3 of 26 gems"),
        (Part::Of(Goal::Trophies, 8, 16), "8 of 16 trophies"),
        (Part::Of(Goal::BossKeys, 2, 4), "2 of 4 boss keys"),
        (Part::Of(Goal::Secrets, 24, 48), "24 of 48 secrets"),
        (Part::Level(9), "Level 9"),
        (Part::Mode("Hard mode"), "Hard mode"),
        (Part::Count(Counted::Friends, 1), "1 friend"),
        (Part::Count(Counted::Friends, 20), "20 friends"),
        (Part::Count(Counted::Saves, 1), "1 save"),
        (Part::Count(Counted::Saves, 5), "5 saves"),
    ];
    for (part, text) in words {
        assert_eq!(part.text(), text);
    }
}
