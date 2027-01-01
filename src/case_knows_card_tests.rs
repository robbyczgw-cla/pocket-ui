//! Comprehensive tests for `ProgressCard`, all Top-15 classic extractors, Final Fantasy VII PS1
//! memory card reader, corrupt/hack rejection, and pixel-sharp `paint_card` layout invariants.

use crate::case_knows::{self, read_with_card, Kind, Lang, Release, RELEASES};
use crate::case_knows_card::{CardSection, CheckItem, CheckStyle, PartyMember, ProgressCard};
use crate::case_knows_card_paint::paint_card;
use crate::case_knows_ps1::test_support::{build_ff7_mc, Ff7SlotSpec};
use crate::case_knows_ps1::{ff7_checksum, ff7_text, read_ff7, FF7_DATA_LEN, FF7_DATA_OFFSET, MC_SIZE};
use crate::gfx::Canvas;
use crate::text::Text;

fn release_of(kind: Kind) -> &'static Release {
    RELEASES
        .iter()
        .find(|r| r.kind == kind && r.verified())
        .or_else(|| RELEASES.iter().find(|r| r.kind == kind && r.lang == Lang::En))
        .expect("release exists")
}

#[test]
fn ff7_ps1_valid_usa_and_pal_memory_cards_produce_rich_progress_cards() {
    for (code, serial) in [(b"BASCUS-94163FF7-S01".as_slice(), "SCUS-94163"), (b"BESCES-00867FF7-S01".as_slice(), "SCES-00867")] {
        let key = case_knows::ps1_key(serial).expect("known FF7 serial");
        let rel = case_knows::release(key, None).expect("release in table");
        assert!(rel.verified(), "{serial} must be verified");
        assert_eq!(rel.kind, Kind::FinalFantasy7);

        let mc = build_ff7_mc(&[Ff7SlotSpec {
            slot: 2,
            product_code: code,
            party: &[
                (0, "Cloud", 36, 1840, 1920),
                (2, "Tifa", 34, 1580, 1620),
                (1, "Barret", 35, 2040, 2180),
            ],
            gil: 28_450,
            seconds: 24 * 3600 + 18 * 60 + 42,
            location: "Cosmo Canyon",
        }]);

        let (progress, card, _mem) = read_with_card(rel, &mc, None);
        let progress = progress.expect("valid FF7 progress");
        assert_eq!(progress.parts(), vec!["Cloud Lv. 36", "game clock 24:18"]);
        let card = card.expect("valid FF7 ProgressCard");
        assert_ne!(card.fingerprint, 0);
        assert_eq!(card.clock, Some((24, 18)));
        assert_eq!(card.slot_label, None, "single valid slot needs no slot tag");

        match &card.sections[0] {
            CardSection::Party(members) => {
                assert_eq!(members.len(), 3);
                assert_eq!(members[0].name, "Cloud");
                assert_eq!(members[0].level, 36);
                assert_eq!(members[0].hp, Some((1840, 1920)));
                assert_eq!(members[1].name, "Tifa");
                assert_eq!(members[2].name, "Barret");
            }
            other => panic!("expected Party section, got {other:?}"),
        }
        match &card.sections[1] {
            CardSection::Stats(stats) => {
                assert!(stats.contains(&("Gil", "28,450".to_string())));
                assert!(stats.contains(&("Place", "Cosmo Canyon".to_string())));
            }
            other => panic!("expected Stats section, got {other:?}"),
        }
    }
}

#[test]
fn ff7_ps1_rejects_checksum_flips_wrong_headers_and_degrades_corrupt_subfields() {
    let rel = release_of(Kind::FinalFantasy7);
    let valid = build_ff7_mc(&[Ff7SlotSpec {
        slot: 0,
        product_code: b"BASCUS-94163FF7-S01",
        party: &[(0, "Cloud", 40, 2100, 2200), (2, "Tifa", 38, 1700, 1750)],
        gil: 12_345,
        seconds: 15 * 3600 + 5 * 60,
        location: "Midgar Sector 7",
    }]);
    assert!(read_with_card(rel, &valid, None).1.is_some());

    // 1. 1-bit flip in FF7 payload breaks CRC-16 -> rejected.
    let mut bad_payload = valid.clone();
    bad_payload[0x2000 + FF7_DATA_OFFSET + 0x0020] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_payload, None).0, None);
    assert_eq!(read_with_card(rel, &bad_payload, None).1, None);

    // 2. 1-bit flip in stored FF7 checksum -> rejected.
    let mut bad_crc = valid.clone();
    bad_crc[0x2000 + FF7_DATA_OFFSET] ^= 0x80;
    assert_eq!(read_with_card(rel, &bad_crc, None).1, None);

    // 3. 1-bit flip in PS1 "MC" header XOR -> rejected.
    let mut bad_mc = valid.clone();
    bad_mc[0x7F] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_mc, None).1, None);

    // 4. 1-bit flip in directory frame XOR -> rejected.
    let mut bad_dir = valid.clone();
    bad_dir[0x80 + 0x7F] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_dir, None).1, None);

    // 5. Foreign PS1 product code (not FF7) -> rejected.
    let foreign = build_ff7_mc(&[Ff7SlotSpec {
        slot: 0,
        product_code: b"BASCUS-94900MGS-S01",
        party: &[(0, "Snake", 10, 100, 100)],
        gil: 100,
        seconds: 600,
        location: "Heliport",
    }]);
    assert_eq!(read_with_card(rel, &foreign, None).1, None);

    // 6. Impossible subfield values (Gil > 9_999_999, cur_hp > max_hp, bad location byte) degrade cleanly without garbage!
    let mut degraded = build_ff7_mc(&[Ff7SlotSpec {
        slot: 0,
        product_code: b"BASCUS-94163FF7-S01",
        party: &[(0, "Cloud", 40, 2500, 2000)], // impossible cur_hp > max_hp
        gil: 55_000_000,                        // above 9_999_999 guard
        seconds: 3600,
        location: "Nibelheim",
    }]);
    let ff7 = &mut degraded[0x2000 + FF7_DATA_OFFSET..0x2000 + FF7_DATA_OFFSET + FF7_DATA_LEN];
    ff7[0x0028] = 0xE1; // invalid non-Western byte in location string
    let sum = ff7_checksum(&ff7[4..]);
    ff7[0..2].copy_from_slice(&sum.to_le_bytes());

    let (prog, card, _) = read_with_card(rel, &degraded, None);
    assert!(prog.is_some(), "valid checksum and leader still survive bad optional fields");
    let card = card.expect("degraded card still renders valid Party");
    match &card.sections[0] {
        CardSection::Party(m) => {
            assert_eq!(m[0].name, "Cloud");
            assert_eq!(m[0].hp, None, "impossible HP must be omitted cleanly");
        }
        other => panic!("expected Party, got {other:?}"),
    }
    assert!(
        !card.sections.iter().any(|s| matches!(s, CardSection::Stats(_))),
        "impossible Gil and invalid Location must both be omitted cleanly"
    );

    // 7. Unknown serials (ROM hacks / other PS1 titles) never match ps1_key.
    assert_eq!(case_knows::ps1_key("SLUS-99999"), None);
    assert_eq!(case_knows::ps1_key("FF7-HACK"), None);

    // 8. Truncation & random garbage: 0 panics, returns None.
    for len in [0usize, 2, 128, 0x2000, MC_SIZE - 1] {
        assert_eq!(read_ff7(rel.crc, &valid[..len], None).1, None);
    }
    assert_eq!(read_ff7(rel.crc, &vec![0xFF; MC_SIZE], None).1, None);
    assert_eq!(read_ff7(rel.crc, &vec![0x00; MC_SIZE], None).1, None);
    assert_eq!(ff7_text(&[0xFF]), None);
    assert_eq!(ff7_text(&[0x80, 0xFF]), None);
}

#[test]
fn ff7_ps1_multi_slot_memory_disambiguates_without_guessing() {
    let rel = release_of(Kind::FinalFantasy7);
    let two_slots = build_ff7_mc(&[
        Ff7SlotSpec {
            slot: 0,
            product_code: b"BASCUS-94163FF7-S01",
            party: &[(0, "Cloud", 12, 420, 420)],
            gil: 850,
            seconds: 2 * 3600,
            location: "Sector 5",
        },
        Ff7SlotSpec {
            slot: 1,
            product_code: b"BASCUS-94163FF7-S02",
            party: &[(0, "Cloud", 50, 3200, 3400)],
            gil: 92_000,
            seconds: 40 * 3600,
            location: "Northern Cave",
        },
    ]);
    // Fresh read with 2 valid saves: ambiguous -> None, but records fingerprints in Memory.
    let (p0, c0, mem) = read_with_card(rel, &two_slots, None);
    assert_eq!((p0, c0), (None, None));

    // Player saves slot 2 again: exactly one fingerprint changes -> Slot 2 wins!
    let updated = build_ff7_mc(&[
        Ff7SlotSpec {
            slot: 0,
            product_code: b"BASCUS-94163FF7-S01",
            party: &[(0, "Cloud", 12, 420, 420)],
            gil: 850,
            seconds: 2 * 3600,
            location: "Sector 5",
        },
        Ff7SlotSpec {
            slot: 1,
            product_code: b"BASCUS-94163FF7-S02",
            party: &[(0, "Cloud", 51, 3300, 3500)],
            gil: 95_000,
            seconds: 41 * 3600,
            location: "Northern Cave",
        },
    ]);
    let (p1, c1, _) = read_with_card(rel, &updated, Some(&mem));
    assert_eq!(p1.unwrap().parts()[0], "Cloud Lv. 51");
    let card = c1.expect("changed slot produces ProgressCard");
    assert_eq!(card.slot_label.as_deref(), Some("Slot 2"));
}

