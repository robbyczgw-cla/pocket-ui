//! `case_knows_retro` on saves made here byte by byte, as each game writes them (no one's save is in the repository).
//! The sums are worked out here once more, not with the reader's helpers, so a mistake in one doesn't hide in both.
use crate::case_knows::{self, read, read_with_card, CupClass, Goal, Kind, Kind::*, Memory, Meter, Part, Progress, Release, RELEASES};
use crate::case_knows_card::{CardSection, CheckItem, CheckStyle, ProgressCard};
use crate::case_knows_read::Reading;

const TOOIE_USA: u32 = 0xBAB8_03EF;
const TOOIE_EUROPE: u32 = 0x1EC1_2F5A;
const DK64: u32 = 0xD44B_4FC6;
const F_ZERO: u32 = 0x0B56_1FBA;
const SMASH: u32 = 0xEB97_929E;
const PARTY: u32 = 0x4D60_ABE5;
const KART: u32 = 0xCD80_DB86;
const PUNCH: u32 = 0xE2F9_2F84;
const ACT_USA: u32 = 0xEAC3_358D;
const ACT_EUROPE: u32 = 0x0909_7B2B;
const FF1: u32 = 0xCEBD_2A31;
const KIRBY: u32 = 0xD779_4AFC;
const KIRBY_REV_1: u32 = 0x5ED6_F221;
const WARIO_1: u32 = 0x40BE_3889;
const WARIO_2: u32 = 0x9C54_358D;
const WARIO_3: u32 = 0x480D_0259;
const CARDS: u32 = 0x8106_9D53;
const FORCE: u32 = 0xE82A_CDFC;

/// Super Smash Bros. of Europe and Australia: never read, whatever the save.
const SMASH_ELSEWHERE: [u32; 4] = [0x45A9_1CB1, 0x7976_248C, 0xE967_79FA, 0xB2F0_4090];

/// Every key, under the first one of the layout it shares.
const LAYOUTS: [(&str, &[u32]); 18] = [
    ("n64", &[TOOIE_USA, 0x0E0D_C5A5]),
    ("n64", &[TOOIE_EUROPE, 0x5EE6_20FB, 0x2736_266A, 0x38EC_4A6E]),
    ("n64", &[DK64, 0x9697_2D67, 0xA28C_71C6, 0xFC37_B06A]),
    ("n64", &[F_ZERO, 0x9408_C2C1, 0x2D6F_7E8B, 0x3D95_DF80]),
    ("n64", &[SMASH, 0xDD2D_F6D9]),
    ("n64", &[PARTY, 0x4717_CD1B, 0xDA98_A5D3, 0x6973_373F]),
    ("snes", &[KART, 0x5641_0E5E]),
    ("snes", &[PUNCH, 0xC690_6F5F]),
    ("snes", &[ACT_USA]),
    ("snes", &[ACT_EUROPE, 0xA27E_2664, 0x29A7_8AF9]),
    ("nes", &[FF1, 0x8125_B019]),
    ("nes", &[KIRBY, 0x4F20_B058]),
    ("nes", &[KIRBY_REV_1, 0xC68F_0885, 0x2C08_8DC5, 0xE0B3_A241]),
    ("gb", &[WARIO_1]),
    ("gb", &[WARIO_2]),
    ("gbc", &[WARIO_3]),
    ("gbc", &[CARDS, 0x4523_376E]),
    ("megadrive", &[FORCE, 0xB727_8199]),
];

/// A save one release writes, and the line it is.
pub(crate) struct Variant {
    pub(crate) key: u32,
    pub(crate) name: &'static str,
    pub(crate) save: Vec<u8>,
    pub(crate) line: &'static str,
}

/// Saves of every layout, container and byte order, halfway through the game and at its end, for every release that reads.
pub(crate) fn variants() -> Vec<Variant> {
    let all: Vec<usize> = (0..153).collect();
    let tooie = |europe: bool| {
        [
            ("halfway", tooie_save(&[(0, tooie_file(1, &(0..45).map(|n| n * 2).collect::<Vec<_>>(), &some_notes(), &[9000, 9900], europe))]), "45 Jiggies · 450 notes · game clock 5:15"),
            ("finished", tooie_save(&[(3, tooie_file(3, &all[..90], &all, &[50_000, 53_200], europe))]), "90 Jiggies · 900 notes · game clock 28:40"),
        ]
    };
    let (cups, all_cups) = (f_zero_save(Some([3, 2, 1, 0]), Some([3, 2, 1, 0])), f_zero_save(Some([4; 4]), Some([4; 4])));
    let (fighters, all_fighters) = (smash_save(Some(0x0480), Some(0x0480)), smash_save(Some(0x0C90), Some(0x0C90)));
    let n64 = |sram: &[u8], line| [("SRAM", sram.to_vec(), line), ("SRAM turned", turned(sram), line), ("combined", combined(sram), line), ("combined turned", combined(&turned(sram)), line)];
    let force = [force_save(&[(0, 4, "MAX", 14)]), force_save(&[(2, 8, "MAX", 32)])];
    let act = |usa: bool| [("halfway", act_save("HERO", 9, usa), "HERO Lv. 9"), ("finished", act_save("PALADIN1", 17, usa), "PALADIN1 Lv. 17")];
    let kirby = |rev_1: bool| {
        [("halfway", kirby_save(&[(0, 32, 4)], 0, rev_1), "50% complete"), ("finished", kirby_save(&[(2, 63, 9)], 2, rev_1), "100% complete")]
    };
    let made: Vec<(u32, Vec<(&'static str, Vec<u8>, &'static str)>)> = vec![
        (TOOIE_USA, tooie(false).to_vec()),
        (TOOIE_EUROPE, tooie(true).to_vec()),
        (
            DK64,
            vec![
                ("halfway", dk64_save(&[(1, dk64_file(0, &spread(100), &[0, 2, 5, 7], 45_240))]), "100 of 201 golden bananas · 4 of 8 boss keys · game clock 12:34"),
                ("finished", dk64_save(&[(2, dk64_file(2, &spread(201), &[0, 1, 2, 3, 4, 5, 6, 7], 359_940))]), "201 of 201 golden bananas · 8 of 8 boss keys · game clock 99:59"),
            ],
        ),
        (F_ZERO, [n64(&cups, "1 of 4 cups · Expert class"), n64(&all_cups, "4 of 4 cups · Master class")].concat()),
        (SMASH, [n64(&fighters, "10 of 12 fighters"), n64(&all_fighters, "12 of 12 fighters")].concat()),
        (PARTY, vec![("halfway", party_save(4321, 57), "57 stars · 4321 coins"), ("finished", party_save(99_999, 100), "100 stars · 99999 coins")]),
        (KART, vec![("halfway", kart_save([0x15, 0x05, 0x0A, 0x33]), "5 of 11 gold cups"), ("finished", kart_save([0x15, 0x15, 0x15, 0x11]), "11 of 11 gold cups")]),
        (
            PUNCH,
            vec![
                ("halfway", punch_save(&[(0, "ACE", [0x40, 0x43, 0x21, 0])]), "2 of 4 circuits"),
                ("finished", punch_save(&[(7, "0Z9AFLK1", [0x40, 0x41, 0x42, 0x43])]), "4 of 4 circuits"),
            ],
        ),
        (ACT_USA, act(true).to_vec()),
        (ACT_EUROPE, act(false).to_vec()),
        (FF1, vec![("halfway", ff1_save(b"HERO", 0, 19, [1, 0, 0, 2]), "HERO Lv. 20 · 2 of 4 orbs"), ("finished", ff1_save(b"WARR", 11, 49, [1; 4]), "WARR Lv. 50 · 4 of 4 orbs")]),
        (KIRBY, kirby(false).to_vec()),
        (KIRBY_REV_1, kirby(true).to_vec()),
        (
            WARIO_1,
            vec![
                ("halfway", wario_1_save(&[(0, 0x07AA, [0x01, 0x23, 0x45])]), "7 of 15 treasures · 12345 coins"),
                ("finished", wario_1_save(&[(2, 0xFFFE, [0x99, 0x99, 0x99])]), "15 of 15 treasures · 999999 coins"),
            ],
        ),
        (
            WARIO_2,
            vec![
                ("halfway", wario_2_save(&[(2, 7, 0x1_5555_5555_5555)]), "25 of 50 treasures"),
                ("finished", wario_2_save(&[(5, 9, (1 << 50) - 1)]), "50 of 50 treasures"),
                ("first part", wario_2_save(&[(0, 1, 0b111)]), "3 of 50 treasures"),
            ],
        ),
        (
            WARIO_3,
            vec![("8 KiB", wario_3_save(50, 0x2000), "50 of 100 treasures"), ("32 KiB", wario_3_save(100, 0x8000), "100 of 100 treasures")],
        ),
        (CARDS, vec![("halfway", cards_save(4, 6, 45), "4 medals · game clock 6:45"), ("finished", cards_save(8, 19, 30), "8 medals · game clock 19:30")]),
        (
            FORCE,
            vec![
                ("packed", force[0].clone(), "Chapter 4 · MAX Lv. 14"),
                ("odd bytes", odd(&force[0]), "Chapter 4 · MAX Lv. 14"),
                ("packed, finished", force[1].clone(), "Chapter 8 · MAX Lv. 32"),
                ("odd bytes, finished", odd(&force[1]), "Chapter 8 · MAX Lv. 32"),
            ],
        ),
    ];
    let mut out = Vec::new();
    for (first, saves) in made {
        let keys = LAYOUTS.iter().find(|(_, keys)| keys[0] == first).unwrap().1;
        for key in keys {
            out.extend(saves.iter().map(|(name, save, line)| Variant { key: *key, name, save: save.clone(), line }));
        }
    }
    out
}

fn rel(key: u32) -> &'static Release {
    case_knows::release(key, None).unwrap_or_else(|| panic!("{key:08X} is not a release"))
}

fn retro() -> impl Iterator<Item = &'static Release> {
    RELEASES.iter().filter(|r| r.kind as u32 >= BanjoTooie as u32)
}

fn system(key: u32) -> &'static str {
    LAYOUTS.iter().find(|(_, keys)| keys.contains(&key)).map_or("n64", |(system, _)| system)
}

fn be16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

fn be32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

fn le16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn total(b: &[u8]) -> u32 {
    b.iter().map(|x| *x as u32).sum()
}

fn put_bits(b: &mut [u8], at: usize, width: usize, value: u32) {
    for i in 0..width {
        let (byte, mask) = ((at + i) / 8, 1 << ((at + i) % 8));
        b[byte] = if value >> i & 1 != 0 { b[byte] | mask } else { b[byte] & !mask };
    }
}

/// Every four bytes the other way round.
fn turned(b: &[u8]) -> Vec<u8> {
    let mut b = b.to_vec();
    b.chunks_exact_mut(4).for_each(<[u8]>::reverse);
    b
}