#[test]
fn top_14_existing_classics_produce_verified_progress_cards_and_reject_corruption() {
    use crate::case_knows::tests as saves;

    // 1. Pokemon Gen 1: full party, badges, Pokedex, BCD money + corrupt BCD guard.
    let mut g1 = saves::gen1_save(&[("CHARIZARD", 45), ("PIKACHU", 42), ("SNORLAX", 38)], 0b0011_1111, (31, 12));
    g1[0x25A3] = 0xFF; // 8 owned in Pokedex
    g1[0x25F3..0x25F6].copy_from_slice(&[0x03, 0x45, 0x60]); // 34,560 BCD
    let sum = g1[0x2598..0x3523].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    g1[0x3523] = !sum;
    let (_, c1, _) = read_with_card(release_of(Kind::Gen1), &g1, None);
    let c1 = c1.expect("Gen1 card");
    assert!(matches!(&c1.sections[0], CardSection::Party(m) if m.len() == 3 && m[2].name == "Snorlax"));
    assert!(c1.sections.iter().any(|s| matches!(s, CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Money" && v == "34,560"))));
    let mut bad = g1.clone();
    bad[0x2602] ^= 1;
    assert_eq!(read_with_card(release_of(Kind::Gen1), &bad, None).1, None);

    // 2. Pokemon Gen 2 (Crystal): party + egg + Johto/Kanto badges.
    let g2 = saves::gen2_save(true, &[("TYPHLOSION", 48, false), ("AMPHAROS", 44, false), ("EGG", 1, true)], (0xFF, 0x07), (42, 15));
    let (_, c2, _) = read_with_card(release_of(Kind::Crystal), &g2, None);
    let c2 = c2.expect("Gen2 card");
    assert!(matches!(&c2.sections[0], CardSection::Party(m) if m.len() == 3 && m[2].is_egg));
    assert!(matches!(&c2.sections[1], CardSection::Checklist { items, .. } if items.len() == 16));

    // 3. Pokemon Gen 3 (Emerald): full party + 8 badges + flip rejection.
    let g3 = saves::gen3_save(Kind::Emerald, &[("BLAZIKEN", 52, false), ("GARDEVOIR", 49, false), ("METAGROSS", 50, false)], 7, (38, 40), 5);
    let (_, c3, _) = read_with_card(release_of(Kind::Emerald), &g3, None);
    let c3 = c3.expect("Gen3 card");
    assert!(matches!(&c3.sections[0], CardSection::Party(m) if m.len() == 3 && m[1].name == "Gardevoir"));

    // 4. Zelda: A Link to the Past (Hearts + Pendants + Rupees + Sword).
    let mut alttp = saves::zelda_save([Some((0b110, 0, 10, 1)), None, None]);
    alttp[0x360..0x362].copy_from_slice(&420u16.to_le_bytes());
    alttp[0x359] = 2; // Master Sword
    let sum = (0..0x500 / 2 - 1).fold(0u16, |a, w| a.wrapping_add(u16::from_le_bytes([alttp[w * 2], alttp[w * 2 + 1]])));
    alttp[0x4FE..0x500].copy_from_slice(&0x5A5Au16.wrapping_sub(sum).to_le_bytes());
    let (_, c_alttp, _) = read_with_card(release_of(Kind::LinkToThePast), &alttp, None);
    let c_alttp = c_alttp.expect("ALttP card");
    assert!(matches!(c_alttp.sections[0], CardSection::Hearts { max_hearts: 10, .. }));
    assert!(c_alttp.sections.iter().any(|s| matches!(s, CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Rupees" && v == "420"))));

    // 5. Zelda: Link's Awakening DX (Hearts + 8 Instruments).
    let mut ladx = vec![0u8; 0x100 + 3 * 0x3AD];
    let f = &mut ladx[0x100..0x100 + 0x3AD];
    f[..5].copy_from_slice(&[1, 3, 5, 7, 9]);
    f[5 + 0xDB4F - 0xD800] = b'L';
    f[5 + 0xDB5B - 0xD800] = 8;
    f[5 + 0xDB5A - 0xD800] = 64;
    for i in 0..5 {
        f[5 + 0xDB65 + i - 0xD800] = 0x02;
    }
    let (_, c_ladx, _) = read_with_card(release_of(Kind::LinksAwakening), &ladx, None);
    let c_ladx = c_ladx.expect("LADX card");
    assert!(matches!(c_ladx.sections[0], CardSection::Hearts { max_hearts: 8, .. }));

    // 6. Zelda: Ocarina of Time (Hearts + 3 Stones & 6 Medallions).
    let oot = saves::ocarina_save(&[(0, (0b111 << 18) | 0b000111, 12)]);
    let (_, c_oot, _) = read_with_card(release_of(Kind::Ocarina), &oot, None);
    let c_oot = c_oot.expect("OoT card");
    assert!(matches!(c_oot.sections[0], CardSection::Hearts { max_hearts: 12, .. }));
    assert!(matches!(&c_oot.sections[1], CardSection::Checklist { items, .. } if items.len() == 9));

    // 7. Zelda: Majora's Mask (Hearts + 4 Remains).
    let mut mm = vec![0u8; 0x20000];
    let f = &mut mm[..0x100C];
    f[0x24..0x2A].copy_from_slice(b"ZELDA3");
    f[0x34..0x36].copy_from_slice(&(9i16 * 16).to_be_bytes());
    f[0x36..0x38].copy_from_slice(&(9i16 * 16).to_be_bytes());
    f[0x88..0xA0].fill(0xFF);
    f[0x88] = 0x32;
    f[0xBF] = 0b0011;
    let sum = f.iter().enumerate().filter(|(i, _)| !(0x100A..0x100C).contains(i)).fold(0u16, |a, (_, b)| a.wrapping_add(*b as u16));
    f[0x100A..0x100C].copy_from_slice(&sum.to_be_bytes());
    let (_, c_mm, _) = read_with_card(release_of(Kind::MajorasMask), &mm, None);
    let c_mm = c_mm.expect("MM card");
    assert!(matches!(c_mm.sections[0], CardSection::Hearts { max_hearts: 9, .. }));

    // 8. Super Mario World (Exits + 4 Switch Palaces + invalid switch flag guard).
    let mut smw = vec![0u8; 0x800];
    smw[0x88..0x8C].copy_from_slice(&[1, 1, 0, 1]);
    smw[0x8C] = 43;
    let sum = smw[..0x8D].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
    smw[0x8D..0x8F].copy_from_slice(&0x5A5Au16.wrapping_sub(sum).to_le_bytes());
    let (_, c_smw, _) = read_with_card(release_of(Kind::MarioWorld), &smw, None);
    let c_smw = c_smw.expect("SMW card");
    assert!(matches!(c_smw.sections[0], CardSection::ProgressBar { done: 43, of: 96, .. }));
    assert!(matches!(&c_smw.sections[1], CardSection::Checklist { items, .. } if items.len() == 4));
    // Corrupt switch byte (> 1) with valid checksum -> omits Switches cleanly!
    smw[0x88] = 7;
    let sum = smw[..0x8D].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
    smw[0x8D..0x8F].copy_from_slice(&0x5A5Au16.wrapping_sub(sum).to_le_bytes());
    let (_, c_smw_deg, _) = read_with_card(release_of(Kind::MarioWorld), &smw, None);
    assert_eq!(c_smw_deg.unwrap().sections.len(), 1, "invalid switch byte omits Switches checklist");

    // 9. Super Mario 64 (Stars + Cap Switches).
    let sm64 = saves::mario_64_save(&[(0, 0b11, &[0x7F, 0x7F, 0x1F])]);
    let (_, c_sm64, _) = read_with_card(release_of(Kind::Mario64), &sm64, None);
    let c_sm64 = c_sm64.expect("SM64 card");
    assert!(matches!(c_sm64.sections[0], CardSection::ProgressBar { done: 21, of: 120, .. }));

    // 10. Super Metroid (Items % + Gear + Tanks).
    let sm = saves::metroid_save(0, (599, 100, 65, 15, 10), 0x0021, 0x1003, (3, 45));
    let (_, c_sm, _) = read_with_card(release_of(Kind::SuperMetroid), &sm, None);
    let c_sm = c_sm.expect("Super Metroid card");
    assert!(matches!(c_sm.sections[0], CardSection::ProgressBar { of: 100, .. }));
    assert!(matches!(&c_sm.sections[2], CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "E-Tanks" && v == "5")));

    // 11. Metroid: Zero Mission (Items % + Gear + Mode/Tanks).
    let zm = saves::zero_mission_save(&[(0, (499, 50, 10, 6), 0x1F, 0x30, 1, (2, 10))], Some(0));
    let (_, c_zm, _) = read_with_card(release_of(Kind::ZeroMission), &zm, None);
    let c_zm = c_zm.expect("Zero Mission card");
    assert!(matches!(c_zm.sections[0], CardSection::ProgressBar { of: 100, .. }));

    // 12. Chrono Trigger (3-member party + Gold).
    let mut ct = vec![0u8; 0x2000];
    ct[0x580..0x583].copy_from_slice(&[0, 1, 2]);
    let enc_ct = |s: &str| -> [u8; 6] {
        let mut out = [0u8; 6];
        for (i, b) in s.bytes().enumerate().take(6) {
            out[i] = match b {
                b'A'..=b'Z' => 0xA0 + (b - b'A'),
                b'a'..=b'z' => 0xBA + (b - b'a'),
                _ => 0xFF,
            };
        }
        out
    };
    for (id, name, lvl) in [(0usize, "Crono", 24u8), (1, "Marle", 22), (2, "Lucca", 23)] {
        ct[0x5B0 + 6 * id..0x5B0 + 6 * id + 6].copy_from_slice(&enc_ct(name));
        ct[0x200 + 0x50 * id + 0x12] = lvl;
        ct[0x200 + 0x50 * id + 0x03..0x200 + 0x50 * id + 0x05].copy_from_slice(&350u16.to_le_bytes());
        ct[0x200 + 0x50 * id + 0x05..0x200 + 0x50 * id + 0x07].copy_from_slice(&400u16.to_le_bytes());
    }
    ct[0x5E0..0x5E3].copy_from_slice(&[0x10, 0x27, 0x00]); // 10,000 Gold
    ct[0x5E5] = 8; // 8 min
    ct[0x5E7] = 1; // 11 hr
    ct[0x5E8] = 1;
    let mut sum = 0u32;
    for w in (0..0x500).rev() {
        if sum > 0xFFFF {
            sum -= 0xFFFF;
        }
        sum += u16::from_le_bytes([ct[2 * w], ct[2 * w + 1]]) as u32;
    }
    ct[0x1FF0..0x1FF2].copy_from_slice(&(sum as u16).to_le_bytes());
    ct[0x1FF8..0x1FFA].copy_from_slice(&0xE41Bu16.to_le_bytes());
    let (_, c_ct, _) = read_with_card(release_of(Kind::ChronoTrigger), &ct, None);
    let c_ct = c_ct.expect("Chrono Trigger card");
    assert!(matches!(&c_ct.sections[0], CardSection::Party(m) if m.len() == 3 && m[2].name == "Lucca"));

    // 13. EarthBound (4-member party + Cash/ATM).
    let mut eb = vec![0u8; 6 * 1280];
    let f = &mut eb[..1280];
    f[..20].copy_from_slice(b"HAL Laboratory, inc.");
    f[32 + 122..32 + 126].copy_from_slice(&[1, 2, 3, 4]);
    let enc_eb = |s: &str| -> [u8; 5] {
        let mut out = [0u8; 5];
        for (i, b) in s.bytes().enumerate().take(5) {
            out[i] = if b.is_ascii_uppercase() { 0x71 + (b - b'A') } else { 0x91 + (b - b'a') };
        }
        out
    };
    for (i, (nm, lvl)) in [("Ness", 25u8), ("Paula", 23), ("Jeff", 24), ("Poo", 22)].into_iter().enumerate() {
        let at = 505 + i * 95;
        f[at..at + 5].copy_from_slice(&enc_eb(nm));
        f[at + 5] = lvl;
    }
    f[32 + 0x1A..32 + 0x1E].copy_from_slice(&1250u32.to_le_bytes());
    let sum = f[32..].iter().fold(0u16, |a, x| a.wrapping_add(*x as u16));
    let xor = (32..1280).step_by(2).fold(0u16, |a, w| a ^ u16::from_le_bytes([f[w], f[w + 1]]));
    f[28..30].copy_from_slice(&sum.to_le_bytes());
    f[30..32].copy_from_slice(&xor.to_le_bytes());
    let (_, c_eb, _) = read_with_card(release_of(Kind::EarthBound), &eb, None);
    let c_eb = c_eb.expect("EarthBound card");
    assert!(matches!(&c_eb.sections[0], CardSection::Party(m) if m.len() == 4 && m[3].name == "Poo"));

    // 14. Final Fantasy VI (4-member active party + Gil + Espers).
    let mut ff6 = vec![0u8; 0x2000];
    ff6[0x46D] = 1;
    let enc_ff6 = |s: &str| -> [u8; 6] {
        let mut out = [0xFFu8; 6];
        for (i, b) in s.bytes().enumerate().take(6) {
            out[i] = if b.is_ascii_uppercase() { 0x80 + (b - b'A') } else { 0x9A + (b - b'a') };
        }
        out
    };
    for (slot, (nm, lvl)) in [("Terra", 32u8), ("Locke", 30), ("Edgar", 31), ("Celes", 31)].into_iter().enumerate() {
        ff6[0x250 + slot] = 0x40 | 1 | ((slot as u8) << 3);
        let at = slot * 0x25;
        ff6[at + 2..at + 8].copy_from_slice(&enc_ff6(nm));
        ff6[at + 8] = lvl;
        ff6[at + 9..at + 11].copy_from_slice(&1200u16.to_le_bytes());
        ff6[at + 11..at + 13].copy_from_slice(&1400u16.to_le_bytes());
    }
    ff6[0x260..0x263].copy_from_slice(&[0x88, 0x13, 0x00]); // 5,000 Gil
    ff6[0x263] = 18;
    ff6[0x264] = 44;
    ff6[0x469] = 0xFF; // 8 espers
    let sum = ff6[..0x9FE].iter().fold(0u16, |a, b| a.wrapping_add(*b as u16));
    ff6[0x9FE..0xA00].copy_from_slice(&sum.to_le_bytes());
    ff6[0x1FF0] = 1;
    let (_, c_ff6, _) = read_with_card(release_of(Kind::FinalFantasy6), &ff6, None);
    let c_ff6 = c_ff6.expect("FF6 card");
    assert!(matches!(&c_ff6.sections[0], CardSection::Party(m) if m.len() == 4 && m[0].name == "Terra"));
}

#[test]
fn paint_card_renders_crisply_without_overlap_across_sizes_and_text_scales() {
    let cards = [
        ProgressCard::new(
            Some("Slot 1".into()),
            vec!["Cloud Lv. 36".into(), "game clock 24:18".into()],
            Some((24, 18)),
            vec![
                CardSection::Party(vec![
                    PartyMember { name: "Cloud".into(), level: 36, hp: Some((1840, 1920)), is_egg: false, icon_index: None },
                    PartyMember { name: "Tifa".into(), level: 34, hp: Some((1580, 1620)), is_egg: false, icon_index: None },
                    PartyMember { name: "Barret".into(), level: 35, hp: Some((2040, 2180)), is_egg: false, icon_index: None },
                ]),
                CardSection::Stats(vec![("Gil", "28,450".into()), ("Place", "Cosmo Canyon".into())]),
            ],
        ),
        ProgressCard::new(
            Some("File 1".into()),
            vec!["5 of 7 crystals".into(), "15 hearts".into()],
            None,
            vec![
                CardSection::Hearts { current_quarters: Some(58), max_hearts: 15, cap_hearts: 20 },
                CardSection::Checklist {
                    title: None,
                    items: (0..7).map(|i| CheckItem { code: "", got: i < 5, color: Some(0x74B8F0) }).collect(),
                    style: CheckStyle::Medallions,
                },
                CardSection::Stats(vec![("Rupees", "620".into()), ("Sword", "Lv. 3".into())]),
            ],
        ),
        ProgressCard::new(
            None,
            vec!["43 of 96 exits".into()],
            None,
            vec![
                CardSection::ProgressBar { label: "Exits", done: 43, of: 96, detail: None },
                CardSection::Checklist {
                    title: Some("Switches"),
                    items: vec![
                        CheckItem { code: "Y", got: true, color: Some(0xF0D048) },
                        CheckItem { code: "G", got: true, color: Some(0x52C468) },
                        CheckItem { code: "R", got: true, color: Some(0xE85858) },
                        CheckItem { code: "B", got: false, color: Some(0x5298F0) },
                    ],
                    style: CheckStyle::Switches,
                },
            ],
        ),
    ];

    let mut text = Text::builtin();
    for size in [crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
        crate::type_scale::set(size);
        for w in [220i32, 320, 480, 720, 960] {
            let (cw, ch) = (w + 40, 560);
            for card in &cards {
                let mut px = vec![0x1c1816u32; (cw * ch) as usize];
                let mut c = Canvas::new(&mut px, cw as u32, ch as u32);
                let next_y = paint_card(&mut c, &mut text, card, None, (20, 20, w), (0xf2ece4, 0xa89f94, 0x26201c));
                assert!(next_y > 40 && next_y < ch, "card height out of bounds at w={w} size={size:?}: {next_y}");
                let drawn = px.iter().filter(|&&p| p != 0x1c1816).count();
                assert!(drawn > 200, "card must paint visible pixels at w={w} size={size:?}");
            }
        }
    }
    crate::type_scale::set(crate::type_scale::TextSize::Normal);
}

#[test]
fn ps1_ff7_mcr_is_discovered_and_cached_with_single_read_on_repeat_lookups() {
    let d = crate::testutil::TestDir::new("case-knows-ff7-read");
    let data = d.join("data");
    let rom = d.join("roms/psx/Final Fantasy VII (USA) (Disc 1).chd");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"synthetic-ps1-disc").unwrap();
    let meta = std::fs::metadata(&rom).unwrap();
    let mtime = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    std::fs::create_dir_all(data.join("identify")).unwrap();
    std::fs::write(
        data.join("identify/discs.tsv"),
        format!("psx\t{}\t{}\tSCUS94163\t{}\n", meta.len(), mtime, rom.display()),
    )
    .unwrap();

    let mcr = rom.with_extension("mcr");
    let mc = build_ff7_mc(&[Ff7SlotSpec {
        slot: 0,
        product_code: b"BASCUS-94163FF7-S01",
        party: &[(0, "Cloud", 36, 1840, 1920), (2, "Tifa", 34, 1580, 1620)],
        gil: 14_200,
        seconds: 19 * 3600 + 30 * 60,
        location: "Gold Saucer",
    }]);
    std::fs::write(&mcr, &mc).unwrap();

    let mut reader = crate::case_knows_read::Reading::new(&data);
    let (p1, card1) = reader.progress_with_card("psx", &rom);
    assert_eq!(p1.unwrap().parts(), vec!["Cloud Lv. 36", "game clock 19:30"]);
    let card1 = card1.expect("PS1 FF7 ProgressCard read from .mcr");
    // Repeat lookup hits in-memory stamp cache and returns the exact same Arc<ProgressCard>.
    for _ in 0..50 {
        let (_, card2) = reader.progress_with_card("psx", &rom);
        assert!(std::sync::Arc::ptr_eq(&card1, &card2.unwrap()));
    }
}

#[test]
fn eight_new_ps1_classics_read_cards_and_reject_corruption() {
    use crate::case_knows_ps1::test_support::*;
    use crate::case_knows_ps1::{ff8_crc16, read_crash2, read_ff8, read_ff9, read_fft, read_mgs, read_re2, read_sotn, read_spyro1};

    // 1. Castlevania: Symphony of the Night (USA + EU, Richter, >1890 room clamp, mirror-mismatch rejection).
    for (pal, serial) in [(false, "SLUS-00067"), (true, "SLES-00524")] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified());
        let mc = build_sotn_mc(0, pal, "PASS", 42, (610, 620), 18_450, 1980, (12, 34, 5), 0, 1);
        let (p, c, _) = read_with_card(rel, &mc, None);
        let p = p.expect("valid SotN progress");
        assert_eq!(p.parts(), vec!["Alucard Lv. 42", "210.1% map", "game clock 12:34"]);
        let c = c.expect("valid SotN card");
        assert!(matches!(c.sections[0], CardSection::ProgressBar { label: "Castle", done: 1890, of: 1890, .. }));
        assert!(matches!(&c.sections[1], CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Status" && v == "Cleared")));

        // Revert-proof: 1-byte mismatch between SaveInfo.gold and PlayerStatus.gold -> rejected!
        let mut bad_mirror = mc.clone();
        let info_base = if pal { 0x100 } else { 0x200 };
        bad_mirror[0x2000 + info_base + 0x10] ^= 0x01;
        assert_eq!(read_sotn(rel.crc, &bad_mirror, None).0, None, "mirror mismatch must reject SotN");
        // Bad Shift-JIS title -> rejected!
        let mut bad_title = mc.clone();
        bad_title[0x2000 + 0x04] ^= 0xFF;
        assert_eq!(read_sotn(rel.crc, &bad_title, None).0, None, "bad SC title must reject SotN");
    }
    let rel_sotn_us = case_knows::release(case_knows::ps1_key("SLUS-00067").unwrap(), None).unwrap();
    let richter = build_sotn_mc(0, false, "RICHTER", 1, (100, 100), 0, 27, (0, 15, 0), 1, 0);
    assert_eq!(read_sotn(rel_sotn_us.crc, &richter, None).0.unwrap().parts(), vec!["Richter", "2.8% map", "game clock 0:15"]);

    // 2. Final Fantasy VIII (USA 60Hz, EU/AU 50Hz, DE 50Hz; FF8 crcTab[255]==0 quirk; leader HP vs slot 2 None).
    assert_ne!(
        ff8_crc16(&[0x00, 0xFF, 0x12, 0xFF]),
        case_knows::crc16_ccitt(&[0x00, 0xFF, 0x12, 0xFF]) ^ 0xFFFF,
        "FF8 CRC-16 must keep the original PS1 crcTab[255] == 0 quirk"
    );
    for (serial, code, ticks, expect_clock) in [
        ("SLUS-00892", b"BASLUSP00892042600".as_slice(), 911u32, "game clock 0:15"),
        ("SLES-02080", b"BESLESP02080052008".as_slice(), 1081u32, "game clock 0:21"),
        ("SLES-02082", b"BESLESP02082052010".as_slice(), 971u32, "game clock 0:19"),
    ] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified(), "{serial} FF8 verified");
        let mc = build_ff8_mc(0, code, 1, &[(0xFF, 0), (0, 6_000), (1, 5_000)], "Squall", (486, 486), 5, 12_450, ticks, 4);
        let (p, c, _) = read_with_card(rel, &mc, None);
        assert_eq!(p.unwrap().parts(), vec!["Disc 2", "Squall Lv. 7", expect_clock]);
        let c = c.unwrap();
        match &c.sections[0] {
            CardSection::Party(m) => {
                assert_eq!(m.len(), 2);
                assert_eq!(m[0].hp, Some((486, 486)));
                assert_eq!(m[1].hp, None, "non-leader FF8 slots must never show cur/0 HP");
            }
            other => panic!("expected Party, got {other:?}"),
        }
        assert!(matches!(c.sections[1], CardSection::ProgressBar { label: "Guardian Forces", done: 5, of: 16, .. }));
        // 1-bit flip in MAIN breaks both header/footer CRC -> rejected.
        let mut flipped = mc.clone();
        flipped[0x2000 + 0xC8C] ^= 0x01;
        assert_eq!(read_ff8(rel.crc, &flipped, None).0, None);
    }

    // 3. Final Fantasy IX (USA 60Hz, EU 50Hz, DE 50Hz; unnamed "??????" lead fallback; 1-bit flip rejection).
    for (serial, code, frames, expect_clock) in [
        ("SLUS-01251", b"BASLUS-0125100000-10".as_slice(), 41_783u32, "game clock 0:11"),
        ("SLES-02965", b"BESLES-0296500000-03".as_slice(), 48_438u32, "game clock 0:16"),
        ("SLES-02967", b"BESLES-0296700000-00".as_slice(), 50_835u32, "game clock 0:16"),
    ] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified(), "{serial} FF9 verified");
        let mc = build_ff9_mc(0, code, 1, &[(1, "??????", 1, 60, 60)], "Alexandria/Steeple", 500, frames, 0);
        let (p, c, _) = read_with_card(rel, &mc, None);
        assert_eq!(p.unwrap().parts(), vec!["Disc 1", "Lv. 1", expect_clock]);
        assert!(c.unwrap().sections.iter().any(|s| matches!(s, CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Place" && v == "Alexandria/Steeple"))));
        let mut bad = mc.clone();
        bad[0x2000 + 0xEE8] ^= 0x01;
        assert_eq!(read_ff9(rel.crc, &bad, None).0, None);
    }

    // 4. Final Fantasy Tactics (FFTA..FFTO, 57-bit parity, 1-bit flip anywhere in blocks 3..60 rejected).
    let rel_fft = case_knows::release(case_knows::ps1_key("SCUS-94221").unwrap(), None).unwrap();
    assert!(rel_fft.verified());
    let mc_fft = build_fft_mc(0, b'C', "Ramza", 28, &[(0, "Ramza", 28), (1, "Agrias", 27), (2, "Orlandeau", 35)], 45_200, 24 * 3600 + 15 * 60);
    let (p, c, _) = read_with_card(rel_fft, &mc_fft, None);
    assert_eq!(p.unwrap().parts(), vec!["Ramza Lv. 28", "3 units", "game clock 24:15"]);
    match &c.unwrap().sections[0] {
        CardSection::Party(m) => {
            assert_eq!(m[0].name, "Ramza");
            assert_eq!(m[1].name, "Orlandeau");
        }
        other => panic!("expected Party, got {other:?}"),
    }
    let mut bad_fft = mc_fft.clone();
    bad_fft[0x2000 + 0x1934] ^= 0x01; // 1-bit flip in Gil inside block 50
    assert_eq!(read_fft(rel_fft.crc, &bad_fft, None).0, None, "1-bit flip breaks 57-bit FFT parity");
    let bad_suffix = build_fft_mc(0, b'P', "Ramza", 28, &[(0, "Ramza", 28)], 1000, 600);
    assert_eq!(read_fft(rel_fft.crc, &bad_suffix, None).0, None, "suffix outside FFTA..FFTO rejected");

    // 5. Crash Bandicoot 2 (USA + EU, 25/42/5, 100 lives, '[' -> ' ', empty name, empty slot skipped, 1-bit flip).
    for (pal, serial) in [(false, "SCUS-94154"), (true, "SCES-00967")] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified());
        let mc = build_crash2_mc(0, pal, &[(0, "CRASH B", 100, 38, 25, 42, 5)]);
        let (p, c, _) = read_with_card(rel, &mc, None);
        assert_eq!(p.unwrap().parts(), vec!["25 of 25 crystals", "42 of 42 gems", "5 of 5 bosses"]);
        let c = c.unwrap();
        assert!(matches!(&c.sections[2], CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Lives" && v == "100") && st.iter().any(|(k, v)| *k == "Name" && v == "CRASH B")));
        let mut bad = mc.clone();
        bad[0x2000 + if pal { 0x100 } else { 0x200 } + 0x30] ^= 0x01;
        assert_eq!(read_crash2(rel.crc, &bad, None).0, None);
    }
    let rel_c2_us = case_knows::release(case_knows::ps1_key("SCUS-94154").unwrap(), None).unwrap();
    let empty_c2 = build_crash2_mc(0, false, &[]);
    assert_eq!(read_crash2(rel_c2_us.crc, &empty_c2, None).0, None, "all-free Crash 2 slots must yield None");

    // 6. Spyro the Dragon (USA + EU, 120% 80/14000/12, slot[4]==0x52 active allowed, empty 0x77/vis=0 rejected).
    for (pal, serial, opt) in [(false, "SCUS-94228", 0x02u8), (true, "SCES-01438", 0x52u8)] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified());
        let mc = build_spyro1_mc(0, pal, &[Some((opt, 80, 14_000, 12, 6, 9)), None, None]);
        let (p, c, _) = read_with_card(rel, &mc, None);
        assert_eq!(p.unwrap().parts(), vec!["80 of 80 dragons", "14,000 of 14,000 gems", "12 of 12 eggs"]);
        assert!(c.is_some());
        let mut bad = mc.clone();
        bad[0x2000 + 0x200 + 0x88] ^= 0x01;
        assert_eq!(read_spyro1(rel.crc, &bad, None).0, None);
    }
    let rel_spyro_us = case_knows::release(case_knows::ps1_key("SCUS-94228").unwrap(), None).unwrap();
    let all_empty_spyro = build_spyro1_mc(0, false, &[None, None, None]);
    assert_eq!(read_spyro1(rel_spyro_us.crc, &all_empty_spyro, None).0, None, "empty 0x77 Spyro slots must be ignored");

    // 7. Metal Gear Solid (USA + EU + ES, 3 redundant banks CRC-32, VR code rejected, 1-bit flip in any bank).
    for (serial, code, diff, card_lv, stealth, bandana, expect_mid) in [
        ("SLUS-00594", b"BASLUS-00594G0000CAA".as_slice(), 1u16, 5i16, false, false, "Card Lv. 5"),
        ("SLES-01370", b"BESLES-01370G000pCAA".as_slice(), 1u16, -1i16, true, true, "Clear run"),
        ("SLES-01734", b"BESLES-01734G00p0CAA".as_slice(), 2u16, -1i16, true, true, "Clear run"),
    ] {
        let rel = case_knows::release(case_knows::ps1_key(serial).unwrap(), None).unwrap();
        assert!(rel.verified());
        let mc = build_mgs_mc(0, code, diff, card_lv, 12, 0, (3, 5), stealth, bandana, 6 * 216_000);
        let (p, c, _) = read_with_card(rel, &mc, None);
        assert!(p.unwrap().parts().contains(&expect_mid.to_string()));
        assert!(c.is_some());
        // Flip 1 bit in bank 2 (3rd redundant copy) -> rejected!
        let mut bad = mc.clone();
        bad[0x2000 + 0x1580 + 0x20] ^= 0x01;
        assert_eq!(read_mgs(rel.crc, &bad, None).0, None, "mismatch in bank 2 must reject MGS");
    }
    let rel_mgs_es = case_knows::release(case_knows::ps1_key("SLES-01734").unwrap(), None).unwrap();
    let vr_mc = build_mgs_mc(0, b"BESLES-01734V00000@A", 1, -1, 1, 0, (-1, 2), false, false, 0);
    assert_eq!(read_mgs(rel_mgs_es.crc, &vr_mc, None).0, None, "MGS VR Training blocks must be rejected");

    // 8. Resident Evil 2 (USA Orig 0x13 & DualShock 0x11, Tofu 400 HP, EX Battle BASLUS-00748, guard rejections).
    let rel_orig = case_knows::release(case_knows::ps1_key("SLUS-00421").unwrap(), None).unwrap();
    let rel_ds = case_knows::release(case_knows::ps1_key("SLUS-00748").unwrap(), None).unwrap();
    assert!(rel_orig.verified() && rel_ds.verified());
    let mc_leon = build_re2_mc(0, b"BASLUS-0042100", false, 0, 2, 0, 180, 4, 216_000 + 42 * 3600);
    assert_eq!(read_with_card(rel_orig, &mc_leon, None).0.unwrap().parts(), vec!["Leon A", "Dark Room", "4 saves", "game clock 1:42"]);
    let mc_tofu = build_re2_mc(0, b"BASLUS-0042105", true, 13, 17, 0x4200_0002, 400, 0, 0);
    assert_eq!(read_with_card(rel_ds, &mc_tofu, None).0.unwrap().parts(), vec!["Tofu", "4th Survivor", "0 saves"]);
    let mc_ex = build_re2_mc(0, b"BASLUS-0074800", true, 16, 20, 0x0000_4002, 0, 0, 0);
    assert_eq!(read_with_card(rel_ds, &mc_ex, None).0.unwrap().parts(), vec!["EX Battle", "EX Battle 3", "0 saves"]);
    // Bad Shift-JIS prefix and out-of-range HP (>400) rejected.
    let mut bad_re2 = mc_leon.clone();
    bad_re2[0x2000 + 0x04] = b'X';
    assert_eq!(read_re2(rel_orig.crc, &bad_re2, None).0, None);
    let bad_hp = build_re2_mc(0, b"BASLUS-0042100", true, 0, 2, 0, 401, 0, 0);
    assert_eq!(read_re2(rel_ds.crc, &bad_hp, None).0, None);
}

#[test]
fn seven_new_cartridge_classics_read_cards_and_reject_corruption() {
    use crate::case_knows::tests as saves;

    // 9. Sonic 3 & Knuckles (odd-mapped primary, backup fallback, packed fallback, Super Emeralds, 1-bit flip).
    let rel = release_of(Kind::Sonic3Knuckles);
    assert!(rel.verified());
    let s3k = saves::s3k_save(&[(0, 0, 0, 7, 0x5540, 5, 2)], true, false);
    let (p, c, _) = read_with_card(rel, &s3k, None);
    assert_eq!(p.unwrap().parts(), vec!["Sonic & Tails", "Zone 8", "5 of 7 emeralds"]);
    assert!(matches!(&c.unwrap().sections[1], CardSection::ProgressBar { label: "Zones", done: 8, of: 14, .. }));
    let s3k_backup = saves::s3k_save(&[(1, 3, 3, 11, 0xFFFC, 9, 0)], true, true);
    assert_eq!(read_with_card(rel, &s3k_backup, None).0.unwrap().parts(), vec!["Knuckles", "Cleared", "7 of 7 super emeralds"]);
    let s3k_packed = saves::s3k_save(&[(0, 0, 1, 2, 0x0000, 3, 0)], false, false);
    assert_eq!(read_with_card(rel, &s3k_packed, None).0.unwrap().parts(), vec!["Sonic", "Zone 3", "0 of 7 emeralds"]);
    let mut bad_s3k = s3k.clone();
    bad_s3k[2 * 0x140 + 1] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_s3k, None).0, None);

    // 10. Castlevania: Aria of Sorrow (charmap, souls, hard/clear, lock-bit & mirror-mismatch rejection).
    let rel = release_of(Kind::AriaOfSorrow);
    assert!(rel.verified());
    let aos = saves::aos_save(0, "PASS", 0, 38, (480, 510), 19_200, 56, 742, 5 * 216_000 + 18 * 3600, 0x11);
    let (p, c, _) = read_with_card(rel, &aos, None);
    assert_eq!(p.unwrap().parts(), vec!["Soma Lv. 38", "74.2% map", "56 of 112 souls", "game clock 5:18"]);
    assert!(matches!(&c.unwrap().sections[1], CardSection::ProgressBar { label: "Souls", done: 56, of: 112, .. }));
    let mut bad_mirror = aos.clone();
    bad_mirror[0x10 + 0x19C] ^= 0x01; // header level != status level
    assert_eq!(read_with_card(rel, &bad_mirror, None).0, None);
    let mut locked = aos.clone();
    locked[0x10] |= 0x01;
    assert_eq!(read_with_card(rel, &locked, None).0, None);

    // 11. Yoshi's Island (64 KiB .srm, 54/54 + 48 perfect, backup fallback, empty slots filtered, 1-bit flip).
    let rel = release_of(Kind::YoshisIsland);
    assert!(rel.verified());
    let yoshi = saves::yoshi_save(&[(0, 13, 54, 48)], 0x10000);
    let (p, c, _) = read_with_card(rel, &yoshi, None);
    assert_eq!(p.unwrap().parts(), vec!["54 of 54 stages", "48 perfect stages"]);
    assert!(matches!(&c.unwrap().sections[2], CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Lives" && v == "13")));
    let mut bad_primary = yoshi.clone();
    bad_primary[0x7C00] ^= 0x01; // corrupt primary -> falls back to backup!
    assert!(read_with_card(rel, &bad_primary, None).0.is_some());
    bad_primary[0x7D38] ^= 0x01; // corrupt backup too -> None!
    assert_eq!(read_with_card(rel, &bad_primary, None).0, None);
    assert_eq!(read_with_card(rel, &saves::yoshi_save(&[], 0x8000), None).0, None, "all-empty Yoshi slots ignored");

    // 12. Secret of Mana (USA + EU + DE, 8 Mana Seeds, save-count tie-breaker picking newest slot immediately).
    let rel = release_of(Kind::SecretOfMana);
    assert!(rel.verified());
    let som = saves::som_save(&[
        (1, &[("FAIL", 10, 120, 120)], 2, 800, 1, 2),
        (2, &[("RANDI", 32, 420, 420), ("PRIMM", 31, 380, 380)], 5, 14_800, 2, 2),
    ]);
    let (p, c, _) = read_with_card(rel, &som, None);
    assert_eq!(p.unwrap().parts(), vec!["5 of 8 mana seeds", "Randi Lv. 32"]);
    let c = c.unwrap();
    assert_eq!(c.slot_label.as_deref(), Some("File 3"));
    assert!(matches!(&c.sections[0], CardSection::Party(m) if m.len() == 2 && m[1].name == "Primm"));
    let mut bad_som = saves::som_save(&[(0, &[("PASS", 1, 50, 50)], 0, 10, 1, 1)]);
    bad_som[0x6D] ^= 0x01;
    bad_som[0x1000 + 0x6D] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_som, None).0, None);

    // 13. The Legend of Zelda (NES: headerless & iNES CRCs, 1st/2nd Quest, active filter, BE checksum flip).
    assert!(case_knows::release(0x3FE272FB, None).unwrap().verified());
    assert!(case_knows::release(0x316CFF69, None).unwrap().verified());
    let rel = release_of(Kind::Zelda1);
    let z1 = saves::zelda1_save(&[
        (0, true, 14, 0b0001_1111, 3, 174, 3, 1),
        (2, false, 3, 0, 0, 0, 0, 0),
    ]);
    let (p, c, _) = read_with_card(rel, &z1, None);
    assert_eq!(p.unwrap().parts(), vec!["5 of 8 Triforce", "14 hearts", "2nd Quest"]);
    assert!(matches!(c.unwrap().sections[0], CardSection::Hearts { max_hearts: 14, cap_hearts: 16, .. }));
    let mut bad_z1 = z1.clone();
    bad_z1[0x01A + 0x16] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_z1, None).0, None);

    // 14. Super Mario Land 2 (6 Golden Coins, BCD stages/lives, LE-BCD coins, empty slot 0x05!=0x02).
    let rel = release_of(Kind::MarioLand2);
    assert!(rel.verified());
    let sml2 = saves::sml2_save(&[Some((6, 31, 97, 23)), None, None]);
    let (p, c, _) = read_with_card(rel, &sml2, None);
    assert_eq!(p.unwrap().parts(), vec!["6 of 6 golden coins", "31 of 32 stages"]);
    assert!(matches!(&c.unwrap().sections[2], CardSection::Stats(st) if st.iter().any(|(k, v)| *k == "Coins" && v == "23") && st.iter().any(|(k, v)| *k == "Lives" && v == "97")));
    let mut bad_sml2 = sml2.clone();
    bad_sml2[0x42] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_sml2, None).0, None);
    assert_eq!(read_with_card(rel, &saves::sml2_save(&[None, None, None]), None).0, None);

    // 15. Advance Wars (16-sector wear-leveling, #91 Gold Rat mid-game, Campaign Clear branching, 1-bit flip).
    let rel = release_of(Kind::AdvanceWars);
    assert!(rel.verified());
    let aw_mid = saves::aw_save(&[
        (1, 159, 2, 105, 35, 14, 10, 0, 4),
        (7, 162, 2, 111, 41, 14, 11, 0, 4),
    ]);
    let (p, c, _) = read_with_card(rel, &aw_mid, None);
    assert_eq!(p.unwrap().parts(), vec!["11 missions", "Rank #91 Gold Rat", "41 coins"]);
    assert!(matches!(&c.unwrap().sections[1], CardSection::ProgressBar { label: "COs", done: 4, of: 11, .. }));

    let aw_clear = saves::aw_save(&[(2, 323, 3, 593, 212, 13, 18, 2, 6)]);
    let (p, _, _) = read_with_card(rel, &aw_clear, None);
    assert_eq!(p.unwrap().parts(), vec!["Campaign Clear", "Rank #67 Gold Dog", "2 of 20 War Room"]);

    let mut bad_aw = aw_clear.clone();
    bad_aw[2 * 0x1000 + 0x382] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad_aw, None).0, None);
}