/// An SRAM in mupen64plus's combined file.
fn combined(sram: &[u8]) -> Vec<u8> {
    let mut s = vec![0xFFu8; 0x48800];
    s[0x20800..0x28800].copy_from_slice(sram);
    s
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
    assert_eq!(read(rel(key), save, before), (Some(progress), memory.clone()));
    (card, memory)
}

/// The save says nothing: no line and no card.
#[track_caller]
fn nothing(key: u32, save: &[u8], why: &str) {
    let (progress, card, _) = read_with_card(rel(key), save, None);
    assert_eq!((progress, card), (None, None), "{why}");
}

fn marks(done: usize, of: usize) -> Vec<CardSection> {
    let items = (0..of).map(|i| CheckItem { code: "", got: i < done, color: None }).collect();
    vec![CardSection::Checklist { title: None, items, style: CheckStyle::Marks }]
}

fn bar(done: u16, of: u16) -> Vec<CardSection> {
    vec![CardSection::ProgressBar { label: "Progress", done, of, detail: None }]
}

/// `save` with one bit of `at` turned.
fn hurt(save: &[u8], at: usize) -> Vec<u8> {
    let mut s = save.to_vec();
    s[at] ^= 1;
    s
}

/// Each byte of `places` alone, damaged, leaves the save without a line.
#[track_caller]
fn each_guards(key: u32, save: &[u8], places: &[usize]) {
    for at in places {
        nothing(key, &hurt(save, *at), &format!("byte {at:#X} damaged"));
    }
}

/// Two good files and nothing known: no line. Then the one that changed is the one played, and stays it.
#[track_caller]
fn follows_the_file_that_changes(key: u32, places: [usize; 2], both: &[u8], second: (&[u8], &str), first: (&[u8], &str)) {
    let (progress, card, memory) = read_with_card(rel(key), both, None);
    assert_eq!((progress, card, memory.current), (None, None, None));
    assert!(places.iter().all(|i| memory.prints[*i] != 0), "{:?}", memory.prints);
    let memory = says_after(key, second.0, Some(&memory), second.1).1;
    assert_eq!(memory.current, Some(places[1]));
    assert_eq!(says_after(key, second.0, Some(&memory), second.1).1, memory, "nothing changed");
    assert_eq!(says_after(key, first.0, Some(&memory), first.1).1.current, Some(places[0]));
}

/// A second file whose sums are right but whose values the game can't have never takes the first one's place.
#[track_caller]
fn impossible_is_left_out(key: u32, places: [usize; 2], with_impossible: &[u8], both_good: &[u8], line: &str) {
    let good = read(rel(key), both_good, None).1;
    for before in [None, Some(&good)] {
        let memory = says_after(key, with_impossible, before, line).1;
        assert_eq!((memory.current, memory.prints[places[1]]), (Some(places[0]), 0));
    }
}

// Banjo-Tooie

/// Rare's sum over a file, both ways: a state of 33 bits that every byte stirs.
fn rare(b: &[u8]) -> (u32, u32) {
    let (mut state, mut shift, mut sums) = (0x1_3108_B3C1u64, 0u32, [0u32; 2]);
    let forwards = b.iter().map(|b| (0, 7, *b));
    let backwards = b.iter().rev().map(|b| (1, 3, *b));
    for (way, step, byte) in forwards.chain(backwards) {
        let fed = state + ((byte as u64) << (shift % 16));
        let rolled = (fed / 2 | (fed % 2) << 32) ^ (fed % (1 << 20)) << 12;
        let kept = rolled % (1 << 33);
        state = kept ^ (kept >> 20) % 4096;
        sums[way] ^= state as u32;
        shift += step;
    }
    (sums[0], sums[1])
}

fn seal_tooie(f: &mut [u8]) {
    let (a, b) = rare(&f[..0x1B8]);
    be32(f, 0x1B8, a);
    be32(f, 0x1BC, b);
}

/// Nine treble clefs and 54 of the others: 450 notes.
fn some_notes() -> Vec<usize> {
    (0..9).map(|clef| 16 + 17 * clef).chain((0..54).map(|n| n + n / 16)).collect()
}

fn tooie_file(number: u8, jiggies: &[usize], notes: &[usize], seconds: &[u16], europe: bool) -> Vec<u8> {
    let (jiggies_at, notes_at) = if europe { (0xC8 * 8 + 2, 0x108 * 8 + 1) } else { (0xCC * 8, 0x10B * 8 + 7) };
    let mut f = vec![0u8; 0x1C0];
    f[..4].copy_from_slice(b"KHJC");
    f[0x0A] = number;
    for (i, s) in seconds.iter().enumerate() {
        be16(&mut f, 0x0D + 2 * i, *s);
    }
    jiggies.iter().for_each(|n| put_bits(&mut f, jiggies_at + n, 1, 1));
    notes.iter().for_each(|n| put_bits(&mut f, notes_at + n, 1, 1));
    seal_tooie(&mut f);
    f
}

fn tooie_save(blocks: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x800];
    for (place, f) in blocks {
        s[0x100 + place * 0x1C0..][..0x1C0].copy_from_slice(f);
    }
    s
}

#[test]
fn banjo_tooie_counts_jiggies_and_notes_where_the_region_keeps_them() {
    for (key, europe) in [(TOOIE_USA, false), (TOOIE_EUROPE, true)] {
        let one = |jiggies: &[usize], notes: &[usize]| tooie_save(&[(0, tooie_file(1, jiggies, notes, &[0; 13], europe))]);
        says(key, &one(&[], &[]), "0 Jiggies · 0 notes · game clock 0:00");
        says(key, &one(&[0], &[0]), "1 Jiggy · 5 notes · game clock 0:00");
        says(key, &one(&[89], &[152]), "1 Jiggy · 20 notes · game clock 0:00");
        says(key, &one(&[0, 89], &[15, 16, 17]), "2 Jiggies · 30 notes · game clock 0:00");
        let mut beside = tooie_file(1, &[], &[], &[], europe);
        let (jiggies, notes) = if europe { (0xC8 * 8 + 2, 0x108 * 8 + 1) } else { (0xCC * 8, 0x10B * 8 + 7) };
        for bit in [jiggies - 1, jiggies + 90, notes - 1, notes + 153] {
            put_bits(&mut beside, bit, 1, 1);
        }
        seal_tooie(&mut beside);
        says(key, &tooie_save(&[(0, beside)]), "0 Jiggies · 0 notes · game clock 0:00");
    }
    let card = says(TOOIE_USA, &tooie_save(&[(2, tooie_file(2, &[1, 2, 3], &[], &[65_535; 13], false))]), "3 Jiggies · 0 notes · game clock 236:39");
    assert_eq!((card.sections, card.clock), (bar(3, 90), Some((236, 39))));
    // The sums pass with the other region's places too: the numbers are others, so only the ROM's own are taken.
    let usa = tooie_save(&[(0, tooie_file(1, &[0, 1, 2, 3], &some_notes(), &[], false))]);
    assert_ne!(read(rel(TOOIE_USA), &usa, None).0, read(rel(TOOIE_EUROPE), &usa, None).0);
}

#[test]
fn banjo_tooie_believes_only_whole_files_of_a_known_clock() {
    let file = tooie_file(1, &[5], &[], &[60], false);
    let save = tooie_save(&[(0, file.clone())]);
    says(TOOIE_USA, &save, "1 Jiggy · 0 notes · game clock 0:01");
    // The mark, a value, each of the two sums.
    each_guards(TOOIE_USA, &save, &[0x100, 0x103, 0x1CC, 0x2B7, 0x2B8, 0x2BB, 0x2BC, 0x2BF]);
    let with = |at: usize, value: u8| {
        let mut f = file.clone();
        f[at] = value;
        seal_tooie(&mut f);
        f
    };
    for number in [0, 4, 255] {
        nothing(TOOIE_USA, &tooie_save(&[(0, with(0x0A, number))]), "no such file");
    }
    nothing(TOOIE_USA, &tooie_save(&[(0, with(0, b'J'))]), "another mark, its sums right");
    for at in [0x27, 0x28] {
        nothing(TOOIE_USA, &tooie_save(&[(0, with(at, 1))]), "a 14th time: the clock isn't known");
        // Left out before the copies are compared: the good one is the file.
        says(TOOIE_USA, &tooie_save(&[(0, with(at, 1)), (3, file.clone())]), "1 Jiggy · 0 notes · game clock 0:01");
    }
    // One file twice is that file; two that differ are none, and the other file still counts.
    says(TOOIE_USA, &tooie_save(&[(0, file.clone()), (1, file.clone())]), "1 Jiggy · 0 notes · game clock 0:01");
    let other = tooie_file(1, &[5, 6], &[], &[60], false);
    nothing(TOOIE_USA, &tooie_save(&[(0, file.clone()), (1, other.clone())]), "file 1 twice, not alike");
    let third = tooie_file(3, &[1, 2, 3], &[], &[], false);
    let memory = says_after(TOOIE_USA, &tooie_save(&[(0, file), (1, other), (2, third)]), None, "3 Jiggies · 0 notes · game clock 0:00").1;
    assert_eq!((memory.current, memory.prints[0]), (Some(2), 0));
}

#[test]
fn banjo_tooie_follows_the_file_that_is_played() {
    let file = |number, jiggies: usize| tooie_file(number, &(0..jiggies).collect::<Vec<_>>(), &[], &[], false);
    let both = tooie_save(&[(0, file(1, 4)), (1, file(2, 7))]);
    // The game writes the file into the spare block and gives the old one up.
    let second = tooie_save(&[(0, file(1, 4)), (3, file(2, 8))]);
    let first = tooie_save(&[(1, file(1, 5)), (3, file(2, 8))]);
    follows_the_file_that_changes(TOOIE_USA, [0, 1], &both, (&second, "8 Jiggies · 0 notes · game clock 0:00"), (&first, "5 Jiggies · 0 notes · game clock 0:00"));
    let mut impossible = file(2, 7);
    impossible[0x28] = 9;
    seal_tooie(&mut impossible);
    impossible_is_left_out(TOOIE_USA, [0, 1], &tooie_save(&[(0, file(1, 4)), (1, impossible)]), &both, "4 Jiggies · 0 notes · game clock 0:00");
}

// Donkey Kong 64

const DK64_KEYS: [usize; 8] = [26, 74, 138, 168, 236, 292, 317, 380];

fn seal_dk64(f: &mut [u8]) {
    let sum = crc32fast::hash(&f[..0x1A8]);
    be32(f, 0x1A8, sum);
}

/// `n` golden bananas over the Kongs' levels, each full before the next.
fn spread(mut n: u32) -> Vec<(usize, usize, u32)> {
    let mut out = Vec::new();
    for (kong, level) in (0..5).flat_map(|k| (0..8).map(move |l| (k, l))) {
        let here = n.min(if (kong, level) == (3, 7) { 6 } else { 5 });
        out.push((kong, level, here));
        n -= here;
    }
    assert_eq!(n, 0);
    out
}

fn dk64_file(number: u8, bananas: &[(usize, usize, u32)], keys: &[usize], seconds: u32) -> Vec<u8> {
    let mut f = vec![0u8; 0x1AC];
    for (kong, level, n) in bananas {
        put_bits(&mut f, 2612 + 161 * kong + 3 * level, 3, *n);
    }
    put_bits(&mut f, 3308, 22, seconds);
    let mut f = turned(&f);
    keys.iter().for_each(|k| put_bits(&mut f, DK64_KEYS[*k], 1, 1));
    f[0x19E] |= 1 << 3;
    f[0x1A0] = f[0x1A0] & !0x0C | number << 2;
    seal_dk64(&mut f);
    f
}

fn dk64_save(blocks: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x800];
    for (place, f) in blocks {
        s[place * 0x1AC..][..0x1AC].copy_from_slice(f);
    }
    s[0x6B0..0x6EC].iter_mut().zip(1..).for_each(|(b, n)| *b = n);
    let sum = crc32fast::hash(&s[0x6B0..0x6EC]);
    be32(&mut s, 0x6EC, sum);
    s
}

#[test]
fn donkey_kong_64_adds_up_what_the_game_counts() {
    let one = |bananas: &[(usize, usize, u32)], keys: &[usize], seconds| dk64_save(&[(0, dk64_file(0, bananas, keys, seconds))]);
    let card = says(DK64, &one(&spread(100), &[0, 1, 2, 3], 45_240), "100 of 201 golden bananas · 4 of 8 boss keys · game clock 12:34");
    assert_eq!((card.sections, card.clock), (bar(100, 201), Some((12, 34))));
    says(DK64, &one(&[], &[], 0), "0 of 201 golden bananas · 0 of 8 boss keys · game clock 0:00");
    for kong in 0..5 {
        for level in 0..8 {
            says(DK64, &one(&[(kong, level, 5)], &[], 59), "5 of 201 golden bananas · 0 of 8 boss keys · game clock 0:00");
            let six = one(&[(kong, level, 6)], &[], 59);
            if (kong, level) == (3, 7) {
                says(DK64, &six, "6 of 201 golden bananas · 0 of 8 boss keys · game clock 0:00");
            } else {
                nothing(DK64, &six, "six in a level that has five");
            }
            nothing(DK64, &one(&[(kong, level, 7)], &[], 59), "seven");
        }
    }
    for key in 0..8 {
        says(DK64, &one(&[], &[key], 0x3F_FFFF), "0 of 201 golden bananas · 1 of 8 boss keys · game clock 1165:05");
    }
    // The flags of bananas found, all of them set: not what is counted.
    let mut f = dk64_file(0, &[], &[], 0);
    (400..640).for_each(|bit| put_bits(&mut f, bit, 1, 1));
    seal_dk64(&mut f);
    says(DK64, &dk64_save(&[(0, f)]), "0 of 201 golden bananas · 0 of 8 boss keys · game clock 0:00");
}

#[test]
fn donkey_kong_64_believes_only_whole_files_in_use() {
    let file = dk64_file(1, &spread(12), &[3], 600);
    let save = dk64_save(&[(2, file.clone())]);
    says(DK64, &save, "12 of 201 golden bananas · 1 of 8 boss keys · game clock 0:10");
    each_guards(DK64, &save, &[0x6B0, 0x6EB, 0x6EC, 0x6EF, 2 * 0x1AC, 2 * 0x1AC + 0x1A7, 2 * 0x1AC + 0x1A8, 2 * 0x1AC + 0x1AB]);
    let mut unused = file.clone();
    unused[0x19E] &= !8;
    seal_dk64(&mut unused);
    nothing(DK64, &dk64_save(&[(2, unused)]), "not in use");
    nothing(DK64, &dk64_save(&[(0, dk64_file(3, &spread(12), &[], 600))]), "the spare");
    says(DK64, &dk64_save(&[(0, dk64_file(3, &spread(99), &[], 600)), (2, file.clone())]), "12 of 201 golden bananas · 1 of 8 boss keys · game clock 0:10");
    says(DK64, &dk64_save(&[(0, file.clone()), (3, file.clone())]), "12 of 201 golden bananas · 1 of 8 boss keys · game clock 0:10");
    nothing(DK64, &dk64_save(&[(0, file), (3, dk64_file(1, &spread(13), &[3], 600))]), "one file twice, not alike");
}

#[test]
fn donkey_kong_64_follows_the_file_that_is_played() {
    let file = |number, n| dk64_file(number, &spread(n), &[], 60);
    let both = dk64_save(&[(0, file(0, 10)), (1, file(1, 20))]);
    let second = dk64_save(&[(0, file(0, 10)), (3, file(1, 21))]);
    let first = dk64_save(&[(2, file(0, 11)), (3, file(1, 21))]);
    let line = |n| format!("{n} of 201 golden bananas · 0 of 8 boss keys · game clock 0:01");
    follows_the_file_that_changes(DK64, [0, 1], &both, (&second, &line(21)), (&first, &line(11)));
    let impossible = dk64_save(&[(0, file(0, 10)), (1, dk64_file(1, &[(0, 0, 7)], &[], 60))]);
    impossible_is_left_out(DK64, [0, 1], &impossible, &both, &line(10));
}

// F-Zero X

fn f_zero_copy(cups: [u8; 4]) -> [u8; 16] {
    let mut c = [0u8; 16];
    c[..8].copy_from_slice(b"F-ZERO X");
    c[0x0A..0x0E].copy_from_slice(&cups);
    let sum = total(&c[..0x0E]) as u16;
    be16(&mut c, 0x0E, sum);
    c
}

fn f_zero_save(main: Option<[u8; 4]>, copy: Option<[u8; 4]>) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    for (at, cups) in [(0, main), (0x19E0, copy)] {
        if let Some(cups) = cups {
            s[at..at + 16].copy_from_slice(&f_zero_copy(cups));
        }
    }
    s
}

#[test]
fn f_zero_x_names_the_hardest_class_and_the_cups_won_in_it() {
    for (cups, line, done) in [
        ([0, 0, 0, 0], "0 of 4 cups", 0),
        ([1, 0, 0, 0], "1 of 4 cups · Novice class", 1),
        ([2, 1, 0, 2], "2 of 4 cups · Standard class", 2),
        ([3, 2, 1, 0], "1 of 4 cups · Expert class", 1),
        ([3, 3, 1, 0], "2 of 4 cups · Expert class", 2),
        ([0, 4, 4, 4], "3 of 4 cups · Master class", 3),
        ([4, 4, 4, 4], "4 of 4 cups · Master class", 4),
    ] {
        assert_eq!(says(F_ZERO, &f_zero_save(Some(cups), None), line).sections, marks(done, 4));
        for i in 0..4 {
            let mut past = cups;
            past[i] = 5;
            nothing(F_ZERO, &f_zero_save(Some(past), Some(past)), "no fifth class");
        }
    }
}

#[test]
fn f_zero_x_takes_its_copy_when_the_first_is_damaged() {
    let save = f_zero_save(Some([2, 0, 0, 0]), Some([1, 1, 0, 0]));
    says(F_ZERO, &save, "1 of 4 cups · Standard class");
    for at in [0, 7, 9, 0x0A, 0x0D, 0x0E, 0x0F] {
        says(F_ZERO, &hurt(&save, at), "2 of 4 cups · Novice class");
        nothing(F_ZERO, &hurt(&hurt(&save, at), 0x19E0 + at), "both damaged");
    }
    // Another name, its sum right.
    let mut other = save;
    for at in [0, 0x19E0] {
        other[at + 7] = b'Y';
        let sum = total(&other[at..at + 0x0E]) as u16;
        be16(&mut other, at + 0x0E, sum);
    }
    nothing(F_ZERO, &other, "another game's name");
}

/// Puts `copy` into `s` at `at`, each four bytes the other way round.
fn put_turned(s: &mut [u8], at: usize, copy: &[u8]) {
    s[at..at + copy.len()].copy_from_slice(&turned(copy));
}

/// A good copy in each byte order: they count only when they say the same.
#[test]
fn an_n64_save_that_reads_in_both_orders_has_to_say_the_same_in_both() {
    let f_zero = |cups: [u8; 4], other: [u8; 4]| {
        let mut s = f_zero_save(Some(cups), None);
        put_turned(&mut s, 0x19E0, &f_zero_copy(other));
        s
    };
    let smash = |fighters: u16, other: u16| {
        let mut s = smash_save(Some(fighters), None);
        put_turned(&mut s, 0x5F0, &smash_copy(other));
        s
    };
    let alone = |s: Vec<u8>, from: usize, len: usize| {
        let mut s = s;
        s[from..from + len].fill(0);
        s
    };
    let (one, two) = ([3, 0, 0, 0], [4, 4, 0, 0]);
    let cases = [
        (F_ZERO, f_zero(one, two), 0x19E0, 16, f_zero(one, one), f_zero(one, [5, 0, 0, 0]), "1 of 4 cups · Expert class", "2 of 4 cups · Master class"),
        (SMASH, smash(0x0010, 0x0C00), 0x5F0, 0x5F0, smash(0x0010, 0x0010), smash(0x0010, 0), "9 of 12 fighters", "10 of 12 fighters"),
    ];
    for (key, conflict, at, len, same, invalid, first, second) in cases {
        for wrap in [|s: &[u8]| s.to_vec(), combined] {
            says(key, &wrap(&alone(conflict.clone(), at, len)), first);
            says(key, &wrap(&alone(conflict.clone(), 0, len)), second);
            nothing(key, &wrap(&conflict), "the two orders say different things");
            says(key, &wrap(&same), first);
        }
        if key == F_ZERO {
            says(key, &invalid, first);
        }
    }
    // The turned copy has sums that are right and a value the game can't have: it isn't there.
    let mut impossible = smash_copy(0x0C00);
    impossible[0x45C + 0x14] = 11;
    seal_smash(&mut impossible);
    let mut s = smash_save(Some(0x0010), None);
    put_turned(&mut s, 0x5F0, &impossible);
    says(SMASH, &s, "9 of 12 fighters");
}

// Super Smash Bros.

fn seal_smash(c: &mut [u8]) {
    let mut sum = 0u64;
    for (i, b) in c[..0x5E8].iter().enumerate() {
        sum += *b as u64 * (i as u64 + 1);
    }
    be32(c, 0x5E8, sum as u32);
}

fn smash_copy(fighters: u16) -> Vec<u8> {
    let mut c = vec![0u8; 0x5F0];
    be16(&mut c, 0x458, fighters);
    for (i, record) in c[0x45C..0x5DC].chunks_exact_mut(0x20).enumerate() {
        (record[0x0C], record[0x14], record[0x1C], record[0x1D]) = (i as u8 % 6, 10, i as u8 % 11, i as u8 % 2);
    }
    be16(&mut c, 0x5E4, 0x029A);
    seal_smash(&mut c);
    c
}

fn smash_save(main: Option<u16>, copy: Option<u16>) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    for (at, fighters) in [(0, main), (0x5F0, copy)] {
        if let Some(fighters) = fighters {
            s[at..at + 0x5F0].copy_from_slice(&smash_copy(fighters));
        }
    }
    s
}