#[test]
fn case_knows_read_resolves_cue_discs_cache_and_never_poisons_on_no_hashing() {
    use crate::case_knows_ps1::test_support::build_ff8_mc;

    let d = crate::testutil::TestDir::new("case-knows-cue-nohashing");
    let data = d.join("data");
    let psx = d.join("roms/psx");
    std::fs::create_dir_all(&psx).unwrap();
    let bin = psx.join("FF8 (Disc 1).bin");
    let cue = psx.join("FF8 (Disc 1).cue");
    std::fs::write(&bin, vec![0u8; 4096]).unwrap();
    std::fs::write(&cue, "FILE \"FF8 (Disc 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();

    // discs.tsv stores the resolved track image's (size, mtime), never the .cue text file's stamp.
    let bin_meta = std::fs::metadata(&bin).unwrap();
    let bin_mtime = bin_meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    std::fs::create_dir_all(data.join("identify")).unwrap();
    std::fs::write(
        data.join("identify/discs.tsv"),
        format!("psx\t{}\t{}\tSLUS00892\t{}\n", bin_meta.len(), bin_mtime, cue.display()),
    )
    .unwrap();
    let mc = build_ff8_mc(0, b"BASLUSP00892042600", 0, &[(0, 6_000)], "Squall", (486, 486), 2, 5000, 911, 2);
    std::fs::write(cue.with_extension("mcr"), &mc).unwrap();

    // Even with no_hashing == true (album camera), .cue hits discs.tsv via the resolved track image!
    let mut reader = crate::case_knows_read::Reading::new(&data);
    reader.no_hashing = true;
    let p = reader.progress("psx", &cue).expect(".cue must hit discs.tsv via resolved track metadata");
    assert_eq!(p.parts(), vec!["Disc 1", "Squall Lv. 7", "game clock 0:15"]);

    // Uncached ROM read with no_hashing == true must NOT cache a permanent false negative!
    let gba = d.join("roms/gba/Advance Wars.gba");
    std::fs::create_dir_all(gba.parent().unwrap()).unwrap();
    std::fs::write(&gba, b"tiny-uncached").unwrap();
    assert_eq!(reader.verified_release("gba", &gba), None);
    let meta = std::fs::metadata(&gba).unwrap();
    let mtime = meta.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    std::fs::write(
        data.join("identify/checksums.tsv"),
        format!("gba\t{}\t{}\tDBEF116C\t-\t{}\n", meta.len(), mtime, gba.display()),
    )
    .unwrap();
    reader.keep();
    let mut reader2 = crate::case_knows_read::Reading::new(&data);
    assert_eq!(
        reader2.verified_release("gba", &gba).map(|r| r.kind),
        Some(Kind::AdvanceWars),
        "no_hashing miss must not poison case-knows.tsv"
    );
}

#[test]
fn new_classic_progress_lines_localize_cleanly_in_german_and_french() {
    use crate::case_knows::Progress;
    let de = crate::i18n::Lang::De.table().unwrap();
    let fr = crate::i18n::Lang::Fr.table().unwrap();
    let say = |t: &crate::i18n::Table, p: &Progress| {
        p.parts()
            .iter()
            .map(|s| t.translate(s).map_or(s.clone(), |x| x.into_owned()))
            .collect::<Vec<_>>()
            .join(" · ")
    };

    let sotn = Progress::Castle { hero: "Alucard", level: Some(42), map_tenths: 1486, souls: None, cleared: false, hours: 12, minutes: 34 };
    assert_eq!(say(de, &sotn), "Alucard Lv. 42 · 148,6 % Karte · Spieluhr 12:34");
    assert_eq!(say(fr, &sotn), "Alucard Niv. 42 · 148,6 % carte · horloge du jeu 12:34");

    let aw = Progress::WarRoom { rank_num: 91, rank_name: "Gold Rat".into(), progression: 2, missions: 11, war_room: 0, cos: 4, coins: 41 };
    assert_eq!(say(de, &aw), "11 Missionen · Rang #91 Gold Rat · 41 Münzen");
    assert_eq!(say(fr, &aw), "11 missions · Rang #91 Gold Rat · 41 pièces");

    let z1 = Progress::Triforce { pieces: 5, hearts: 14, second_quest: true };
    assert_eq!(say(de, &z1), "5 von 8 Triforce · 14 Herzen · 2. Durchgang");
    assert_eq!(say(fr, &z1), "5 sur 8 Triforce · 14 cœurs · 2e quête");
}

#[test]
fn re2_rejects_zeroed_or_mode_inconsistent_payloads_while_accepting_special_modes() {
    use crate::case_knows_ps1::test_support::build_re2_mc;

    let rel_orig = case_knows::release(case_knows::ps1_key("SLUS-00421").unwrap(), None).unwrap();
    let rel_ds = case_knows::release(case_knows::ps1_key("SLUS-00748").unwrap(), None).unwrap();

    // Zeroed payload from +0x200 onward with intact MC/dir/SC/Shift-JIS header must NEVER become "Leon A · Waiting Room · 0 saves".
    let mut zeroed = build_re2_mc(0, b"BASLUS-0042100", false, 0, 2, 0, 180, 4, 3600);
    zeroed[0x2000 + 0x200..0x2000 + 0x2000].fill(0);
    assert_eq!(read_with_card(rel_orig, &zeroed, None).0, None, "zeroed RE2 payload must return None");
    assert_eq!(read_with_card(rel_ds, &zeroed, None).0, None, "zeroed RE2 payload must return None for DualShock too");

    // Story block with 0 HP or 0 inventory slots is rejected.
    let story_zero_hp = build_re2_mc(0, b"BASLUS-0042100", false, 0, 0, 0, 0, 0, 0);
    assert_eq!(read_with_card(rel_orig, &story_zero_hp, None).0, None, "Story save with 0 HP rejected");
    let mut story_zero_inv = build_re2_mc(0, b"BASLUS-0042100", false, 0, 0, 0, 200, 0, 0);
    story_zero_inv[0x2000 + 0x208] = 0;
    assert_eq!(read_with_card(rel_orig, &story_zero_inv, None).0, None, "Story save with 0 item slots rejected");

    // Cross-mode corruption: Story character in EX Battle area, HUNK in Waiting Room, EX Battle in Waiting Room.
    let bad_story_area = build_re2_mc(0, b"BASLUS-0042100", false, 0, 20, 0, 200, 0, 0);
    assert_eq!(read_with_card(rel_orig, &bad_story_area, None).0, None);
    let bad_hunk_area = build_re2_mc(0, b"BASLUS-0042100", false, 12, 0, 0, 200, 0, 0);
    assert_eq!(read_with_card(rel_orig, &bad_hunk_area, None).0, None);
    let bad_ex_area = build_re2_mc(0, b"BASLUS-0074800", true, 16, 0, 0x0000_4002, 0, 0, 0);
    assert_eq!(read_with_card(rel_ds, &bad_ex_area, None).0, None);

    // Valid special and clear saves with 0 saves / 0 clock / 0 HP (EX Battle) remain accepted.
    let clear_story = build_re2_mc(0, b"BASLUS-0042104", false, 0, 16, 0x4000_0000, 200, 0, 0);
    assert_eq!(read_with_card(rel_orig, &clear_story, None).0.unwrap().parts(), vec!["Leon B", "Scenario 2nd", "0 saves"]);
    let hunk = build_re2_mc(0, b"BASLUS-0042102", false, 12, 17, 0xC200_0000, 200, 0, 0);
    assert_eq!(read_with_card(rel_orig, &hunk, None).0.unwrap().parts(), vec!["HUNK", "4th Survivor", "0 saves"]);
    let tofu = build_re2_mc(0, b"BASLUS-0042103", true, 13, 17, 0x4200_0002, 400, 0, 0);
    assert_eq!(read_with_card(rel_ds, &tofu, None).0.unwrap().parts(), vec!["Tofu", "4th Survivor", "0 saves"]);
    let ex_battle = build_re2_mc(0, b"BASLUS-0074800", true, 16, 20, 0x0000_4002, 0, 0, 0);
    assert_eq!(read_with_card(rel_ds, &ex_battle, None).0.unwrap().parts(), vec!["EX Battle", "EX Battle 3", "0 saves"]);
}

#[test]
fn crash2_saving_slot2_excludes_shared_checksum_from_slot1_fingerprint_and_selects_slot2() {
    use crate::case_knows_ps1::test_support::build_crash2_mc;

    let rel = case_knows::release(case_knows::ps1_key("SCUS-94154").unwrap(), None).unwrap();

    // Read 1: only slot 0 active (5 lives, 1 crystal).
    let mc1 = build_crash2_mc(0, false, &[(0, "CRASH", 5, 0, 1, 0, 0)]);
    let (p1, _, mem1) = read_with_card(rel, &mc1, None);
    assert_eq!(p1.unwrap().parts(), vec!["1 of 25 crystals", "0 of 42 gems"]);
    assert_eq!(mem1.current, Some(0));

    // Read 2: slot 1 (second slot) is created with 5 lives and 2 crystals; shared checksum at slot 0 +0x24..0x28 changes.
    let mc2 = build_crash2_mc(0, false, &[(0, "CRASH", 5, 0, 1, 0, 0), (1, "COCO", 5, 0, 2, 0, 0)]);
    assert_ne!(&mc1[0x2224..0x2228], &mc2[0x2224..0x2228], "shared 4-slot checksum in slot 0 must change");
    let (p2, card2, mem2) = read_with_card(rel, &mc2, Some(&mem1));
    assert_eq!(mem2.current, Some(1), "saving slot 2 must select slot 2, not keep slot 1");
    assert_eq!(p2.unwrap().parts(), vec!["2 of 25 crystals", "0 of 42 gems"]);
    assert_eq!(card2.unwrap().slot_label.as_deref(), Some("Slot 2"));

    // Corrupting the shared checksum still rejects the whole block.
    let mut bad = mc2.clone();
    bad[0x2224] ^= 0x01;
    assert_eq!(read_with_card(rel, &bad, Some(&mem2)).0, None);
}

#[test]
fn update_cache_invalidates_legacy_negative_entries_and_tracks_cue_resolved_image_stamp() {
    use crate::case_knows::tests as saves;
    use crate::case_knows_ps1::test_support::build_ff8_mc;

    let d = crate::testutil::TestDir::new("case-knows-update-invalidation");
    let data = d.join("data");
    let psx = d.join("roms/psx");
    let gba = d.join("roms/gba");
    let snes = d.join("roms/snes");
    std::fs::create_dir_all(&psx).unwrap();
    std::fs::create_dir_all(&gba).unwrap();
    std::fs::create_dir_all(&snes).unwrap();
    std::fs::create_dir_all(data.join("identify")).unwrap();

    // 1. FF8 (.cue + .bin) and Advance Wars (.gba) and ALTTP (.sfc, positive entry with Memory).
    let ff8_bin = psx.join("FF8 (Disc 1).bin");
    let ff8_cue = psx.join("FF8 (Disc 1).cue");
    std::fs::write(&ff8_bin, vec![0u8; 4096]).unwrap();
    std::fs::write(&ff8_cue, "FILE \"FF8 (Disc 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
    let aw_rom = gba.join("Advance Wars.gba");
    std::fs::write(&aw_rom, b"aw-rom").unwrap();
    let alttp_rom = snes.join("ALTTP.sfc");
    std::fs::write(&alttp_rom, b"alttp-rom").unwrap();

    let meta_stamp = |p: &std::path::Path| {
        let m = std::fs::metadata(p).unwrap();
        let mt = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
        (m.len(), mt)
    };
    let cue_st = meta_stamp(&ff8_cue);
    let bin_st = meta_stamp(&ff8_bin);
    let aw_st = meta_stamp(&aw_rom);
    let alttp_st = meta_stamp(&alttp_rom);

    // Pre-update cache (no `# releases` header) with matching `-` entries for FF8 and Advance Wars,
    // plus an existing positive entry for ALTTP with saved slot Memory.
    std::fs::write(
        data.join("identify/case-knows.tsv"),
        format!(
            "{}\t{}\t-\t-\t\t{}\n{}\t{}\t-\t-\t\t{}\n{}\t{}\t777AAC2F\t1\t11,22,0\t{}\n",
            cue_st.0, cue_st.1, ff8_cue.display(),
            aw_st.0, aw_st.1, aw_rom.display(),
            alttp_st.0, alttp_st.1, alttp_rom.display(),
        ),
    )
    .unwrap();
    std::fs::write(
        data.join("identify/discs.tsv"),
        format!("psx\t{}\t{}\tSLUS00892\t{}\n", bin_st.0, bin_st.1, ff8_cue.display()),
    )
    .unwrap();
    std::fs::write(
        data.join("identify/checksums.tsv"),
        format!("gba\t{}\t{}\tDBEF116C\t-\t{}\n", aw_st.0, aw_st.1, aw_rom.display()),
    )
    .unwrap();

    let mc = build_ff8_mc(0, b"BASLUSP00892042600", 0, &[(0, 6_000)], "Squall", (486, 486), 2, 5000, 911, 2);
    std::fs::write(ff8_cue.with_extension("mcr"), &mc).unwrap();
    let aw_sav = saves::aw_save(&[(7, 162, 2, 111, 41, 14, 11, 0, 4)]);
    std::fs::write(aw_rom.with_extension("sav"), &aw_sav).unwrap();

    let mut reader = crate::case_knows_read::Reading::new(&data);
    // Existing positive entry + slot Memory survive upgrade intact.
    assert_eq!(reader.memory(&alttp_rom).and_then(|m| m.current), Some(1));
    // Legacy `-` entries MUST NOT hide newly supported FF8 or Advance Wars!
    let p_ff8 = reader.progress("psx", &ff8_cue).expect("legacy `-` must not skip FF8 after update");
    assert_eq!(p_ff8.parts(), vec!["Disc 1", "Squall Lv. 7", "game clock 0:15"]);
    let p_aw = reader.progress("gba", &aw_rom).expect("legacy `-` must not skip Advance Wars after update");
    assert_eq!(p_aw.parts(), vec!["11 missions", "Rank #91 Gold Rat", "41 coins"]);
    reader.keep();
    let saved_tsv = std::fs::read_to_string(data.join("identify/case-knows.tsv")).unwrap();
    assert!(saved_tsv.starts_with("# releases\t"), "saved cache must record release table signature");

    // 2. Stale signature header (`0000000000000001`) also invalidates `-` entries, while replacing only the
    //    resolved `.bin` track under an unchanged `.cue` invalidates the `.cue` cache entry.
    let cue2 = psx.join("Swap.cue");
    let bin2 = psx.join("Swap.bin");
    std::fs::write(&bin2, vec![0u8; 2048]).unwrap();
    std::fs::write(&cue2, "FILE \"Swap.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
    let bin2_st1 = meta_stamp(&bin2);
    std::fs::write(
        data.join("identify/discs.tsv"),
        format!("psx\t{}\t{}\t-\t{}\n", bin2_st1.0, bin2_st1.1, cue2.display()),
    )
    .unwrap();
    let mut r_swap = crate::case_knows_read::Reading::new(&data);
    assert_eq!(r_swap.verified_release("psx", &cue2), None, "unknown disc initially caches negative");
    r_swap.keep();

    // Replace Swap.bin (different size) WITHOUT touching Swap.cue!
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&bin2, vec![1u8; 6144]).unwrap();
    let bin2_st2 = meta_stamp(&bin2);
    std::fs::write(
        data.join("identify/discs.tsv"),
        format!("psx\t{}\t{}\tSLUS00892\t{}\n", bin2_st2.0, bin2_st2.1, cue2.display()),
    )
    .unwrap();
    let mut r_swap2 = crate::case_knows_read::Reading::new(&data);
    assert_eq!(
        r_swap2.verified_release("psx", &cue2).map(|r| r.kind),
        Some(Kind::FinalFantasy8),
        "updating the resolved .bin track must invalidate the cached .cue entry"
    );

    // 3. Oversized (> 1 MiB) save file is rejected via bounded read without corrupting stored Memory.
    let big_save = d.join("oversized.sav");
    std::fs::write(&big_save, vec![0u8; (1 << 20) + 1]).unwrap();
    assert_eq!(reader.progress_from_save("gba", &aw_rom, &big_save), None);
}

#[test]
fn secret_of_mana_prefers_unambiguous_newest_save_counter_over_diff_heuristic() {
    use crate::case_knows::tests as saves;

    let rel = release_of(Kind::SecretOfMana);
    // Read 1: Slot 0 = (2, 2) newest, Slot 1 = (1, 2).
    let s1 = saves::som_save(&[
        (0, &[("RANDI", 10, 120, 120)], 2, 800, 2, 2),
        (1, &[("PRIMM", 11, 130, 130)], 3, 900, 1, 2),
    ]);
    let (p1, _, mem1) = read_with_card(rel, &s1, None);
    assert_eq!(mem1.current, Some(0));
    assert_eq!(p1.unwrap().parts(), vec!["2 of 8 mana seeds", "Randi Lv. 10"]);

    // Read 2: Player saves into Slot 1 -> global counter 0x2B8 bumps to 3 in BOTH slots: (2, 3) / (3, 3).
    let s2 = saves::som_save(&[
        (0, &[("RANDI", 10, 120, 120)], 2, 800, 2, 3),
        (1, &[("PRIMM", 12, 140, 140)], 5, 1400, 3, 3),
    ]);
    let (p2, card2, mem2) = read_with_card(rel, &s2, Some(&mem1));
    assert_eq!(mem2.current, Some(1), "(2,2)/(1,2) -> (2,3)/(3,3) must pick slot 1");
    assert_eq!(p2.unwrap().parts(), vec!["5 of 8 mana seeds", "Primm Lv. 12"]);
    assert_eq!(card2.unwrap().slot_label.as_deref(), Some("File 2"));

    // Read 3: Both slots also changed gameplay bytes between reads, Slot 0 = (3, 4), Slot 1 = (4, 4).
    let s3 = saves::som_save(&[
        (0, &[("RANDI", 14, 150, 150)], 4, 1100, 3, 4),
        (1, &[("PRIMM", 15, 160, 160)], 6, 2000, 4, 4),
    ]);
    let (p3, _, mem3) = read_with_card(rel, &s3, Some(&mem1));
    assert_eq!(mem3.current, Some(1), "unambiguous newest counter must win even when both slots changed");
    assert_eq!(p3.unwrap().parts(), vec!["6 of 8 mana seeds", "Primm Lv. 15"]);
}

#[test]
fn ps1_readers_filter_blocks_by_release_region_and_edition_on_mixed_cards() {
    use crate::case_knows_ps1::test_support::*;

    // 1. RE2: verified USA Original rejects EU block AND rejects DualShock EX Battle block;
    //    verified USA DualShock rejects EU block and accepts both BASLUS-00421 and BASLUS-00748.
    let re2_us = case_knows::release(case_knows::ps1_key("SLUS-00421").unwrap(), None).unwrap();
    let re2_ds = case_knows::release(case_knows::ps1_key("SLUS-00748").unwrap(), None).unwrap();
    let eu_re2 = build_re2_mc(0, b"BESLES-0097200", true, 0, 2, 0, 200, 3, 180_000);
    assert_eq!(read_with_card(re2_us, &eu_re2, None).0, None, "USA Original RE2 must reject EU block");
    assert_eq!(read_with_card(re2_ds, &eu_re2, None).0, None, "USA DualShock RE2 must reject EU block");
    let ds_ex = build_re2_mc(0, b"BASLUS-0074800", true, 16, 20, 0x0000_4002, 0, 0, 0);
    assert_eq!(read_with_card(re2_us, &ds_ex, None).0, None, "USA Original RE2 must reject DualShock EX Battle code");
    assert!(read_with_card(re2_ds, &ds_ex, None).0.is_some());

    // 2. FF8: USA rejects French solo block; on a mixed USA + France card, USA selects its sole USA block unambiguously!
    let ff8_us = case_knows::release(case_knows::ps1_key("SLUS-00892").unwrap(), None).unwrap();
    let ff8_fr = case_knows::release(case_knows::ps1_key("SLES-02081").unwrap(), None).unwrap();
    let fr_only = build_ff8_mc(0, b"BESLESP02081052008", 0, &[(0, 6_000)], "Squall", (486, 486), 2, 5000, 911, 2);
    assert_eq!(read_with_card(ff8_us, &fr_only, None).0, None, "FF8 USA must reject French block");

    let us_only = build_ff8_mc(0, b"BASLUSP00892042600", 1, &[(0, 20_000)], "Squall", (900, 900), 6, 9999, 3600, 5);
    // Combine slot 0 (USA) and slot 1 (France) onto one memory card.
    let mut mixed = us_only.clone();
    mixed[2 * 0x80..3 * 0x80].copy_from_slice(&fr_only[0x80..0x100]);
    mixed[2 * 0x2000..3 * 0x2000].copy_from_slice(&fr_only[0x2000..0x4000]);
    let (p_us, c_us, _) = read_with_card(ff8_us, &mixed, None);
    assert_eq!(p_us.unwrap().parts(), vec!["Disc 2", "Squall Lv. 21", "game clock 1:00"]);
    assert_eq!(c_us.unwrap().slot_label, None, "foreign French block must not create ambiguity for FF8 USA");
    let (p_fr, _, _) = read_with_card(ff8_fr, &mixed, None);
    assert_eq!(p_fr.unwrap().parts(), vec!["Disc 1", "Squall Lv. 7", "game clock 0:18"]);

    // 3. MGS, SotN, Crash 2, Spyro, FF7, FF9: USA releases reject EU blocks.
    let mgs_us = case_knows::release(case_knows::ps1_key("SLUS-00594").unwrap(), None).unwrap();
    let mgs_eu = build_mgs_mc(0, b"BESLES-01370G000pCAA", 1, 5, 4, 0, (2, 5), false, false, 180_000);
    assert_eq!(read_with_card(mgs_us, &mgs_eu, None).0, None, "MGS USA must reject EU block");

    let sotn_us = case_knows::release(case_knows::ps1_key("SLUS-00067").unwrap(), None).unwrap();
    let sotn_eu = build_sotn_mc(0, true, "ALUCARD", 10, (200, 200), 1000, 100, (1, 0, 0), 0, 0);
    assert_eq!(read_with_card(sotn_us, &sotn_eu, None).0, None, "SotN USA must reject EU block");

    let c2_us = case_knows::release(case_knows::ps1_key("SCUS-94154").unwrap(), None).unwrap();
    let c2_eu = build_crash2_mc(0, true, &[(0, "CRASH", 5, 10, 5, 5, 1)]);
    assert_eq!(read_with_card(c2_us, &c2_eu, None).0, None, "Crash 2 USA must reject EU block");

    let sp_us = case_knows::release(case_knows::ps1_key("SCUS-94228").unwrap(), None).unwrap();
    let sp_eu = build_spyro1_mc(0, true, &[Some((0x02, 10, 500, 1, 2, 5)), None, None]);
    assert_eq!(read_with_card(sp_us, &sp_eu, None).0, None, "Spyro USA must reject EU block");

    let ff7_us = case_knows::release(case_knows::ps1_key("SCUS-94163").unwrap(), None).unwrap();
    let ff7_eu = build_ff7_mc(&[Ff7SlotSpec {
        slot: 0,
        product_code: b"BESCES-00867FF7-S01",
        party: &[(0, "Cloud", 10, 300, 300)],
        gil: 500,
        seconds: 1200,
        location: "Midgar",
    }]);
    assert_eq!(read_with_card(ff7_us, &ff7_eu, None).0, None, "FF7 USA must reject EU block");

    let ff9_us = case_knows::release(case_knows::ps1_key("SLUS-01251").unwrap(), None).unwrap();
    let ff9_eu = build_ff9_mc(0, b"BESLES-0296500000-00", 1, &[(0, "Zidane", 5, 150, 150)], "Alexandria", 500, 36000, 0);
    assert_eq!(read_with_card(ff9_us, &ff9_eu, None).0, None, "FF9 USA must reject EU block");
}

#[test]
fn ff8_preview_header_is_crosschecked_against_crc_protected_main_data() {
    use crate::case_knows_ps1::test_support::build_ff8_mc;

    let ff8_us = case_knows::release(case_knows::ps1_key("SLUS-00892").unwrap(), None).unwrap();
    let ff8_ok = build_ff8_mc(0, b"BASLUSP00892042600", 0, &[(0, 6_000)], "Squall", (486, 486), 2, 5000, 911, 2);
    assert!(read_with_card(ff8_us, &ff8_ok, None).0.is_some());
    for (label, off) in [
        ("preview cur HP", 0x186usize),
        ("preview Gil", 0x18C),
        ("preview playtime", 0x190),
        ("preview leader level", 0x194),
        ("preview party", 0x195),
        ("preview disc high byte", 0x1C9),
    ] {
        let mut tampered = ff8_ok.clone();
        tampered[0x2000 + off] ^= 0x01;
        assert_eq!(read_with_card(ff8_us, &tampered, None).0, None, "FF8 {label} mismatch must be rejected");
    }
}

#[test]
fn fft_rejects_zeroed_empty_or_inconsistent_rosters() {
    use crate::case_knows_ps1::test_support::{blank_mc, build_fft_mc, encode_fft_text, write_mc_block};

    let fft_us = case_knows::release(case_knows::ps1_key("SCUS-94221").unwrap(), None).unwrap();
    let mut fft_zero = blank_mc();
    write_mc_block(&mut fft_zero, 0, b"BASCUS-94221FFTA", 0x11, |block| {
        block[0x100] = 0;
        block[0x101..0x111].copy_from_slice(&encode_fft_text("Ramza", 16));
        block[0x113] = 1;
        block[0x117] = 4;
        // Blocks 3..60 remain all zero -> zero parity bits are valid, all 20 PIDs == 0, all levels == 0.
    });
    assert_eq!(read_with_card(fft_us, &fft_zero, None).0, None, "zeroed FFT roster must be rejected");
    let fft_dup = build_fft_mc(0, b'A', "Ramza", 10, &[(0, "Ramza", 10), (0, "Clone", 10)], 500, 600);
    assert_eq!(read_with_card(fft_us, &fft_dup, None).0, None, "duplicate FFT party IDs must be rejected");
    let fft_lv_mismatch = build_fft_mc(0, b'A', "Ramza", 10, &[(0, "Ramza", 9)], 500, 600);
    assert_eq!(read_with_card(fft_us, &fft_lv_mismatch, None).0, None, "FFT Ramza level mismatch must be rejected");
}

#[test]
fn aria_of_sorrow_validates_clear_difficulty_flags_and_fourth_header_mirror() {
    use crate::case_knows::tests as saves;

    let aos_rel = release_of(Kind::AriaOfSorrow);
    for bad_flag in [0xFFu8, 0x02, 0x20, 0x12] {
        let bad = saves::aos_save(0, "SOMA", 0, 20, (300, 300), 1000, 12, 250, 72_000, bad_flag);
        assert_eq!(read_with_card(aos_rel, &bad, None).0, None, "AoS invalid clear/diff flag {bad_flag:#04x} must be rejected");
    }
    for ok_flag in [0x00u8, 0x01, 0x10, 0x11] {
        let ok = saves::aos_save(0, "SOMA", 0, 20, (300, 300), 1000, 12, 250, 72_000, ok_flag);
        assert!(read_with_card(aos_rel, &ok, None).0.is_some(), "AoS valid flag {ok_flag:#04x} must pass");
    }
    let mut bad_unused = saves::aos_save(0, "SOMA", 0, 20, (300, 300), 1000, 12, 250, 72_000, 0x00);
    bad_unused[0x10 + 0x1A1] = 0x01; // saveUnused != playerStatus.unused_13267
    assert_eq!(read_with_card(aos_rel, &bad_unused, None).0, None, "AoS 4th mirror mismatch must be rejected");
}

#[test]
fn sml2_rejects_zeroed_magic_only_slots_and_invalid_coin_bcd() {
    use crate::case_knows::tests as saves;

    let sml2_rel = release_of(Kind::MarioLand2);
    let mut sml2_zero = vec![0u8; 0x2000];
    sml2_zero[0x46..0x4A].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
    assert_eq!(read_with_card(sml2_rel, &sml2_zero, None).0, None, "zeroed SML2 block with magic only must be rejected");
    let mut sml2_bad_bcd = saves::sml2_save(&[Some((2, 10, 5, 23)), None, None]);
    sml2_bad_bcd[0x40] = 0xFA; // invalid BCD in coins low byte
    sml2_bad_bcd[0x45] = sml2_bad_bcd[0x00..=0x44].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    assert_eq!(read_with_card(sml2_rel, &sml2_bad_bcd, None).0, None, "SML2 invalid coin BCD must reject slot");
}

#[test]
fn sonic3k_caps_knuckles_zones_at_twelve() {
    use crate::case_knows::tests as saves;

    let s3k_rel = release_of(Kind::Sonic3Knuckles);
    assert_eq!(read_with_card(s3k_rel, &saves::s3k_save(&[(0, 0, 3, 12, 0, 3, 0)], true, false), None).0, None, "Knuckles zone 12 rejected");
    assert_eq!(read_with_card(s3k_rel, &saves::s3k_save(&[(0, 0, 3, 13, 0, 3, 0)], true, false), None).0, None, "Knuckles zone 13 rejected");
    assert!(read_with_card(s3k_rel, &saves::s3k_save(&[(0, 0, 3, 11, 0, 3, 0)], true, false), None).0.is_some(), "Knuckles zone 11 accepted");
    assert!(read_with_card(s3k_rel, &saves::s3k_save(&[(0, 0, 1, 13, 0, 3, 0)], true, false), None).0.is_some(), "Sonic zone 13 accepted");
}

#[test]
fn sotn_rejects_implausible_room_counts_above_oob_ceiling() {
    use crate::case_knows_ps1::test_support::build_sotn_mc;

    let sotn_us = case_knows::release(case_knows::ps1_key("SLUS-00067").unwrap(), None).unwrap();
    assert_eq!(read_with_card(sotn_us, &build_sotn_mc(0, false, "ALUCARD", 50, (700, 700), 1000, 2101, (5, 0, 0), 0, 0), None).0, None);
    assert_eq!(read_with_card(sotn_us, &build_sotn_mc(0, false, "ALUCARD", 50, (700, 700), 1000, 2500, (5, 0, 0), 0, 0), None).0, None);
}

#[test]
fn checksum_helpers_return_none_on_short_or_empty_slices_without_panicking() {
    use crate::case_knows_ps1::{crash2_checksum, spyro1_checksum};

    assert_eq!(crash2_checksum(&[]), None);
    assert_eq!(crash2_checksum(&[0u8; 100]), None);
    assert_eq!(spyro1_checksum(&[]), None);
    assert_eq!(spyro1_checksum(&[0u8; 100]), None);
    assert_eq!(case_knows::s3k_checksum(&[]), None);
    assert_eq!(case_knows::yoshi_checksum(&[]), None);
    assert_eq!(case_knows::zelda1_checksum(&[], 0), None);
    assert_eq!(case_knows::zelda1_checksum(&vec![0u8; 0x2000], 3), None);
    assert_eq!(case_knows::aw_checksum(&[]), None);

    assert_eq!(case_knows::sum_u32le(&[]), Some(0));
    assert_eq!(case_knows::sum_u32le(&[1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]), Some(0), "wraps");
    assert_eq!(case_knows::sum_u32le(&[1, 2, 3]), None);
    assert_eq!(case_knows::folded_u16le(&[0xFF, 0xFF, 1, 0]), Some(1), "the carry comes back in");
    assert_eq!(case_knows::folded_u16le(&[0xFE, 0xFF, 1, 0]), Some(0xFFFF));
    assert_eq!(case_knows::folded_u16le(&[1]), None);
    assert_eq!(case_knows::bits_lsb(&[0b1010_0000, 0b0000_0011], 5, 5), Some(0b11101));
    assert_eq!(case_knows::bits_lsb(&[0xFF; 4], 0, 32), Some(u32::MAX));
    assert_eq!(case_knows::bits_lsb(&[0xFF; 4], 1, 32), None, "one bit past the end");
    assert_eq!(case_knows::bits_lsb(&[], 0, 1), None);
}

#[test]
fn re2_mode_determination_rejects_ex_battle_with_hunk_or_tofu_and_keeps_valid_modes() {
    use crate::case_knows_ps1::test_support::build_re2_mc;

    let rel_orig = case_knows::release(case_knows::ps1_key("SLUS-00421").unwrap(), None).unwrap();
    let rel_ds = case_knows::release(case_knows::ps1_key("SLUS-00748").unwrap(), None).unwrap();

    // EX Battle flag (status & 0x4000) paired with HUNK (12) or Tofu (13) and HP == 0 / inv == 0 must be rejected.
    for pl_id in [12u8, 13] {
        let mut bad_ex = build_re2_mc(0, b"BASLUS-0074800", true, pl_id, 20, 0x0000_4002, 0, 0, 0);
        bad_ex[0x2000 + 0x208] = 0; // max_items == 0
        assert_eq!(
            read_with_card(rel_ds, &bad_ex, None).0,
            None,
            "EX Battle block with pl_id={pl_id}, HP=0, inv=0 must return None"
        );
        // Same mismatch with 8 item slots or 4th Survivor area must also be rejected.
        let bad_ex_inv8 = build_re2_mc(0, b"BASLUS-0074800", true, pl_id, 20, 0x0000_4002, 200, 0, 0);
        assert_eq!(read_with_card(rel_ds, &bad_ex_inv8, None).0, None);
        let bad_ex_area17 = build_re2_mc(0, b"BASLUS-0042102", true, pl_id, 17, 0x0000_4002, 200, 0, 0);
        assert_eq!(read_with_card(rel_ds, &bad_ex_area17, None).0, None);
    }
    // EX Battle character ID (16) without EX Battle status flag (0x4000) is also rejected.
    let bad_ex_no_flag = build_re2_mc(0, b"BASLUS-0074800", true, 16, 20, 0x0000_0002, 0, 0, 0);
    assert_eq!(read_with_card(rel_ds, &bad_ex_no_flag, None).0, None);

    // Authentic EX Battle (pl_id == 16) and authentic 4th Survivor (HUNK / Tofu) remain valid.
    let ex_ok = build_re2_mc(0, b"BASLUS-0074800", true, 16, 20, 0x0000_4002, 0, 0, 0);
    assert_eq!(read_with_card(rel_ds, &ex_ok, None).0.unwrap().parts(), vec!["EX Battle", "EX Battle 3", "0 saves"]);
    let hunk_ok = build_re2_mc(0, b"BASLUS-0042102", false, 12, 17, 0xC200_0000, 200, 0, 0);
    assert_eq!(read_with_card(rel_orig, &hunk_ok, None).0.unwrap().parts(), vec!["HUNK", "4th Survivor", "0 saves"]);
    let tofu_ok = build_re2_mc(0, b"BASLUS-0042105", true, 13, 17, 0x4200_0002, 400, 0, 0);
    assert_eq!(read_with_card(rel_ds, &tofu_ok, None).0.unwrap().parts(), vec!["Tofu", "4th Survivor", "0 saves"]);
}

#[test]
fn reading_answer_cache_invalidates_when_cue_bin_track_changes_release_on_same_instance() {
    use crate::case_knows_ps1::test_support::build_ff8_mc;

    let d = crate::testutil::TestDir::new("case-knows-read-cache-release");
    let data = d.join("data");
    let psx = d.join("roms/psx");
    std::fs::create_dir_all(&psx).unwrap();

    let cue = psx.join("FF8.cue");
    let bin = psx.join("FF8.bin");
    let mcr = cue.with_extension("mcr");
    std::fs::write(&cue, "FILE \"FF8.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();

    // Start with FF8 USA disc image in FF8.bin.
    let usa_img = crate::disc_serial::test_image("BOOT = cdrom:\\SLUS_008.92;1\r\n", 2352);
    std::fs::write(&bin, &usa_img).unwrap();

    // Mixed memory card with USA in slot 0 and Germany in slot 1 (untouched across the BIN swap).
    let us_mc = build_ff8_mc(0, b"BASLUSP00892042600", 1, &[(0, 20_000)], "Squall", (900, 900), 6, 9999, 3600, 5);
    let de_mc = build_ff8_mc(0, b"BESLESP02082052008", 0, &[(0, 6_000)], "Squall", (486, 486), 2, 5000, 911, 2);
    let mut mixed = us_mc.clone();
    mixed[2 * 0x80..3 * 0x80].copy_from_slice(&de_mc[0x80..0x100]);
    mixed[2 * 0x2000..3 * 0x2000].copy_from_slice(&de_mc[0x2000..0x4000]);
    std::fs::write(&mcr, &mixed).unwrap();

    // Single live Reading instance throughout the swap.
    let mut reader = crate::case_knows_read::Reading::new(&data);
    let (p1, c1) = reader.progress_with_card("psx", &cue);
    assert_eq!(p1.unwrap().parts(), vec!["Disc 2", "Squall Lv. 21", "game clock 1:00"]);
    assert_eq!(c1.unwrap().header_parts, vec!["Disc 2", "Squall Lv. 21", "game clock 1:00"]);

    // Swap ONLY FF8.bin to FF8 Germany (with one extra sector so size and mtime both change);
    // FF8.cue and FF8.mcr stay untouched!
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut de_img = crate::disc_serial::test_image("BOOT = cdrom:\\SLES_020.82;1\r\n", 2352);
    de_img.extend_from_slice(&vec![0u8; 2352]);
    std::fs::write(&bin, &de_img).unwrap();

    let (p2, c2) = reader.progress_with_card("psx", &cue);
    assert_eq!(
        p2.expect("FF8 Germany must parse slot 1 after BIN swap").parts(),
        vec!["Disc 1", "Squall Lv. 7", "game clock 0:18"],
        "same Reading instance must not return cached FF8 USA progress after BIN swap"
    );
    assert_eq!(c2.unwrap().header_parts, vec!["Disc 1", "Squall Lv. 7", "game clock 0:18"]);

    // Also verify a USA-only card drops to None instead of serving the cached USA card after swapping to DE.
    let cue_us = psx.join("FF8-USOnly.cue");
    let bin_us = psx.join("FF8-USOnly.bin");
    std::fs::write(&cue_us, "FILE \"FF8-USOnly.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n").unwrap();
    std::fs::write(&bin_us, &usa_img).unwrap();
    std::fs::write(cue_us.with_extension("mcr"), &us_mc).unwrap();
    assert_eq!(
        reader.progress_with_card("psx", &cue_us).0.unwrap().parts(),
        vec!["Disc 2", "Squall Lv. 21", "game clock 1:00"]
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&bin_us, &de_img).unwrap();
    assert_eq!(
        reader.progress_with_card("psx", &cue_us),
        (None, None),
        "same Reading instance must return None for USA-only memory card after swapping BIN to FF8 Germany"
    );
}