#[test]
fn super_smash_bros_counts_the_fighters_won() {
    for (won, line) in [(0u16, "8 of 12 fighters"), (0x0010, "9 of 12 fighters"), (0x0480, "10 of 12 fighters"), (0xF36F, "8 of 12 fighters"), (0xFFFF, "12 of 12 fighters")] {
        let card = says(SMASH, &smash_save(Some(won), Some(won)), line);
        assert_eq!(card.sections, bar(8 + (won & 0x0C90).count_ones() as u16, 12));
    }
    let (a, b) = (smash_save(Some(0x0080), None), smash_save(None, Some(0x0080)));
    says(SMASH, &a, "9 of 12 fighters");
    says(SMASH, &b, "9 of 12 fighters");
    each_guards(SMASH, &a, &[0, 0x458, 0x5E4, 0x5E5, 0x5E7, 0x5E8, 0x5EB]);
    nothing(SMASH, &smash_save(Some(0x0080), Some(0x0090)), "two good copies that differ");
    says(SMASH, &hurt(&smash_save(Some(0x0080), Some(0x0090)), 3), "10 of 12 fighters");
}

#[test]
fn super_smash_bros_believes_only_the_usas_own_block() {
    let with = |change: &dyn Fn(&mut [u8])| {
        let mut c = smash_copy(0x0080);
        change(&mut c);
        seal_smash(&mut c);
        let mut s = vec![0u8; 0x8000];
        s[..0x5F0].copy_from_slice(&c);
        s
    };
    says(SMASH, &with(&|_| ()), "9 of 12 fighters");
    for record in 0..12 {
        for (field, most) in [(0x0C, 5), (0x14, 10), (0x1C, 10), (0x1D, 1)] {
            let at = 0x45C + 0x20 * record + field;
            says(SMASH, &with(&|c| c[at] = most), "9 of 12 fighters");
            nothing(SMASH, &with(&|c| c[at] = most + 1), "a record the game can't have");
        }
    }
    nothing(SMASH, &with(&|c| be16(c, 0x5E4, 0)), "no mark");
    nothing(SMASH, &with(&|c| be32(c, 0x5E4, 0x0200_029A)), "Europe's block");
    // One byte and its sum in an otherwise empty chip.
    let mut lone = vec![0u8; 0x8000];
    lone[0x459] = 0x10;
    be32(&mut lone, 0x5E8, 17_824);
    nothing(SMASH, &lone, "a right sum without the mark");
    for key in SMASH_ELSEWHERE {
        for save in [smash_save(Some(0x0C90), Some(0x0C90)), turned(&smash_save(Some(0x0C90), None)), combined(&smash_save(Some(0x0C90), None))] {
            says(SMASH, &save, "12 of 12 fighters");
            nothing(key, &save, "not this region's block");
        }
    }
}

// Mario Party

fn party_save(coins: u32, stars: u16) -> Vec<u8> {
    let mut s = vec![0u8; 0x200];
    s[..8].copy_from_slice(b"HUDSON\0\0");
    s[8] = 0x12;
    be32(&mut s, 0x48, coins);
    be16(&mut s, 0x4C, stars);
    seal_party(&mut s);
    s
}

fn seal_party(s: &mut [u8]) {
    let sum = total(&s[8..0x1F8]) as u16;
    be16(s, 0x1F8, sum);
}

#[test]
fn mario_party_says_its_stars_and_coins() {
    let card = says(PARTY, &party_save(300, 0), "0 stars · 300 coins");
    assert_eq!((card.sections, card.clock), (Vec::new(), None));
    says(PARTY, &party_save(1, 1), "1 star · 1 coin");
    says(PARTY, &party_save(99_999, 100), "100 stars · 99999 coins");
    nothing(PARTY, &party_save(100_000, 100), "too many coins");
    nothing(PARTY, &party_save(300, 101), "too many stars");
    let save = party_save(4321, 57);
    each_guards(PARTY, &save, &[0, 5, 7, 8, 0x48, 0x4B, 0x4D, 0x1F7, 0x1F8, 0x1F9]);
    for number in [0u8, 5] {
        let mut second = save.clone();
        second[8] = number;
        seal_party(&mut second);
        nothing(PARTY, &second, "another Mario Party");
    }
    let mut hull = vec![0u8; 0x200];
    hull[..6].copy_from_slice(b"HUDSON");
    nothing(PARTY, &hull, "a name and zeros");
}

// Super Mario Kart

const NO_TIME: [u8; 3] = [0x99, 0x59, 0x0A];

fn kart_save(cups: [u8; 4]) -> Vec<u8> {
    let mut s = vec![0u8; 0x800];
    for i in 0..20 {
        // The first course has been driven: 1:02.34 by driver 3, then 9:59.99 by driver 7.
        let times = if i == 0 { [[0x34, 0x02, 0x31], [0x99, 0x59, 0x79], NO_TIME, NO_TIME, NO_TIME, [0x34, 0x02, 0x31]] } else { [NO_TIME; 6] };
        kart_record(&mut s, i, times);
    }
    s[0x7F2..0x7F6].copy_from_slice(&cups);
    seal_kart(&mut s);
    s
}

fn kart_record(s: &mut [u8], i: usize, times: [[u8; 3]; 6]) {
    let at = 0x660 + 0x14 * i;
    s[at + 2..at + 0x14].copy_from_slice(&times.concat());
    let sum = total(&s[at + 2..at + 0x14]) as u16;
    le16(s, at, sum);
}

fn seal_kart(s: &mut [u8]) {
    let word = |at: usize| s[at] as u16 | (s[at + 1] as u16) << 8;
    let sum = word(0x7F2).wrapping_add(word(0x7F4));
    le16(s, 0x7F0, sum);
}

#[test]
fn super_mario_kart_counts_gold_cups_only() {
    assert_eq!(says(KART, &kart_save([0x15, 0x05, 0x0A, 0x33]), "5 of 11 gold cups").sections, bar(5, 11));
    for (cups, gold) in [([0x08, 0, 0, 0], 0), ([1, 0, 0, 0], 1), ([0, 4, 0, 0], 1), ([0, 0, 0, 0x10], 1), ([0x3F, 0x2A, 0x3F, 0x32], 0), ([0x15, 0x15, 0x15, 0x11], 11)] {
        says(KART, &kart_save(cups), &format!("{gold} of 11 gold cups"));
    }
    nothing(KART, &kart_save([0; 4]), "no cup yet");
    for cups in [[0x40, 1, 0, 0], [1, 0x80, 0, 0], [1, 0, 0, 0x04], [1, 0, 0, 0x08], [1, 0, 0, 0x40]] {
        nothing(KART, &kart_save(cups), "a cup the game doesn't have");
    }
}

#[test]
fn super_mario_kart_needs_every_record_table() {
    let save = kart_save([0x15, 0, 0, 0]);
    says(KART, &save, "3 of 11 gold cups");
    each_guards(KART, &save, &[0x7F0, 0x7F1, 0x7F2, 0x7F4, 0x660, 0x661, 0x662]);
    for i in 0..20 {
        let mut zero = save.clone();
        kart_record(&mut zero, i, [[0; 3]; 6]);
        nothing(KART, &zero, "a table never written");
        for time in [[0x9A, 0x59, 0x0A], [0xA0, 0, 0], [0, 0x60, 0], [0, 0x5A, 0], [0, 0, 0x0A], [0x98, 0x59, 0x0A]] {
            for place in [0, 5] {
                let mut times = [NO_TIME; 6];
                times[place] = time;
                let mut wrong = save.clone();
                kart_record(&mut wrong, i, times);
                nothing(KART, &wrong, "no time");
            }
        }
        nothing(KART, &hurt(&save, 0x660 + 0x14 * i), "a table's sum");
    }
    // The Grand Prix alone: the tables aren't there yet.
    let mut prix = save;
    prix[0x660..0x7F0].fill(0);
    nothing(KART, &prix, "no Time Trial yet");
}

// Super Punch-Out!!

fn seal_punch(s: &mut [u8], i: usize) {
    let from = 0x100 + 0x80 * i + 4;
    let mut sum = s[from] as u32;
    for at in from + 1..from + 0x7C {
        sum += s[at] as u32 + at as u32 - 4;
    }
    le16(s, from - 3, sum as u16 ^ 0xFF);
}

/// The whole 8 KiB: the profiles of `files` (place, name, a byte per circuit), the others as the game leaves them.
fn punch_save(files: &[(usize, &str, [u8; 4])]) -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    for i in 0..8 {
        let at = 0x100 + 0x80 * i;
        s[at + 8] = 0x80;
        if let Some((_, name, circuits)) = files.iter().find(|f| f.0 == i) {
            s[at] = 1;
            s[at + 8..at + 0x10].fill(0xEF);
            for (place, c) in name.bytes().enumerate() {
                s[at + 8 + place] = if c.is_ascii_digit() { c - b'0' } else { c - b'A' + 10 };
            }
            s[at + 0x10..at + 0x14].copy_from_slice(circuits);
        }
        seal_punch(&mut s, i);
    }
    s
}

#[test]
fn super_punch_out_counts_circuits_with_four_wins() {
    let card = says(PUNCH, &punch_save(&[(0, "ACE", [0x40, 0x43, 0x33, 0x10])]), "2 of 4 circuits");
    assert_eq!(card.sections, marks(2, 4));
    says(PUNCH, &punch_save(&[(0, "ACE", [0x10, 0, 0, 0])]), "0 of 4 circuits");
    for i in 0..8 {
        let memory = says_after(PUNCH, &punch_save(&[(i, "ACE", [0x43, 0, 0, 0])]), None, "1 of 4 circuits").1;
        assert_eq!((memory.current, memory.prints.len()), (Some(i), 8));
        assert_eq!(memory.prints.iter().filter(|p| **p != 0).count(), 1);
    }
    let change = |at: usize, value: u8| {
        let mut s = punch_save(&[(0, "ACE", [0x40, 0, 0, 0])]);
        s[at] = value;
        seal_punch(&mut s, 0);
        s
    };
    for (at, value) in [(0x110, 0x50), (0x113, 0x04), (0x112, 0xF0)] {
        nothing(PUNCH, &change(at, value), "no such circuit");
    }
    for (at, value) in [(0x108, 0x80), (0x108, 0x24), (0x108, 0xEF), (0x10C, 0x00), (0x109, 0x7F)] {
        nothing(PUNCH, &change(at, value), "no such name");
    }
}

#[test]
fn super_punch_out_believes_only_whole_profiles_in_use() {
    let save = punch_save(&[(3, "Z9", [0x40, 0, 0, 0])]);
    says(PUNCH, &save, "1 of 4 circuits");
    each_guards(PUNCH, &save, &[0x280, 0x281, 0x282, 0x284, 0x288, 0x290, 0x2FF]);
    let mut twice = save.clone();
    twice[0x280] = 2;
    nothing(PUNCH, &twice, "in use is 1, nothing else");
    // The game's own unused profiles have right sums: with "in use" set they still have no name.
    let mut unused = punch_save(&[]);
    for i in 0..8 {
        unused[0x100 + 0x80 * i] = 1;
    }
    nothing(PUNCH, &unused, "unused profiles");
    let mut empty = vec![0u8; 0x2000];
    empty[0x100] = 1;
    seal_punch(&mut empty, 0);
    nothing(PUNCH, &empty, "a profile of zeros");
    nothing(PUNCH, &punch_save(&[(0, "ACE", [0x40; 4])])[..0x800], "a chip of 2 KiB");
}

#[test]
fn super_punch_out_follows_the_profile_that_is_played() {
    for i in 1..8 {
        let save = |a: u8, b: u8| punch_save(&[(0, "A", [a, 0, 0, 0]), (i, "B", [b, 0x40, 0, 0])]);
        follows_the_file_that_changes(PUNCH, [0, i], &save(0x10, 0x10), (&save(0x10, 0x40), "2 of 4 circuits"), (&save(0x40, 0x40), "1 of 4 circuits"));
        impossible_is_left_out(PUNCH, [0, i], &save(0x10, 0x50), &save(0x10, 0x10), "0 of 4 circuits");
    }
}

// ActRaiser

fn seal_act(s: &mut [u8]) {
    let words: Vec<u16> = s[..0x1FEC].chunks_exact(2).map(|w| w[0] as u16 | (w[1] as u16) << 8).collect();
    le16(s, 0x1FEC, words.iter().map(|w| *w as u32).sum::<u32>() as u16);
    le16(s, 0x1FEE, words.iter().fold(0, |a, w| a ^ w));
}

fn act_save(name: &str, level: u8, usa: bool) -> Vec<u8> {
    let (name_at, level_at) = if usa { (0x1439, 0x1442) } else { (0x143B, 0x1444) };
    let mut s = vec![0u8; 0x2000];
    s[0x10] = 0x5A;
    s[name_at..name_at + name.len()].copy_from_slice(name.as_bytes());
    s[level_at] = level;
    seal_act(&mut s);
    s
}

#[test]
fn actraiser_reads_only_its_own_regions_places() {
    for (key, usa) in [(ACT_USA, true), (ACT_EUROPE, false), (0xA27E_2664, false), (0x29A7_8AF9, false)] {
        let card = says(key, &act_save("HERO", 9, usa), "HERO Lv. 9");
        assert_eq!((card.sections, card.clock), (Vec::new(), None));
        says(key, &act_save("A", 1, usa), "A Lv. 1");
        nothing(key, &act_save("HERO", 9, !usa), "the other region's save");
        for level in [0, 18, 255] {
            nothing(key, &act_save("HERO", level, usa), "no such level");
        }
        for name in ["", " ", "HE\x7F", "\u{e9}", "A\0B"] {
            nothing(key, &act_save(name, 9, usa), "no name");
        }
    }
    let save = act_save("HERO", 9, true);
    each_guards(ACT_USA, &save, &[0, 0x1439, 0x1442, 0x1FEB, 0x1FEC, 0x1FED, 0x1FEE, 0x1FEF]);
    // Two words changed so that their sum stays: only the XOR sees it.
    let mut moved = save.clone();
    (moved[0x20], moved[0x22]) = (1, 1);
    seal_act(&mut moved);
    (moved[0x20], moved[0x22]) = (2, 0);
    nothing(ACT_USA, &moved, "the XOR");
    // And two changed alike: only the sum does.
    let mut alike = save;
    (alike[0x20], alike[0x22]) = (1, 1);
    nothing(ACT_USA, &alike, "the sum");
    nothing(ACT_USA, &vec![0; 0x2000], "an empty chip, its sums right");
}

// Final Fantasy

/// The game's own loop: each byte added in 8 bits with the carry of the one before.
fn ff1_loop(b: &[u8]) -> u8 {
    let (mut sum, mut carry) = (0u8, false);
    for x in b {
        let (a, one) = sum.overflowing_add(*x);
        let (a, two) = a.overflowing_add(carry as u8);
        (sum, carry) = (a, one || two);
    }
    sum
}

fn seal_ff1(s: &mut [u8]) {
    let check = (0..=255).find(|check| {
        s[0x4FD] = *check;
        ff1_loop(&s[0x400..0x800]) == 0xFF
    });
    assert!(check.is_some());
}

fn ff1_save(name: &[u8; 4], class: u8, level: u8, orbs: [u8; 4]) -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    s[0x432..0x436].copy_from_slice(&orbs);
    s[0x4FE..0x500].copy_from_slice(&[0x55, 0xAA]);
    s[0x500] = class;
    for (at, c) in name.iter().enumerate() {
        s[0x502 + at] = match c {
            b' ' => 0xFF,
            b'0'..=b'9' => c - b'0' + 0x80,
            b'a'..=b'z' => c - b'a' + 0xA4,
            b'A'..=b'Z' => c - b'A' + 0x8A,
            _ => *c,
        };
    }
    s[0x526] = level;
    seal_ff1(&mut s);
    s
}

#[test]
fn final_fantasy_says_the_first_of_the_party_and_the_orbs() {
    let card = says(FF1, &ff1_save(b"HERO", 0, 19, [1, 0, 0, 2]), "HERO Lv. 20 · 2 of 4 orbs");
    assert_eq!((card.sections, card.clock), (marks(2, 4), None));
    says(FF1, &ff1_save(b"Bo  ", 11, 0, [0; 4]), "Bo Lv. 1 · 0 of 4 orbs");
    for i in 0..4 {
        for value in [1, 2, 0xFF] {
            let mut orbs = [0; 4];
            orbs[i] = value;
            says(FF1, &ff1_save(b"AZ09", 5, 49, orbs), "AZ09 Lv. 50 · 1 of 4 orbs");
        }
    }
    nothing(FF1, &ff1_save(b"HERO", 12, 19, [0; 4]), "no such class");
    nothing(FF1, &ff1_save(b"HERO", 0, 50, [0; 4]), "no such level");
    nothing(FF1, &ff1_save(b"    ", 0, 19, [0; 4]), "no name");
    nothing(FF1, &ff1_save(b"HE\x01O", 0, 19, [0; 4]), "no letter");
}

#[test]
fn final_fantasy_adds_up_as_the_game_does() {
    let save = ff1_save(b"HERO", 0, 19, [1, 0, 0, 2]);
    each_guards(FF1, &save, &[0x400, 0x432, 0x4FD, 0x4FE, 0x4FF, 0x502, 0x526, 0x7FE]);
    // The last byte 0xFF in place of 0: alike to a sum taken modulo 255, not to the game's loop.
    let mut last = save.clone();
    last[0x7FF] = 0xFF;
    assert_eq!([&save, &last].map(|s| total(&s[0x400..0x800]) % 255), [0, 0]);
    nothing(FF1, &last, "the last carry is dropped");
    let mut unmarked = save;
    unmarked[0x4FF] = 0;
    seal_ff1(&mut unmarked);
    nothing(FF1, &unmarked, "no mark");
}

// Kirby's Adventure

fn seal_kirby(c: &mut [u8]) {
    c[0] = total(&c[2..]) as u8;
    c[1] = c[2..].iter().fold(0, |a, b| a ^ b);
}

fn kirby_copy(doors: u8, level: u8) -> Vec<u8> {
    let mut c = vec![0u8; 0x26];
    (c[2], c[3]) = (doors, level);
    let single = [0x14usize, 0x15, 0x16, 0x17, 0x18, 0x19].map(|at| at * 8 + 7);
    let whole = (0x04..0x0A).chain(0x0C..0x12).flat_map(|at| (0..8).map(move |bit| at * 8 + bit));
    let left = doors.saturating_sub(level >> 3 & 1) as usize;
    single.into_iter().chain(whole).take(left).for_each(|bit| put_bits(&mut c, bit, 1, 1));
    seal_kirby(&mut c);
    c
}

fn kirby_places(rev_1: bool) -> (usize, usize) {
    if rev_1 { (0x1903, 0x19E8) } else { (0x1915, 0x19FA) }
}

/// The chip with `files` (place, doors, level), each with its copy, and the file chosen last.
fn kirby_save(files: &[(usize, u8, u8)], chosen: u8, rev_1: bool) -> Vec<u8> {
    let (at, chosen_at) = kirby_places(rev_1);
    let mut s = vec![0u8; 0x2000];
    for i in 0..3 {
        let (doors, level) = files.iter().find(|f| f.0 == i).map_or((0, 0), |f| (f.1, f.2));
        let copy = kirby_copy(doors, level);
        s[at + 0x4C * i..][..0x4C].copy_from_slice(&[copy.clone(), copy].concat());
    }
    s[chosen_at] = chosen;
    s
}

#[test]
fn kirbys_adventure_says_the_share_of_the_doors() {
    for (key, rev_1) in [(KIRBY, false), (KIRBY_REV_1, true), (0x2C08_8DC5, true)] {
        for (doors, level, percent) in [(1, 1, 1), (2, 1, 3), (32, 4, 50), (33, 8, 51), (62, 7, 96), (63, 8, 100), (63, 9, 100)] {
            let card = says(key, &kirby_save(&[(0, doors, level)], 0, rev_1), &format!("{percent}% complete"));
            assert_eq!(card.sections, bar(percent, 100));
        }
        for (doors, level) in [(0, 0), (63, 7), (63, 10), (64, 8), (255, 9)] {
            nothing(key, &kirby_save(&[(0, doors, level)], 0, rev_1), "no such file");
        }
        nothing(key, &kirby_save(&[(0, 32, 4)], 0, !rev_1), "the other version's places");
        // The doors' own bits have to be as many.
        let (at, _) = kirby_places(rev_1);
        let mut one_more = kirby_copy(32, 4);
        put_bits(&mut one_more, 0x0C * 8 + 7, 1, 1);
        seal_kirby(&mut one_more);
        let mut s = kirby_save(&[], 0, rev_1);
        s[at..at + 0x26].copy_from_slice(&one_more);
        nothing(key, &s, "32 doors and 33 bits");
        // The wind of Butter Building is no part of the save.
        for wind in [1, 0x80, 0xFF] {
            let mut s = kirby_save(&[(0, 32, 4)], 0, rev_1);
            s[0x18D0] = wind;
            says(key, &s, "50% complete");
        }
    }
}

#[test]
fn kirbys_adventure_takes_the_copy_and_the_chosen_file() {
    for (key, rev_1) in [(KIRBY, false), (KIRBY_REV_1, true)] {
        let (at, chosen_at) = kirby_places(rev_1);
        for i in 0..3 {
            let save = kirby_save(&[(i, 16, 3)], i as u8, rev_1);
            let file = at + 0x4C * i;
            for byte in [0, 1, 2, 4, 0x25] {
                assert_eq!(says_after(key, &hurt(&save, file + byte), None, "25% complete").1.current, Some(i));
                nothing(key, &hurt(&hurt(&save, file + byte), file + 0x26 + byte), "both damaged");
            }
        }
        // Two bytes changed so that their sum stays (only the XOR sees it), and so that the XOR stays.
        let mut c = kirby_copy(16, 3);
        (c[0x20], c[0x21]) = (1, 1);
        seal_kirby(&mut c);
        for pair in [(2, 0), (3, 3)] {
            (c[0x20], c[0x21]) = pair;
            let mut s = kirby_save(&[], 0, rev_1);
            s[at..at + 0x26].copy_from_slice(&c);
            nothing(key, &s, "one of the two sums");
        }
        let two = |chosen| kirby_save(&[(0, 16, 3), (2, 32, 4)], chosen, rev_1);
        for (chosen, line) in [(0, "25% complete"), (2, "50% complete")] {
            let memory = says_after(key, &two(chosen), None, line).1;
            assert_eq!((memory.current, memory.prints.iter().filter(|p| **p != 0).count()), (Some(chosen as usize), 2));
        }
        // An empty file or none chosen: the one that changes.
        for chosen in [1, 3, 0xFF] {
            let with = |first, third| kirby_save(&[(0, first, 3), (2, third, 4)], chosen, rev_1);
            follows_the_file_that_changes(key, [0, 2], &with(16, 32), (&with(16, 48), "75% complete"), (&with(8, 48), "12% complete"));
        }
        let mut other = two(2);
        other[chosen_at] = 0;
        says(key, &other, "25% complete");
        let impossible = kirby_save(&[(0, 16, 3), (2, 63, 4)], 2, rev_1);
        impossible_is_left_out(key, [0, 2], &impossible, &two(2), "25% complete");
    }
}

// Wario Land: Super Mario Land 3

fn wario_1_file(treasures: u16, coins: [u8; 3]) -> Vec<u8> {
    let mut f = vec![0u8; 0x20];
    f[..4].copy_from_slice(&[0x19, 0x64, 0x39, 0x57]);
    f[5..8].copy_from_slice(&coins);
    f[0x0B] = 1;
    f[0x0E..0x10].copy_from_slice(&treasures.to_le_bytes());
    f
}

fn wario_1_save(files: &[(usize, u16, [u8; 3])]) -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    for (i, treasures, coins) in files {
        wario_1_put(&mut s, *i, &wario_1_file(*treasures, *coins));
    }
    s
}

fn wario_1_put(s: &mut [u8], i: usize, f: &[u8]) {
    s[0x40 * i..][..0x40].copy_from_slice(&[f, f].concat());
    s[0xC0 + i] = total(f) as u8;
}

#[test]
fn wario_land_counts_treasures_and_coins() {
    let card = says(WARIO_1, &wario_1_save(&[(1, 0b1010, [0, 0, 1])]), "2 of 15 treasures · 1 coin");
    assert_eq!(card.sections, bar(2, 15));
    says(WARIO_1, &wario_1_save(&[(0, 0xFFFF, [0x99, 0x99, 0x99])]), "15 of 15 treasures · 999999 coins");
    says(WARIO_1, &wario_1_save(&[(0, 1, [0, 0, 0])]), "0 of 15 treasures · 0 coins");
    for coins in [[0x0A, 0, 0], [0, 0xA0, 0], [0, 0, 0x1F]] {
        nothing(WARIO_1, &wario_1_save(&[(0, 0, coins)]), "no number");
    }
    for i in 0..3 {
        let save = wario_1_save(&[(i, 0x0100, [0, 1, 0])]);
        let line = "1 of 15 treasures · 100 coins";
        for at in [0, 3, 6, 0x0F, 0x1F] {
            let (first, copy) = (0x40 * i + at, 0x40 * i + 0x20 + at);
            says(WARIO_1, &hurt(&save, first), line);
            says(WARIO_1, &hurt(&save, copy), line);
            nothing(WARIO_1, &hurt(&hurt(&save, first), copy), "both damaged");
        }
        nothing(WARIO_1, &hurt(&save, 0xC0 + i), "the sum");
        for (at, value) in [(0x0B, 0), (0, 0x18)] {
            let mut f = wario_1_file(0x0100, [0, 1, 0]);
            f[at] = value;
            let mut s = wario_1_save(&[]);
            wario_1_put(&mut s, i, &f);
            nothing(WARIO_1, &s, "an empty file or another mark, the sum right");
        }
    }
}

#[test]
fn wario_land_follows_the_file_that_is_played() {
    let save = |a: u16, b: u16| wario_1_save(&[(0, a, [0; 3]), (2, b, [0; 3])]);
    follows_the_file_that_changes(WARIO_1, [0, 2], &save(2, 2), (&save(2, 6), "2 of 15 treasures · 0 coins"), (&save(14, 6), "3 of 15 treasures · 0 coins"));
    let impossible = wario_1_save(&[(0, 2, [0; 3]), (2, 2, [0, 0, 0x0A])]);
    impossible_is_left_out(WARIO_1, [0, 2], &impossible, &save(2, 2), "1 of 15 treasures · 0 coins");
}

// Wario Land II

/// The six saves in the game's order: where, the sum's place, its length, the part that goes on and its sum.
const WARIO_2_SAVES: [(usize, usize, usize, Option<(usize, usize)>); 6] = [
    (0x0400, 0x01, 0x33, None),
    (0x1400, 0x03, 0x33, None),
    (0x0600, 0x05, 0x159, Some((0x2000, 0x0D))),
    (0x1600, 0x07, 0x159, Some((0x2000, 0x0D))),
    (0x0800, 0x09, 0x159, Some((0x5000, 0x13))),
    (0x1800, 0x0B, 0x159, Some((0x5000, 0x13))),
];

fn wario_2_put(s: &mut [u8], save: usize, count: u32, treasures: u64) {
    let (at, ..) = WARIO_2_SAVES[save];
    s[at..at + 4].copy_from_slice(&[5, 7, 5, 0x12]);
    be32(s, at + 4, count);
    s[at + 8..at + 16].copy_from_slice(&treasures.to_le_bytes());
    seal_wario_2(s, save);
}

fn seal_wario_2(s: &mut [u8], save: usize) {
    let (at, sum_at, len, more) = WARIO_2_SAVES[save];
    let sums = [(sum_at, at + 4, len)].into_iter().chain(more.map(|(from, sum_at)| (sum_at, from, 0x3000)));
    for (sum_at, from, len) in sums {
        let sum = total(&s[from..from + len]) as u16;
        (0..3).for_each(|copy| be16(s, sum_at + 0x100 * copy, sum));
    }
}

/// The whole 32 KiB with `saves` (which of the six, how often saved, the treasures' bits).
fn wario_2_save(saves: &[(usize, u32, u64)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    (s[0x2100], s[0x7FFF]) = (3, 9);
    for (save, count, treasures) in saves {
        wario_2_put(&mut s, *save, *count, *treasures);
    }
    s
}

#[test]
fn wario_land_2_reads_the_save_written_last() {
    let card = says(WARIO_2, &wario_2_save(&[(0, 3, 0b1)]), "1 of 50 treasures");
    assert_eq!(card.sections, bar(1, 50));
    for save in 0..6 {
        let one = wario_2_save(&[(save, 1, 1 << 49 | 1)]);
        says(WARIO_2, &one, "2 of 50 treasures");
        nothing(WARIO_2, &wario_2_save(&[(save, 0, 1)]), "never saved");
        for bit in 50..56 {
            nothing(WARIO_2, &wario_2_save(&[(save, 1, 1 << bit | 1)]), "no such treasure");
        }
        let (at, sum_at, len, more) = WARIO_2_SAVES[save];
        each_guards(WARIO_2, &one, &[at, at + 3, at + 4, at + 8, at + 3 + len]);
        says(WARIO_2, &hurt(&one, at + 4 + len), "2 of 50 treasures");
        // One right sum of the three will do; none won't.
        for sum in std::iter::once(sum_at).chain(more.map(|m| m.1)) {
            let two_wrong = hurt(&hurt(&one, sum), sum + 0x101);
            says(WARIO_2, &two_wrong, "2 of 50 treasures");
            nothing(WARIO_2, &hurt(&two_wrong, sum + 0x200), "all three sums");
        }
        if let Some((from, _)) = more {
            each_guards(WARIO_2, &one, &[from, from + 0x2FFF]);
            let mut empty = one.clone();
            empty[from..from + 0x3000].fill(0);
            seal_wario_2(&mut empty, save);
            nothing(WARIO_2, &empty, "the part that goes on is empty");
            nothing(WARIO_2, &one[..from + 0x2FFF], "the part that goes on is cut off");
        }
        for other in [[0x19, 0x64, 5, 7], [0x1A, 0x65, 6, 8]] {
            let mut color = one.clone();
            color[at..at + 4].copy_from_slice(&other);
            nothing(WARIO_2, &color, "the Game Boy Color cartridge's");
        }
    }
    for (a, b) in (0..6).flat_map(|a| (a + 1..6).map(move |b| (a, b))) {
        says(WARIO_2, &wario_2_save(&[(a, 5, 1), (b, 6, 3)]), "2 of 50 treasures");
        says(WARIO_2, &wario_2_save(&[(a, 6, 1), (b, 5, 3)]), "1 of 50 treasures");
        says(WARIO_2, &wario_2_save(&[(a, 6, 1), (b, 6, 3)]), "1 of 50 treasures");
        // The higher count with a treasure the game doesn't have: not the newest.
        says(WARIO_2, &wario_2_save(&[(a, 5, 1), (b, 99, 1 << 50)]), "1 of 50 treasures");
    }
}

#[test]
fn wario_land_2_leaves_a_deleted_save_deleted() {
    let deleted = wario_2_save(&[(0, 0, 0), (1, 8, 0b111)]);
    nothing(WARIO_2, &deleted, "deleted, its old copy left over");
    // Damaged is not deleted: the copy is the save then, as in the game.
    says(WARIO_2, &hurt(&deleted, 0x410), "3 of 50 treasures");
    says(WARIO_2, &wario_2_save(&[(1, 8, 0b111)]), "3 of 50 treasures");
    says(WARIO_2, &hurt(&wario_2_save(&[(0, 9, 1), (1, 8, 0b111)]), 0x410), "3 of 50 treasures");
}

/// The older save lies whole in a file cut short, the newer one's second part doesn't: the older one is not where the
/// player is. The whole file says the newest.
#[test]
fn wario_land_2_cut_short_never_shows_an_older_save() {
    for (older, newer) in (0..4).flat_map(|a| (4..6).map(move |b| (a, b))) {
        let whole = wario_2_save(&[(older, 5, 0b1), (newer, 6, 0b111)]);
        says(WARIO_2, &whole, "3 of 50 treasures");
        for len in [0x2000, 0x5000, 0x7FFF] {
            nothing(WARIO_2, &whole[..len], &format!("save {older} is left of a file cut to {len:#X}, save {newer} was newer"));
        }
    }
}

// Wario Land 3

fn wario_3_put(s: &mut [u8], treasures: u32, counted: u32, copies: &[(usize, usize)]) {
    for (at, sum_at) in copies {
        s[*at..at + 0x70].fill(0);
        s[*at..at + 4].copy_from_slice(b"war3");
        let digits = |n: u32| (n / 10 * 16 + n % 10) as u8;
        (s[at + 0x3D], s[at + 0x3E]) = (digits(counted / 100), digits(counted % 100));
        (0..treasures as usize).for_each(|n| put_bits(&mut s[*at..], 0x5F * 8 + 1 + n, 1, 1));
        seal_wario_3(s, *at, *sum_at);
    }
}

fn seal_wario_3(s: &mut [u8], at: usize, sum_at: usize) {
    let sum = total(&s[at + 4..at + 0x70]) as u16;
    be16(s, sum_at, sum);
}

const WARIO_3_COPIES: [(usize, usize); 2] = [(0x380, 0x791), (0xB80, 0x793)];

fn wario_3_save(treasures: u32, size: usize) -> Vec<u8> {
    let mut s = vec![0u8; size];
    wario_3_put(&mut s, treasures, treasures, &WARIO_3_COPIES);
    s
}

#[test]
fn wario_land_3_counts_what_the_game_counted() {
    for size in [0x2000, 0x8000] {
        for n in [0, 1, 7, 8, 95, 96, 99, 100] {
            assert_eq!(says(WARIO_3, &wario_3_save(n, size), &format!("{n} of 100 treasures")).sections, bar(n as u16, 100));
        }
    }
    let save = wario_3_save(50, 0x2000);
    for at in [0, 3, 4, 0x3E, 0x60, 0x6F] {
        says(WARIO_3, &hurt(&save, 0x380 + at), "50 of 100 treasures");
        says(WARIO_3, &hurt(&save, 0xB80 + at), "50 of 100 treasures");
        nothing(WARIO_3, &hurt(&hurt(&save, 0x380 + at), 0xB80 + at), "both damaged");
    }
    nothing(WARIO_3, &hurt(&hurt(&save, 0x791), 0x793), "both sums");
    for (i, copy) in WARIO_3_COPIES.iter().enumerate() {
        let mut alone = vec![0u8; 0x2000];
        wario_3_put(&mut alone, 12, 12, &[*copy]);
        says(WARIO_3, &alone, "12 of 100 treasures");
        let mut wrong = vec![0u8; 0x2000];
        wario_3_put(&mut wrong, 12, 13, &[*copy]);
        nothing(WARIO_3, &wrong, &format!("copy {i}: another count than its bits"));
        for (at, value) in [(0x3E, 0x0C), (0x3D, 0xA0)] {
            let mut digits = alone.clone();
            digits[copy.0 + at] = value;
            seal_wario_3(&mut digits, copy.0, copy.1);
            nothing(WARIO_3, &digits, "no number");
        }
        // The bits on either side of the hundred are no treasures.
        let mut beside = alone;
        beside[copy.0 + 0x5F] |= 1;
        beside[copy.0 + 0x6B] |= 0xE0;
        seal_wario_3(&mut beside, copy.0, copy.1);
        says(WARIO_3, &beside, "12 of 100 treasures");
    }
}

// Pokémon Trading Card Game

fn seal_cards(s: &mut [u8]) {
    let sum = total(&s[0x5808..0x58BB]) as u16;
    le16(s, 0x5804, sum);
}

fn cards_save(medals: u8, hours: u16, minutes: u8) -> Vec<u8> {
    let mut s = vec![0u8; 0x8000];
    s[0x5800..0x5804].copy_from_slice(&[8, 0, 0xB3, 0]);
    s[0x5808] = medals;
    s[0x580C] = minutes;
    le16(&mut s, 0x580D, hours);
    seal_cards(&mut s);
    s
}

#[test]
fn the_trading_card_game_says_medals_and_clock() {
    for medals in 0..=8u8 {
        let line = if medals == 1 { "1 medal · game clock 300:59".to_string() } else { format!("{medals} medals · game clock 300:59") };
        let card = says(CARDS, &cards_save(medals, 300, 59), &line);
        assert_eq!((card.sections, card.clock), (marks(medals as usize, 8), Some((300, 59))));
    }
    nothing(CARDS, &cards_save(9, 1, 1), "nine medals");
    nothing(CARDS, &cards_save(8, 1, 60), "sixty minutes");
    let save = cards_save(4, 6, 45);
    each_guards(CARDS, &save, &[0x5800, 0x5801, 0x5802, 0x5803, 0x5804, 0x5805, 0x5808, 0x58BA]);
    let mut deleted = save.clone();
    deleted[0x5800..0x5802].copy_from_slice(&[0xF7, 0xFF]);
    nothing(CARDS, &deleted, "deleted, its sum left right");
    for at in [0x5806, 0x58BB, 0x58FE] {
        says(CARDS, &hurt(&save, at), "4 medals · game clock 6:45");
    }
}

// Shining Force

const FORCE_FILES: [usize; 3] = [0x118, 0xA14, 0x1310];

/// The cartridge's 8 KiB with `files` (which of three, chapter, name, level).
fn force_save(files: &[(usize, u8, &str, u8)]) -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    s[0x100..0x115].copy_from_slice(b"YASUHIROHIROKOinSERA ");
    s[0x115] = 0x62;
    for (i, chapter, name, level) in files {
        let at = FORCE_FILES[*i];
        s[0x116] |= 2 << i;
        s[at] = *chapter;
        s[at + 0x92..][..name.len()].copy_from_slice(name.as_bytes());
        s[at + 0x9C] = 0x21;
        s[at + 0x9D] = *level;
        seal_force(&mut s, *i);
    }
    s[0x117] = s[0x116];
    s
}

fn seal_force(s: &mut [u8], i: usize) {
    let at = FORCE_FILES[i];
    s[at + 0x8B6] = total(&s[at..at + 0x8B6]) as u8;
}

/// The same chip as an emulator keeps it in every other byte.
fn odd(packed: &[u8]) -> Vec<u8> {
    packed.iter().flat_map(|b| [0xFF, *b]).collect()
}

#[test]
fn shining_force_says_chapter_and_the_first_of_the_force() {
    for wrap in [|s: &[u8]| s.to_vec(), odd] {
        for i in 0..3 {
            let (card, memory) = says_after(FORCE, &wrap(&force_save(&[(i, 4, "MAX", 14)])), None, "Chapter 4 · MAX Lv. 14");
            assert_eq!((card.sections, card.clock, memory.current), (Vec::new(), None, Some(i)));
            says(FORCE, &wrap(&force_save(&[(i, 1, "ABCDEFGH", 1)])), "Chapter 1 · ABCDEFGH Lv. 1");
            says(FORCE, &wrap(&force_save(&[(i, 8, "MAX", 99)])), "Chapter 8 · MAX Lv. 99");
            for (chapter, name, level) in [(0, "MAX", 14), (9, "MAX", 14), (4, "MAX", 0), (4, "MAX", 100), (4, "", 14), (4, "MAX  ", 14), (4, "M\x01X", 14), (4, "M\0X", 14)] {
                nothing(FORCE, &wrap(&force_save(&[(i, chapter, name, level)])), "nothing the game can have");
            }
        }
    }
    let save = force_save(&[(1, 4, "MAX", 14)]);
    each_guards(FORCE, &save, &[0x100, 0x114, 0x115, 0x116, 0x117, 0xA14, 0x12C9, 0x12CA]);
    let mut unused = save;
    unused[0x116..0x118].fill(0b1010 & !4);
    nothing(FORCE, &unused, "the file isn't in use");
    nothing(FORCE, &force_save(&[]), "no file");
    let mut zeros = force_save(&[]);
    zeros[0x116..0x118].fill(0b1110);
    nothing(FORCE, &zeros, "files of zeros, their sums right");
}

#[test]
fn shining_force_follows_the_file_that_is_played() {
    for wrap in [|s: &[u8]| s.to_vec(), odd] {
        let save = |a: u8, b: u8| wrap(&force_save(&[(0, 2, "MAX", a), (2, 3, "MAX", b)]));
        follows_the_file_that_changes(FORCE, [0, 2], &save(5, 6), (&save(5, 7), "Chapter 3 · MAX Lv. 7"), (&save(6, 7), "Chapter 2 · MAX Lv. 6"));
        impossible_is_left_out(FORCE, [0, 2], &save(5, 100), &save(5, 6), "Chapter 2 · MAX Lv. 5");
    }
}

/// One file read as the chip is, another in its odd bytes: neither is the save, even when both say the same.
#[test]
fn shining_force_that_reads_both_ways_has_to_be_the_same_file() {
    for (chapter, level) in [(7, 30), (4, 14)] {
        let packed = force_save(&[(0, 4, "MAX", 14)]);
        let spread = odd(&force_save(&[(2, chapter, "MAX", level)]));
        let mut s = vec![0u8; 0x4000];
        s[..0x2000].copy_from_slice(&packed);
        // The odd bytes' header lies inside the packed first file, their third file behind the packed chip.
        for at in (0x201..0x230).step_by(2).chain((0x2621..0x3790).step_by(2)) {
            s[at] = spread[at];
        }
        seal_force(&mut s, 0);
        says(FORCE, &s[..0x2000], "Chapter 4 · MAX Lv. 14");
        let mut only_odd = s.clone();
        only_odd[0x100] = 0;
        says(FORCE, &only_odd, &format!("Chapter {chapter} · MAX Lv. {level}"));
        nothing(FORCE, &s, "two files at once");
    }
}

// All of them

#[test]
fn every_release_reads_its_own_saves_and_no_other_games() {
    let variants = variants();
    let mut keys: Vec<u32> = variants.iter().map(|v| v.key).collect();
    keys.dedup();
    assert_eq!(keys.len(), 43);
    for v in &variants {
        let card = says(v.key, &v.save, v.line);
        assert_eq!(card, says(v.key, &v.save, v.line), "the same save, the same card");
    }
    // One of each layout: every other game's reader stays silent on it.
    for (_, keys) in LAYOUTS {
        for v in variants.iter().filter(|v| v.key == keys[0]) {
            for other in retro().filter(|r| r.kind != rel(v.key).kind) {
                assert_eq!(read(other, &v.save, None).0, None, "{} on {} ({})", other.name, rel(v.key).name, v.name);
            }
        }
    }
    let lines: std::collections::HashSet<(u32, u64)> = variants.iter().map(|v| (v.key, says(v.key, &v.save, v.line).fingerprint)).collect();
    let said: std::collections::HashSet<(u32, &str)> = variants.iter().map(|v| (v.key, v.line)).collect();
    assert_eq!(lines.len(), said.len(), "another line, another card");
}

/// Blank chips, noise, a file cut anywhere before what the reader needs and one with more behind it.
#[test]
fn blank_cut_and_longer_files_are_never_misread() {
    // The bytes a reader can't do without.
    let need = |v: &Variant| match (rel(v.key).kind, v.name) {
        (BanjoTooie, _) => 0x800,
        (DonkeyKong64, _) => 0x6F0,
        (FZeroX | SmashBros64, name) => if name.starts_with("combined") { 0x28800 } else { 0x8000 },
        (MarioParty, _) => 0x200,
        (SuperMarioKart, _) => 0x800,
        (FinalFantasy1, _) => 0x800,
        (WarioLand2, _) => 0x8000,
        (WarioLand3, _) => 0x793,
        (PokemonTradingCardGame, _) => 0x58BB,
        (ShiningForce, name) => if name.starts_with("odd") { 0x4000 } else { 0x2000 },
        _ => 0x2000,
    };
    for v in variants() {
        let need = need(&v);
        says(v.key, &v.save[..need], v.line);
        for len in [0, 1, 4, 0x1F, 0x80, need / 2, need - 2, need - 1] {
            nothing(v.key, &v.save[..len], &format!("{} ({}) cut to {len:#X} of {need:#X}", rel(v.key).name, v.name));
        }
        let mut longer = v.save.clone();
        longer.extend([0xA5; 44]);
        says(v.key, &longer, v.line);
    }
    let mut noise = 0x2545_F491u32;
    let mut random = |len: usize| -> Vec<u8> {
        (0..len)
            .map(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                noise as u8
            })
            .collect()
    };
    for len in [0x200usize, 0x800, 0x2000, 0x4000, 0x8000, 0x48800] {
        for save in [vec![0; len], vec![0xFF; len], random(len), random(len)] {
            for release in retro() {
                assert_eq!(read_with_card(release, &save, None).0, None, "{}, {len:#X} bytes", release.name);
            }
        }
    }
}

/// Two files of which the last is the one played, in a file cut short behind the first: that one is not where the player
/// is, whether or not the whole save was read before.
#[test]
fn a_save_cut_short_never_shows_another_file_than_the_one_played() {
    let tooie = |number, jiggies: usize| tooie_file(number, &(0..jiggies).collect::<Vec<_>>(), &[], &[], false);
    let tooie = |second| tooie_save(&[(0, tooie(1, 4)), (3, tooie(2, second))]);
    let wario = |third| wario_1_save(&[(0, 2, [0; 3]), (2, third, [0; 3])]);
    let kirby = |third| kirby_save(&[(0, 16, 3), (2, third, 4)], 2, false);
    let first_kirby = kirby_places(false).0 + 0x4C;
    for (key, before, now, line, cuts) in [
        (TOOIE_USA, tooie(7), tooie(8), "8 Jiggies · 0 notes · game clock 0:00", [0x2C0, 0x7FF]),
        (WARIO_1, wario(2), wario(6), "2 of 15 treasures · 0 coins", [0xC1, 0x1FFF]),
        (KIRBY, kirby(32), kirby(48), "75% complete", [first_kirby, 0x1FFF]),
    ] {
        let known = read(rel(key), &before, None).1;
        let known = says_after(key, &now, Some(&known), line).1;
        for len in cuts {
            for memory in [None, Some(&known)] {
                assert_eq!(read(rel(key), &now[..len], memory).0, None, "{} cut to {len:#X}", rel(key).name);
            }
        }
    }
}

/// What a damaged cache may hold is no reason to crash or to say something else than the save.
#[test]
fn a_damaged_memory_never_picks_a_file_that_is_not_there() {
    for v in variants() {
        for before in [
            Memory { prints: vec![], current: Some(0) },
            Memory { prints: vec![1, 2, 3], current: Some(usize::MAX) },
            Memory { prints: vec![0; 3], current: Some(1) },
            Memory { prints: vec![9; 8], current: Some(8) },
            Memory { prints: vec![9; 40], current: None },
        ] {
            says_after(v.key, &v.save, Some(&before), v.line);
        }
    }
}

/// The table: 47 keys of 15 games, each of the 43 with a save it reads, the first name of a pair before its second. An
/// archive that states both sums finds the first whichever way round it states them.
#[test]
fn all_47_keys_are_listed_once_and_the_first_name_wins() {
    let keys: Vec<u32> = retro().map(|r| r.crc).collect();
    assert_eq!(keys.len(), 47);
    let mut listed: Vec<u32> = LAYOUTS.iter().flat_map(|(_, keys)| keys.iter().copied()).chain(SMASH_ELSEWHERE).collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    listed.sort_unstable();
    assert_eq!(sorted, listed);
    let mut kinds: Vec<Kind> = Vec::new();
    for r in retro() {
        assert_eq!(RELEASES.iter().filter(|o| o.crc == r.crc).count(), 1, "{}", r.name);
        if !kinds.contains(&r.kind) {
            kinds.push(r.kind);
        }
    }
    assert_eq!(kinds.len(), 15);
    let mut pairs = 0;
    for pair in retro().collect::<Vec<_>>().windows(2) {
        let [first, second] = pair else { unreachable!() };
        if ["byte-swapped", "iNES"].iter().any(|form| second.name == format!("{} ({form})", first.name)) {
            for (crc, alt) in [(first.crc, second.crc), (second.crc, first.crc)] {
                assert_eq!(case_knows::release(crc, Some(alt)).map(|r| r.crc), Some(first.crc), "{}", first.name);
            }
            assert_eq!(case_knows::release(second.crc, None).map(|r| r.crc), Some(second.crc));
            pairs += 1;
        }
    }
    // Twelve of the N64's, four of the NES's.
    assert_eq!(pairs, 16);
}

/// None of them shows on a box: known by its key, a good save beside it and named by its path, still no line and no card,
/// with the ROM just recognised and once more from the cache.
#[test]
fn all_47_stay_dark_on_a_box_however_good_the_save() {
    let variants = variants();
    for release in retro() {
        assert!(!release.verified(), "{}", release.name);
        let v = variants.iter().find(|v| v.key == release.crc).or_else(|| variants.iter().find(|v| rel(v.key).kind == release.kind)).unwrap();
        let system = system(release.crc);
        let d = crate::testutil::TestDir::new("case-knows-retro-box");
        let (rom, save) = (d.join("Game.rom"), d.join("Game.srm"));
        std::fs::write(&rom, b"a made-up ROM").unwrap();
        std::fs::write(&save, &v.save).unwrap();
        std::fs::create_dir_all(d.join("identify")).unwrap();
        let meta = std::fs::metadata(&rom).unwrap();
        let time = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let known = format!("{system}\t{}\t{time}\t{:08X}\t-\t{}\n", meta.len(), release.crc, rom.display());
        std::fs::write(d.join("identify/checksums.tsv"), known).unwrap();
        for start in 0..2 {
            let mut reading = Reading::new(&d);
            assert_eq!(reading.verified_release(system, &rom).map(|r| r.name), None, "{}", release.name);
            assert_eq!(reading.progress_with_card(system, &rom), (None, None), "{}, start {start}", release.name);
            assert_eq!(reading.progress_from_save_with_card(system, &rom, &save), (None, None), "{}, start {start}", release.name);
            assert_eq!((reading.progress(system, &rom), reading.progress_from_save(system, &rom, &save)), (None, None));
            reading.keep();
        }
        let cache = std::fs::read_to_string(d.join("identify/case-knows.tsv")).unwrap();
        assert!(cache.contains(&format!("{:08X}", release.crc)), "{} was recognised: {cache}", release.name);
    }
}

/// The measure of a line that has one is its own first number.
#[test]
fn the_measure_is_the_lines_own() {
    let meter = |key: u32, save: &[u8]| read(rel(key), save, None).0.and_then(|p| p.meter());
    let share = |done, of| Some(Meter::Share { done, of });
    let marks = |done, of| Some(Meter::Marks { done, of });
    for (key, wanted) in [
        (TOOIE_USA, share(45, 90)),
        (DK64, share(100, 201)),
        (F_ZERO, marks(1, 4)),
        (SMASH, share(10, 12)),
        (PARTY, None),
        (KART, share(5, 11)),
        (PUNCH, marks(2, 4)),
        (ACT_USA, None),
        (FF1, marks(2, 4)),
        (KIRBY, share(50, 100)),
        (WARIO_1, share(7, 15)),
        (WARIO_2, share(25, 50)),
        (WARIO_3, share(50, 100)),
        (CARDS, marks(4, 8)),
        (FORCE, None),
    ] {
        let v = variants().into_iter().find(|v| v.key == key).unwrap();
        assert_eq!(meter(key, &v.save), wanted, "{}", rel(key).name);
    }
}

/// Every new word has its line in every language, with both of its numbers, and the German one reads as it should.
#[test]
fn the_retro_lines_speak_every_language() {
    use crate::case_knows::Counted;
    use crate::i18n::Lang;
    let words = [
        (Part::Of(Goal::GoldenBananas, 100, 201), &["100", "201"][..]),
        (Part::Of(Goal::Cups, 3, 4), &["3", "4"]),
        (Part::Of(Goal::Fighters, 10, 12), &["10", "12"]),
        (Part::Of(Goal::Circuits, 2, 4), &["2", "4"]),
        (Part::Of(Goal::Orbs, 1, 4), &["1", "4"]),
        (Part::Of(Goal::Treasures, 7, 15), &["7", "15"]),
        (Part::Of(Goal::BossKeys, 4, 8), &["4", "8"]),
        (Part::Class(CupClass::Novice), &[]),
        (Part::Class(CupClass::Standard), &[]),
        (Part::Class(CupClass::Expert), &[]),
        (Part::Class(CupClass::Master), &[]),
        (Part::Count(Counted::Stars, 1), &["1"]),
        (Part::Count(Counted::Stars, 57), &["57"]),
        (Part::Count(Counted::Coins, 1), &["1"]),
        (Part::Count(Counted::Coins, 999_999), &["999999"]),
        (Part::Count(Counted::Medals, 1), &["1"]),
        (Part::Count(Counted::Medals, 8), &["8"]),
        (Part::Chapter(4), &["4"]),
    ];
    let say = |lang: Lang, english: &str| lang.table().unwrap().translate(english).unwrap_or_else(|| panic!("{lang:?} has no line for {english:?}")).into_owned();
    for lang in [Lang::De, Lang::Fr, Lang::Es, Lang::It, Lang::Pt, Lang::Ja, Lang::Ko, Lang::Vi, Lang::Zh] {
        for (word, numbers) in &words {
            let said = say(lang, &word.text());
            assert!(numbers.iter().all(|n| said.contains(n)), "{lang:?}: {said}");
            assert_ne!(said, "", "{lang:?}");
        }
        let classes: std::collections::HashSet<String> = words[7..11].iter().map(|(w, _)| say(lang, &w.text())).collect();
        assert_eq!(classes.len(), 4, "{lang:?}");
        // The cups of F-Zero X are not the gold cups of Super Mario Kart.
        let gold = Progress::GoldCups { done: 3, of: 11 }.parts();
        assert_ne!(say(lang, "3 of 11 cups"), say(lang, &gold[0]), "{lang:?}");
    }
    let german = |save: &[u8], key: u32| read(rel(key), save, None).0.unwrap().parts().iter().map(|p| say(Lang::De, p)).collect::<Vec<_>>().join(" · ");
    assert_eq!(german(&f_zero_save(Some([3, 3, 3, 0]), None), F_ZERO), "3 von 4 Cups · Klasse Expert");
    assert_eq!(german(&kart_save([0x15, 0, 0, 0]), KART), "3 von 11 Goldpokalen");
}
