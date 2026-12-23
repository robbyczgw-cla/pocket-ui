//! PlayStation 1 memory card readers (`.mcr`, `.srm`, `.mcd`, 128 KiB).
//!
//! Validates the PS1 memory card header (`"MC"` + frame XOR), directory frames (allocation flag
//! `0x51`, 8 KiB single-block size, `0xFFFF` link, XOR checksum, game product code), and the PS1
//! `"SC"` save block header before applying each game's own checksum or structural mirror guards.
//!
//! Supported games:
//! * Final Fantasy VII (`read_ff7`): CRC-16/GENIBUS (`crc16_ccitt ^ 0xFFFF`).
//! * Final Fantasy VIII (`read_ff8`): FF8 CRC-16 (with the original PS1 ROM table quirk `tab[255] == 0`) + `0x08FF`
//!   over main data `0x1D0..0x1520`; preview header (`0x180..0x1CF`) is cross-checked against main on Gil, play time,
//!   party, leader level and leader current HP (disc, custom Squall/Rinoa names, max HP and save count sit outside
//!   the game's own CRC).
//! * Final Fantasy IX (`read_ff9`): CRC-16/X.25 without final XOR (`0x8408`) + `05 00 03 00`.
//! * Final Fantasy Tactics (`read_fft`): 57-bit block parity over 128-byte blocks `3..60`, `format_version == 4`,
//!   and active roster consistency (unique party IDs `< 20`, levels 1 to 99, at least one plausibly named unit).
//! * Crash Bandicoot 2: Cortex Strikes Back (`read_crash2`): 32-bit additive sum (`init 0x12345678`) across all 4
//!   slots (shared checksum bytes `0x24..0x28` excluded from slot 1's change fingerprint).
//! * Spyro the Dragon (`read_spyro1`): per-slot 32-bit byte sum over `0x58C` bytes + visited-level empty-slot guard.
//! * Metal Gear Solid (`read_mgs`): CRC-32/ISO-HDLC across all 3 redundant 2,624-byte banks + `'G'` game-save prefix.
//! * Castlevania: Symphony of the Night (`read_sotn`): no native checksum; guarded by SC title, `saveSize`, 6-field
//!   `SaveInfo` / `PlayerStatus` mirror equality, and a 2,100-room plausibility ceiling (1,890 standard bar cap).
//! * Resident Evil 2 (`read_re2`): no native checksum; guarded by `_CARD` header, `"ＲＥ２　"` Shift-JIS title,
//!   non-empty payload, and mode-coupled inventory/character/area/HP bounds across Story, 4th Survivor and EX Battle.

use crate::case_knows::{crc16_ccitt, pick, print, Memory, Progress};
use crate::case_knows_card::{format_thousands, rpg_party_card, CardSection, PartyMember, ProgressCard};

/// Standard PlayStation 1 memory card size: 16 blocks of 8 KiB (128 KiB).
pub const MC_SIZE: usize = 0x20000;
const BLOCK_SIZE: usize = 0x2000;
const FRAME_SIZE: usize = 0x80;
/// Offset of Final Fantasy VII's save record inside its 8 KiB PS1 block (after the 512-byte SC icon header).
pub const FF7_DATA_OFFSET: usize = 0x0200;
/// Checksum header (4 bytes) + 4,340-byte payload (`0x10F4`).
pub const FF7_DATA_LEN: usize = 0x10F8;

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn i16le(b: &[u8], at: usize) -> i16 {
    i16::from_le_bytes([b[at], b[at + 1]])
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn i32le(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn xor_frame_ok(frame: &[u8]) -> bool {
    frame.len() == FRAME_SIZE && frame.iter().fold(0u8, |a, &b| a ^ b) == 0
}

fn is_pal_code(code: &[u8]) -> bool {
    code.starts_with(b"BE")
}

/// One validated single-block entry inside a 128 KiB PS1 memory card.
struct McBlock<'a> {
    product_code: &'a [u8],
    block: &'a [u8],
}

fn valid_mc_header(save: &[u8]) -> bool {
    save.len() >= MC_SIZE && &save[..2] == b"MC" && xor_frame_ok(&save[..FRAME_SIZE])
}

/// Returns the validated 8 KiB `"SC"` block and NUL-trimmed product code for directory slot `slot` (`0..15`).
fn mc_block(save: &[u8], slot: usize) -> Option<McBlock<'_>> {
    if slot >= 15 {
        return None;
    }
    let dir = &save[(slot + 1) * FRAME_SIZE..(slot + 2) * FRAME_SIZE];
    if !xor_frame_ok(dir) {
        return None;
    }
    if u32le(dir, 0) != 0x0000_0051 || u32le(dir, 4) != BLOCK_SIZE as u32 || u16le(dir, 8) != 0xFFFF {
        return None;
    }
    let raw_code = &dir[0x0A..0x1E];
    let end = raw_code.iter().position(|&b| b == 0).unwrap_or(raw_code.len());
    let product_code = &raw_code[..end];
    let block = &save[(slot + 1) * BLOCK_SIZE..(slot + 2) * BLOCK_SIZE];
    if &block[..2] != b"SC" {
        return None;
    }
    Some(McBlock { product_code, block })
}

// ---- checksums & text codecs ------------------------------------------------------------------------------------

/// Final Fantasy VII's block checksum: CRC-16 CCITT (init `0xFFFF`, poly `0x1021`) inverted (`^ 0xFFFF`).
pub fn ff7_checksum(payload: &[u8]) -> u16 {
    crc16_ccitt(payload) ^ 0xFFFF
}

/// Final Fantasy VIII's block checksum: CRC-16 CCITT (`poly 0x1021`, `init 0xFFFF`, inverted output) with the
/// original PlayStation ROM table quirk where entry `255` (`0xFF`) stays `0x0000`.
pub fn ff8_crc16(data: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut t = [0u16; 256];
        let mut i = 0;
        while i < 255 {
            let mut c = (i as u16) << 8;
            let mut k = 0;
            while k < 8 {
                c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t[255] = 0x0000;
        t
    };
    let crc = data.iter().fold(0xFFFFu16, |c, &b| TABLE[((c >> 8) as u8 ^ b) as usize] ^ (c << 8));
    !crc
}

/// Final Fantasy IX's block checksum: reflected CRC-16 (`poly 0x8408`, `init 0xFFFF`, no final XOR).
pub fn ff9_crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
        }
    }
    crc
}

/// Decodes a Western Final Fantasy VII string (`0xFF` terminator, `0x00..=0x5E` = ASCII + 0x20).
/// Returns `None` on empty strings or any byte outside the printable Western range.
pub fn ff7_text(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0xFF => break,
            0x00..=0x5E => out.push((b + 0x20) as char),
            _ => return None,
        }
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Decodes a Western Final Fantasy VIII string (`0x00` terminator).
pub fn ff8_text(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let ch = match b {
            0x00 => break,
            0x20 => ' ',
            0x21..=0x2A => (b'0' + (b - 0x21)) as char,
            0x45..=0x5E => (b'A' + (b - 0x45)) as char,
            0x5F..=0x78 => (b'a' + (b - 0x5F)) as char,
            0x2B => '%',
            0x2C => '/',
            0x2D => ':',
            0x2E => '!',
            0x2F => '?',
            0x31 => '+',
            0x32 => '-',
            0x33 => '=',
            0x34 => '*',
            0x35 => '&',
            0x36 => '"',
            0x37 => '"',
            0x38 => '(',
            0x39 => ')',
            0x3B => '.',
            0x3C => ',',
            0x3D => '~',
            0x42 => '\'',
            _ => return None,
        };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Decodes a Western PlayStation Final Fantasy IX string (`0xFF` terminator).
pub fn ff9_text(bytes: &[u8]) -> Option<String> {
    const PUNCT_A: [char; 6] = ['+', '-', '=', '*', '%', ' '];
    const PUNCT_B: [char; 6] = ['(', '!', '?', '"', ':', '.'];
    const PUNCT_C: [char; 6] = [')', ',', '/', '·', '~', '&'];
    let mut out = String::new();
    for &b in bytes {
        let ch = match b {
            0xFF => break,
            0x00..=0x09 => (b'0' + b) as char,
            0x0A..=0x0F => PUNCT_A[(b - 0x0A) as usize],
            0x10..=0x29 => (b'A' + (b - 0x10)) as char,
            0x2A..=0x2F => PUNCT_B[(b - 0x2A) as usize],
            0x30..=0x49 => (b'a' + (b - 0x30)) as char,
            0x4A..=0x4F => PUNCT_C[(b - 0x4A) as usize],
            0x55 => '\'',
            _ => return None,
        };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Decodes a Western Final Fantasy Tactics string (`0xFE` / `0xFF` terminator).
pub fn fft_text(bytes: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in bytes {
        let ch = match b {
            0xFE | 0xFF => break,
            0x00..=0x09 => (b'0' + b) as char,
            0x0A..=0x23 => (b'A' + (b - 0x0A)) as char,
            0x24..=0x3D => (b'a' + (b - 0x24)) as char,
            0x3E => '!',
            0x40 => '?',
            0x42 => '+',
            0x44 => '/',
            0x45 => ':',
            0x4E => '.',
            0x5B => '-',
            0x5F => '\'',
            0xFA => ' ',
            _ => return None,
        };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

// ---- Final Fantasy VII ------------------------------------------------------------------------------------------

const fn ps1_tag(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

fn is_ff7_product_code(release_key: u32, code: &[u8]) -> bool {
    let prefix: &[u8] = match release_key {
        k if k == ps1_tag(b"FF7U") => b"BASCUS-94163FF7-S",
        k if k == ps1_tag(b"FF7E") => b"BESCES-00867FF7-S",
        _ => return false,
    };
    code.len() == prefix.len() + 2
        && code.starts_with(prefix)
        && code[prefix.len()].is_ascii_digit()
        && code[prefix.len() + 1].is_ascii_digit()
}

/// Reads a PS1 128 KiB memory card image as Final Fantasy VII for `release_key` (`FF7U` / `FF7E`).
///
/// Multi-slot disambiguation uses `case_knows::Memory`: a single valid save wins immediately;
/// multiple valid saves require a changed slot fingerprint so Pocket UI never guesses.
pub(crate) fn read_ff7(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }

    let slot_data = |slot: usize| -> Option<&[u8]> {
        let entry = mc_block(save, slot)?;
        if !is_ff7_product_code(release_key, entry.product_code) {
            return None;
        }
        let ff7 = entry.block.get(FF7_DATA_OFFSET..FF7_DATA_OFFSET + FF7_DATA_LEN)?;
        if u16le(ff7, 2) != 0 || u16le(ff7, 0) != ff7_checksum(&ff7[4..]) {
            return None;
        }
        Some(ff7)
    };

    let valid: Vec<(usize, u32)> = (0..15).filter_map(|i| slot_data(i).map(|d| (i, print(d)))).collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(ff7) = slot_data(chosen) else {
        return (None, None, memory);
    };

    // Preview clock at 0x0024 (seconds); cross-check upper bound.
    let seconds = u32le(ff7, 0x0024);
    let hours = seconds / 3600;
    let minutes = (seconds / 60 % 60) as u8;
    if hours > 999 {
        return (None, None, memory);
    }
    let hours = hours as u16;

    // Active party IDs at 0x04F8..0x04FB (fallback to preview portrait IDs at 0x0005..0x0008).
    let party_ids = if ff7[0x04F8..0x04FB].iter().any(|&id| id < 9) {
        &ff7[0x04F8..0x04FB]
    } else {
        &ff7[0x0005..0x0008]
    };

    let mut members = Vec::new();
    for &id in party_ids {
        if id == 0xFF || id >= 9 {
            continue;
        }
        let base = 0x0054 + id as usize * 0x84;
        let rec = &ff7[base..base + 0x84];
        let level = rec[0x01];
        if !(1..=99).contains(&level) {
            continue;
        }
        let Some(name) = ff7_text(&rec[0x10..0x1C]) else {
            continue;
        };
        let cur_hp = u16le(rec, 0x2C);
        let max_hp = u16le(rec, 0x2E);
        let hp = ((1..=9999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        members.push(PartyMember {
            name,
            level,
            hp,
            is_egg: false,
            icon_index: None,
        });
    }

    // Fallback to preview leader if character records were empty.
    if members.is_empty() {
        let level = ff7[0x0004];
        if (1..=99).contains(&level) {
            if let Some(name) = ff7_text(&ff7[0x0008..0x0018]) {
                let cur_hp = u16le(ff7, 0x0018);
                let max_hp = u16le(ff7, 0x001A);
                let hp = ((1..=9999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
                members.push(PartyMember {
                    name,
                    level,
                    hp,
                    is_egg: false,
                    icon_index: None,
                });
            }
        }
    }

    let lead = members.first().map(|m| (m.name.clone(), m.level));
    let progress = Progress::Hero { lead, hours, minutes };

    let mut stats = Vec::new();
    let gil = u32le(ff7, 0x0020);
    if gil <= 9_999_999 {
        stats.push(("Gil", format_thousands(gil)));
    }
    if let Some(loc) = ff7_text(&ff7[0x0028..0x0048]) {
        stats.push(("Place", loc));
    }

    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

// ---- Castlevania: Symphony of the Night -------------------------------------------------------------------------

const SOTN_TITLE_PREFIX: &[u8] = &[
    0x82, 0x62, 0x82, 0x60, 0x82, 0x72, 0x82, 0x73, 0x82, 0x6B, 0x82, 0x64,
    0x82, 0x75, 0x82, 0x60, 0x82, 0x6D, 0x82, 0x68, 0x82, 0x60, 0x81, 0x7C,
];

/// Standard SotN room count across normal and inverted castles (200.6%).
const SOTN_MAX_NORMAL_ROOMS: u16 = 1890;
/// Upper plausibility bound allowing known out-of-bounds glitch saves (~222.9%) while rejecting corrupt counts.
const SOTN_MAX_PLAUSIBLE_ROOMS: u16 = 2100;

fn sotn_entry(release_key: u32, save: &[u8], slot: usize) -> Option<(&[u8], usize)> {
    let entry = mc_block(save, slot)?;
    let (expected_icon, info_base, expected_size) = match release_key {
        k if k == ps1_tag(b"STNU") && entry.product_code.starts_with(b"BASLUS-00067DRAX") => (0x13u8, 0x200usize, 0x11CCi32),
        k if k == ps1_tag(b"STNE") && entry.product_code.starts_with(b"BESLES-00524DRAX") => (0x11u8, 0x100usize, 0x10CCi32),
        _ => return None,
    };
    let block = entry.block;
    if block[0x02] != expected_icon || block[0x03] != 0x01 {
        return None;
    }
    if !block[0x04..0x44].starts_with(SOTN_TITLE_PREFIX) {
        return None;
    }
    if i32le(block, info_base + 0x34) != expected_size {
        return None;
    }
    let status_base = info_base + 0x38;
    // Mirror consistency guards between SaveInfo and PlayerStatus (no native checksum in SotN).
    if block[info_base..info_base + 0x0C] != block[status_base + 0x22C..status_base + 0x238] {
        return None;
    }
    let level = i32le(block, info_base + 0x0C);
    let gold = i32le(block, info_base + 0x10);
    let hours = i32le(block, info_base + 0x14);
    let minutes = i32le(block, info_base + 0x18);
    let seconds = i32le(block, info_base + 0x1C);
    let end_flags = u32le(block, info_base + 0x24);
    let rooms = u16le(block, info_base + 0x2A);
    let character = i32le(block, info_base + 0x30);
    if level != i32le(block, status_base + 0x284)
        || gold != i32le(block, status_base + 0x28C)
        || hours != i32le(block, status_base + 0x2CC)
        || minutes != i32le(block, status_base + 0x2D0)
        || seconds != i32le(block, status_base + 0x2D4)
    {
        return None;
    }
    if !(1..=99).contains(&level)
        || !(0..=999_999).contains(&gold)
        || !(0..=999).contains(&hours)
        || !(0..=59).contains(&minutes)
        || !(0..=59).contains(&seconds)
        || rooms > SOTN_MAX_PLAUSIBLE_ROOMS
        || !(0..=1).contains(&character)
        || end_flags > 3
    {
        return None;
    }
    let hp = i32le(block, status_base + 0x23C);
    let hp_max = i32le(block, status_base + 0x240);
    if hp < 0 || !(1..=9999).contains(&hp_max) || hp > hp_max {
        return None;
    }
    Some((block, info_base))
}

/// Reads a PS1 128 KiB memory card image as Castlevania: Symphony of the Night for `release_key`.
pub(crate) fn read_sotn(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| sotn_entry(release_key, save, i).map(|(blk, base)| (i, print(&blk[base..base + 0x350]))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some((block, info_base)) = sotn_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };
    let status_base = info_base + 0x38;
    let level = i32le(block, info_base + 0x0C) as u8;
    let gold = i32le(block, info_base + 0x10) as u32;
    let hours = i32le(block, info_base + 0x14) as u16;
    let minutes = i32le(block, info_base + 0x18) as u8;
    let cleared = u32le(block, info_base + 0x24) != 0;
    let rooms = u16le(block, info_base + 0x2A);
    let character = i32le(block, info_base + 0x30);
    let hp = i32le(block, status_base + 0x23C) as u16;
    let hp_max = i32le(block, status_base + 0x240) as u16;
    let map_tenths = ((rooms as u32 * 1000) / 942).min(9999) as u16;
    let hero = if character == 1 { "Richter" } else { "Alucard" };

    let progress = Progress::Castle {
        hero,
        level: (character == 0).then_some(level),
        map_tenths,
        souls: None,
        cleared,
        hours,
        minutes,
    };

    let mut stats = vec![
        ("HP", format!("{hp}/{hp_max}")),
        ("Gold", format_thousands(gold)),
    ];
    if cleared {
        stats.push(("Status", "Cleared".into()));
    }
    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = ProgressCard::new(
        slot_label,
        progress.parts(),
        Some((hours, minutes)),
        vec![
            CardSection::ProgressBar {
                label: "Castle",
                done: rooms.min(SOTN_MAX_NORMAL_ROOMS),
                of: SOTN_MAX_NORMAL_ROOMS,
                detail: Some(format!("{}.{}%", map_tenths / 10, map_tenths % 10)),
            },
            CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

// ---- Final Fantasy VIII -----------------------------------------------------------------------------------------

fn is_ff8_product_code(release_key: u32, code: &[u8]) -> bool {
    let prefixes: &[&[u8]] = match release_key {
        k if k == ps1_tag(b"FF8U") => &[b"BASLUSP00892"],
        k if k == ps1_tag(b"FF8E") => &[b"BESLESP02080", b"BESCESP02080"],
        k if k == ps1_tag(b"FF8F") => &[b"BESLESP02081"],
        k if k == ps1_tag(b"FF8D") => &[b"BESLESP02082"],
        k if k == ps1_tag(b"FF8I") => &[b"BESLESP02083"],
        k if k == ps1_tag(b"FF8S") => &[b"BESLESP02084"],
        _ => return false,
    };
    prefixes.iter().any(|p| code.starts_with(p))
}

fn ff8_entry(release_key: u32, save: &[u8], slot: usize) -> Option<McBlock<'_>> {
    let entry = mc_block(save, slot)?;
    if !is_ff8_product_code(release_key, entry.product_code) {
        return None;
    }
    let block = entry.block;
    if u16le(block, 0x182) != 0x08FF {
        return None;
    }
    let calc = ff8_crc16(&block[0x1D0..0x1520]);
    if u16le(block, 0x180) != calc || u16le(block, 0x1520) != calc {
        return None;
    }
    // Cross-check preview header (0x180..0x1CF, outside the game's own CRC) against the CRC-protected
    // main block (0x1D0..0x1520) on every field mirrored there: Gil, play time, party, leader level and
    // leader current HP. Disc (0x1C8), Squall/Rinoa names (0x198..0x1B0), max HP (0x188) and save count
    // (0x18A) exist only in the preview header in FF8's native PS1 format.
    if u32le(block, 0x18C) != u32le(block, 0xC8C)
        || u32le(block, 0x190) != u32le(block, 0xE50)
        || block[0x195..0x198] != block[0xC74..0xC77]
        || u32le(block, 0x1C8) > 3
    {
        return None;
    }
    if let Some(&leader_id) = block[0xC74..0xC77].iter().find(|&&id| id < 8) {
        let base = 0x610 + leader_id as usize * 152;
        let main_cur_hp = u16le(block, base);
        let main_lv = ((u32le(block, base + 0x04) / 1000) + 1).min(100) as u8;
        if u16le(block, 0x186) != main_cur_hp || block[0x194] != main_lv {
            return None;
        }
    }
    Some(entry)
}

/// Reads a PS1 128 KiB memory card image as Final Fantasy VIII for `release_key`.
pub(crate) fn read_ff8(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    const DEFAULT_NAMES: [&str; 8] = ["Squall", "Zell", "Irvine", "Quistis", "Rinoa", "Selphie", "Seifer", "Edea"];
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| ff8_entry(release_key, save, i).map(|e| (i, print(&e.block[0x180..0x1522]))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(entry) = ff8_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };
    let block = entry.block;
    let disc = (u32le(block, 0x1C8) + 1) as u8;
    let freq = if is_pal_code(entry.product_code) { 50u32 } else { 60u32 };
    let total_mins = u32le(block, 0xE50) / freq;
    let hours = total_mins / 60;
    let minutes = (total_mins % 60) as u8;
    if hours > 999 {
        return (None, None, memory);
    }
    let hours = hours as u16;

    let hp_max_leader = u16le(block, 0x188);
    let mut members = Vec::new();
    for &id in &block[0xC74..0xC77] {
        if id >= 8 {
            continue;
        }
        let base = 0x610 + id as usize * 152;
        let cur_hp = u16le(block, base);
        let exp = u32le(block, base + 0x04);
        let level = ((exp / 1000) + 1).min(100) as u8;
        let name = match id {
            0 => ff8_text(&block[0x198..0x1A4]).unwrap_or_else(|| DEFAULT_NAMES[0].to_string()),
            4 => ff8_text(&block[0x1A4..0x1B0]).unwrap_or_else(|| DEFAULT_NAMES[4].to_string()),
            _ => DEFAULT_NAMES[id as usize].to_string(),
        };
        let hp = if members.is_empty() && (1..=9999).contains(&hp_max_leader) && cur_hp <= hp_max_leader {
            Some((cur_hp, hp_max_leader))
        } else {
            None
        };
        members.push(PartyMember {
            name,
            level,
            hp,
            is_egg: false,
            icon_index: None,
        });
    }

    let gfs = (0..16).filter(|&i| block[0x1D0 + i * 68 + 0x11] != 0).count() as u16;
    let gil = u32le(block, 0xC8C);
    let save_count = u16le(block, 0x18A);

    let lead = members.first().map(|m| (m.name.clone(), m.level));
    let lead_level = members.first().map(|m| m.level);
    let progress = Progress::DiscRpg {
        disc,
        lead,
        lead_level,
        hours,
        minutes,
    };

    let mut sections = Vec::new();
    if !members.is_empty() {
        sections.push(CardSection::Party(members));
    }
    sections.push(CardSection::ProgressBar {
        label: "Guardian Forces",
        done: gfs,
        of: 16,
        detail: None,
    });
    let mut stats = Vec::new();
    if gil <= 99_999_999 {
        stats.push(("Gil", format_thousands(gil)));
    }
    if save_count > 0 && save_count <= 9999 {
        stats.push(("Saves", save_count.to_string()));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }

    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = ProgressCard::new(slot_label, progress.parts(), Some((hours, minutes)), sections);
    (Some(progress), Some(card), memory)
}

// ---- Final Fantasy IX -------------------------------------------------------------------------------------------

fn is_ff9_product_code(release_key: u32, code: &[u8]) -> bool {
    let prefixes: &[&[u8]] = match release_key {
        k if k == ps1_tag(b"FF9U") => &[b"BASLUS-01251", b"BASLUS-01295", b"BASLUS-01296", b"BASLUS-01297"],
        k if k == ps1_tag(b"FF9E") => &[b"BESLES-02965", b"BESLES-12965", b"BESLES-22965", b"BESLES-32965"],
        k if k == ps1_tag(b"FF9F") => &[b"BESLES-02966", b"BESLES-12966", b"BESLES-22966", b"BESLES-32966"],
        k if k == ps1_tag(b"FF9D") => &[b"BESLES-02967", b"BESLES-12967", b"BESLES-22967", b"BESLES-32967"],
        k if k == ps1_tag(b"FF9I") => &[b"BESLES-02968", b"BESLES-12968", b"BESLES-22968", b"BESLES-32968"],
        k if k == ps1_tag(b"FF9S") => &[b"BESLES-02969", b"BESLES-12969", b"BESLES-22969", b"BESLES-32969"],
        _ => return false,
    };
    prefixes.iter().any(|p| code.starts_with(p))
}

fn ff9_entry(release_key: u32, save: &[u8], slot: usize) -> Option<McBlock<'_>> {
    let entry = mc_block(save, slot)?;
    if !is_ff9_product_code(release_key, entry.product_code) {
        return None;
    }
    let block = entry.block;
    if block[0x0100..0x0104] != [0x05, 0x00, 0x03, 0x00] {
        return None;
    }
    if ff9_crc16(&block[0x0000..0x13FE]) != u16le(block, 0x13FE) {
        return None;
    }
    Some(entry)
}

/// Reads a PS1 128 KiB memory card image as Final Fantasy IX for `release_key`.
pub(crate) fn read_ff9(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| ff9_entry(release_key, save, i).map(|e| (i, print(&e.block[0x0100..0x1400]))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(entry) = ff9_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };
    let block = entry.block;
    let disc = match block[0x0104] {
        1 => 1,
        2 => 2,
        4 => 3,
        8 => 4,
        _ => return (None, None, memory),
    };
    let freq = if is_pal_code(entry.product_code) { 50u32 } else { 60u32 };
    let seconds = u32le(block, 0x012C) / freq;
    let hours = seconds / 3600;
    let minutes = ((seconds / 60) % 60) as u8;
    if hours > 999 {
        return (None, None, memory);
    }
    let hours = hours as u16;

    let mut members = Vec::new();
    for &id in &block[0x0EE0..0x0EE4] {
        if id >= 9 {
            continue;
        }
        let base = 0x09D0 + id as usize * 0x90;
        let level = block[base + 0x0B];
        if !(1..=99).contains(&level) {
            continue;
        }
        let Some(name) = ff9_text(&block[base..base + 0x0A]) else {
            continue;
        };
        let cur_hp = u16le(block, base + 0x10);
        let max_hp = u16le(block, base + 0x18);
        let hp = ((1..=9999).contains(&max_hp) && cur_hp <= max_hp).then_some((cur_hp, max_hp));
        members.push(PartyMember {
            name,
            level,
            hp,
            is_egg: false,
            icon_index: None,
        });
    }

    let preview_lv = block[0x0105];
    let lead = members
        .first()
        .filter(|m| !m.name.chars().all(|c| c == '?'))
        .map(|m| (m.name.clone(), m.level))
        .or_else(|| {
            (1..=99)
                .contains(&preview_lv)
                .then(|| ff9_text(&block[0x0106..0x0110]).filter(|n| !n.chars().all(|c| c == '?')))
                .flatten()
                .map(|n| (n, preview_lv))
        });
    let lead_level = members
        .first()
        .map(|m| m.level)
        .or_else(|| (1..=99).contains(&preview_lv).then_some(preview_lv));

    let progress = Progress::DiscRpg {
        disc,
        lead,
        lead_level,
        hours,
        minutes,
    };

    let mut stats = Vec::new();
    let gil = u32le(block, 0x0EE8);
    if gil <= 9_999_999 {
        stats.push(("Gil", format_thousands(gil)));
    }
    if let Some(loc) = ff9_text(&block[0x0110..0x012C]) {
        stats.push(("Place", loc));
    }
    let tm_wins = i16le(block, 0x1178);
    if (1..=9999).contains(&tm_wins) {
        stats.push(("Tetra Master", format!("{tm_wins}W")));
    }

    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

// ---- Final Fantasy Tactics --------------------------------------------------------------------------------------

fn fft_parity_ok(block: &[u8]) -> bool {
    let parity_bits = &block[0x118..0x120];
    for i in 3..60usize {
        let chunk = &block[i * 128..(i + 1) * 128];
        let parity: u32 = chunk.iter().map(|b| b.count_ones()).sum::<u32>() & 1;
        let expected = ((parity_bits[i / 8] >> (7 - (i % 8))) & 1) as u32;
        if parity != expected {
            return false;
        }
    }
    true
}

fn fft_roster(block: &[u8], ramza_lv: u8) -> Option<(usize, Vec<(u8, PartyMember)>)> {
    let mut seen_pids = 0u32;
    let mut unit_count = 0usize;
    let mut roster: Vec<(u8, PartyMember)> = Vec::new();
    for u in 0..20usize {
        let base = 0x484 + u * 0xE0;
        let pid = block[base + 0x01];
        if pid == 0xFF {
            continue;
        }
        if pid >= 20 {
            return None;
        }
        let bit = 1u32 << pid;
        if (seen_pids & bit) != 0 {
            return None;
        }
        seen_pids |= bit;
        let lv = block[base + 0x16];
        if !(1..=99).contains(&lv) {
            return None;
        }
        if pid == 0 && lv != ramza_lv {
            return None;
        }
        unit_count += 1;
        if let Some(name) = fft_text(&block[base + 0xBE..base + 0xCE]) {
            roster.push((
                pid,
                PartyMember {
                    name,
                    level: lv,
                    hp: None,
                    is_egg: false,
                    icon_index: None,
                },
            ));
        }
    }
    if unit_count == 0 || roster.is_empty() {
        return None;
    }
    Some((unit_count, roster))
}

fn fft_entry(release_key: u32, save: &[u8], slot: usize) -> Option<&[u8]> {
    if release_key != ps1_tag(b"FFTU") {
        return None;
    }
    let entry = mc_block(save, slot)?;
    let prefix = b"BASCUS-94221FFT";
    if entry.product_code.len() != prefix.len() + 1
        || !entry.product_code.starts_with(prefix)
        || !(b'A'..=b'O').contains(&entry.product_code[prefix.len()])
    {
        return None;
    }
    let block = entry.block;
    let ramza_lv = block[0x113];
    if block[0x100] > 14 || block[0x117] != 4 || !(1..=99).contains(&ramza_lv) || !fft_parity_ok(block) {
        return None;
    }
    fft_roster(block, ramza_lv)?;
    Some(block)
}

/// Reads a PS1 128 KiB memory card image as Final Fantasy Tactics for `release_key`.
pub(crate) fn read_fft(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| fft_entry(release_key, save, i).map(|blk| (i, print(&blk[0x100..0x1E00]))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(block) = fft_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };

    let elapsed = i32le(block, 0x120);
    if elapsed < 0 {
        return (None, None, memory);
    }
    let hours = (elapsed as u32) / 3600;
    let minutes = (((elapsed as u32) % 3600) / 60) as u8;
    if hours > 999 {
        return (None, None, memory);
    }
    let hours = hours as u16;

    let ramza_lv = block[0x113];
    let ramza_name = fft_text(&block[0x101..0x111]);
    let Some((unit_count, mut roster)) = fft_roster(block, ramza_lv) else {
        return (None, None, memory);
    };
    let units = unit_count.min(16) as u8;

    // Keep Ramza first, followed by the highest-level companions (up to 6 total).
    let mut members = Vec::new();
    if let Some(pos) = roster.iter().position(|(pid, _)| *pid == 0) {
        members.push(roster.remove(pos).1);
    } else if let Some(name) = ramza_name.clone() {
        members.push(PartyMember {
            name,
            level: ramza_lv,
            hp: None,
            is_egg: false,
            icon_index: None,
        });
    }
    roster.sort_by(|a, b| b.1.level.cmp(&a.1.level));
    for (_, m) in roster.into_iter().take(5) {
        members.push(m);
    }

    let lead = ramza_name
        .or_else(|| members.first().map(|m| m.name.clone()))
        .map(|n| (n, ramza_lv));
    let progress = Progress::Squad {
        lead,
        units,
        hours,
        minutes,
    };

    let mut stats = vec![("Units", format!("{units}/16"))];
    let gil = u32le(block, 0x1934);
    if gil <= 99_999_999 {
        stats.push(("Gil", format_thousands(gil)));
    }

    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = rpg_party_card(&progress, slot_label, Some((hours, minutes)), members, stats);
    (Some(progress), Some(card), memory)
}

// ---- Crash Bandicoot 2: Cortex Strikes Back ---------------------------------------------------------------------

const CRASH2_SLOT_LEN: usize = 0x2A4;
const CRASH2_PAYLOAD_LEN: usize = CRASH2_SLOT_LEN * 4;
const CRASH2_BOSSES: [(u8, usize); 5] = [(0x40, 0), (0x01, 1), (0x08, 0), (0x02, 1), (0x80, 0)];
const CRASH2_COMMON: [(u8, usize); 27] = [
    (0x40, 3), (0x40, 1), (0x02, 3), (0x80, 3), (0x01, 3),
    (0x02, 2), (0x01, 4), (0x20, 3), (0x08, 3), (0x08, 4),
    (0x02, 4), (0x04, 1), (0x04, 4), (0x40, 2), (0x80, 2),
    (0x20, 1), (0x20, 2), (0x08, 2), (0x80, 1), (0x10, 4),
    (0x01, 2), (0x04, 2), (0x10, 1), (0x04, 3), (0x40, 4),
    (0x20, 4), (0x80, 4),
];
const CRASH2_SECOND_GEMS: [(u8, usize); 15] = [
    (0x20, 7), (0x04, 7), (0x02, 0), (0x04, 0), (0x08, 7),
    (0x40, 7), (0x08, 0), (0x10, 0), (0x01, 1), (0x02, 1),
    (0x02, 7), (0x10, 7), (0x20, 0), (0x40, 0), (0x80, 0),
];

/// Crash Bandicoot 2 checksum over the 2,704-byte 4-slot payload (word 9 skipped).
pub(crate) fn crash2_checksum(payload: &[u8]) -> Option<u32> {
    if payload.len() < CRASH2_PAYLOAD_LEN {
        return None;
    }
    let mut sum = 0x1234_5678u32;
    for w in 0..(CRASH2_PAYLOAD_LEN / 4) {
        if w != 9 {
            sum = sum.wrapping_add(u32le(payload, w * 4));
        }
    }
    Some(sum)
}

fn crash2_slot_print(slot: &[u8], slot_idx: usize) -> u32 {
    if slot_idx == 0 {
        // Bytes 0x24..0x28 of slot 0 hold the shared 4-slot checksum; exclude them so saving
        // into slots 1..3 never alters slot 0's fingerprint.
        let mut copy = [0u8; CRASH2_SLOT_LEN];
        copy.copy_from_slice(slot);
        copy[0x24..0x28].fill(0);
        print(&copy)
    } else {
        print(slot)
    }
}

fn crash2_payload(release_key: u32, save: &[u8], mc_slot: usize) -> Option<&[u8]> {
    let entry = mc_block(save, mc_slot)?;
    let base = match release_key {
        k if k == ps1_tag(b"CB2U") && entry.product_code.starts_with(b"BASCUS-94154") && entry.block[0x02] == 0x13 => 0x200usize,
        k if k == ps1_tag(b"CB2E") && entry.product_code.starts_with(b"BESCES-00967") && entry.block[0x02] == 0x11 => 0x100usize,
        _ => return None,
    };
    let payload = entry.block.get(base..base + CRASH2_PAYLOAD_LEN)?;
    if crash2_checksum(payload) != Some(u32le(payload, 0x24)) {
        return None;
    }
    Some(payload)
}

fn crash2_username(raw: &[u8]) -> Option<String> {
    let mut out = String::new();
    for &b in raw {
        if b == 0 {
            break;
        }
        let ch = if b == 0x5B { ' ' } else if (0x20..=0x7E).contains(&b) { b as char } else { return None };
        out.push(ch);
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn crash2_slot_slice(release_key: u32, save: &[u8], global_slot: usize) -> Option<&[u8]> {
    let payload = crash2_payload(release_key, save, global_slot / 4)?;
    let off = (global_slot % 4) * CRASH2_SLOT_LEN;
    let slot = &payload[off..off + CRASH2_SLOT_LEN];
    if u32le(slot, 0x04) != 0 {
        return None;
    }
    let lives = i32le(slot, 0x2C);
    let wumpa = i32le(slot, 0x30);
    if !(0..=100).contains(&lives) || !(0..=99).contains(&wumpa) {
        return None;
    }
    Some(slot)
}

/// Reads a PS1 128 KiB memory card image as Crash Bandicoot 2: Cortex Strikes Back for `release_key`.
pub(crate) fn read_crash2(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let mut valid = Vec::new();
    for mc_slot in 0..15 {
        let Some(payload) = crash2_payload(release_key, save, mc_slot) else { continue };
        for s in 0..4 {
            let g = mc_slot * 4 + s;
            let slot = &payload[s * CRASH2_SLOT_LEN..(s + 1) * CRASH2_SLOT_LEN];
            if u32le(slot, 0x04) == 0 && (0..=100).contains(&i32le(slot, 0x2C)) && (0..=99).contains(&i32le(slot, 0x30)) {
                valid.push((g, crash2_slot_print(slot, s)));
            }
        }
    }
    let memory = pick(&valid, 60, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some(slot) = crash2_slot_slice(release_key, save, chosen) else {
        return (None, None, memory);
    };

    let progress_bytes = &slot[0x3C..0x44];
    let crystal_bytes = &slot[0x44..0x4C];
    let gem_bytes = &slot[0x4C..0x54];
    let bosses = CRASH2_BOSSES.iter().filter(|&&(m, o)| progress_bytes[o] & m != 0).count() as u8;
    let crystals = CRASH2_COMMON[..25].iter().filter(|&&(m, o)| crystal_bytes[o] & m != 0).count() as u8;
    let box_gems = CRASH2_COMMON.iter().filter(|&&(m, o)| gem_bytes[o] & m != 0).count();
    let second_gems = CRASH2_SECOND_GEMS.iter().filter(|&&(m, o)| gem_bytes[o] & m != 0).count();
    let gems = (box_gems + second_gems) as u8;
    let lives = i32le(slot, 0x2C);

    let progress = Progress::Crash2 { crystals, gems, bosses };
    let mut stats = vec![("Bosses", format!("{bosses}/5")), ("Lives", lives.to_string())];
    if let Some(name) = crash2_username(&slot[0x0C..0x14]) {
        stats.push(("Name", name));
    }
    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", (chosen % 4) + 1));
    let card = ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            CardSection::ProgressBar { label: "Crystals", done: crystals as u16, of: 25, detail: None },
            CardSection::ProgressBar { label: "Gems", done: gems as u16, of: 42, detail: None },
            CardSection::Stats(stats),
        ],
    );
    (Some(progress), Some(card), memory)
}

// ---- Spyro the Dragon -------------------------------------------------------------------------------------------

const SPYRO_SLOT_LEN: usize = 0x600;
const SPYRO_CSUM_OFF: usize = 0x58C;

/// Spyro the Dragon per-slot 32-bit byte sum over the first `0x58C` bytes.
pub(crate) fn spyro1_checksum(slot: &[u8]) -> Option<u32> {
    if slot.len() < SPYRO_CSUM_OFF {
        return None;
    }
    Some(slot[..SPYRO_CSUM_OFF].iter().map(|&b| b as u32).sum())
}

struct SpyroSlot {
    dragons: u8,
    gems: u16,
    eggs: u8,
    homeworlds: u8,
    lives: u8,
}

fn spyro1_slot(release_key: u32, save: &[u8], global_slot: usize) -> Option<(&[u8], SpyroSlot)> {
    let entry = mc_block(save, global_slot / 3)?;
    let code_ok = match release_key {
        k if k == ps1_tag(b"SP1U") => entry.product_code.starts_with(b"BASCUS-94228SPYRO"),
        k if k == ps1_tag(b"SP1E") => entry.product_code.starts_with(b"BESCES-01438SPYRO"),
        _ => false,
    };
    if !code_ok {
        return None;
    }
    let off = 0x200 + (global_slot % 3) * SPYRO_SLOT_LEN;
    let slot = entry.block.get(off..off + SPYRO_SLOT_LEN)?;
    if spyro1_checksum(slot) != Some(u32le(slot, SPYRO_CSUM_OFF)) {
        return None;
    }
    // Empty slots are initialized with valid checksum 0x77, slot[4] == 0x52, and 0 visited levels.
    // Active saves always mark at least Artisans Home as visited (and may still have slot[4] == 0x52).
    let visited = slot[0x40..0x64].iter().filter(|&&b| b != 0).count();
    if visited == 0 {
        return None;
    }
    let lives = slot[0x0B];
    if lives > 99 {
        return None;
    }
    let mut dragons = 0u16;
    for &d in &slot[0x88..0xAC] {
        if d > 5 {
            return None;
        }
        dragons += d as u16;
    }
    if dragons > 80 {
        return None;
    }
    let mut gems = 0i32;
    for i in 0..36 {
        let g = i16le(slot, 0xAC + i * 2);
        if !(0..=2000).contains(&g) {
            return None;
        }
        gems += g as i32;
    }
    if !(0..=14_000).contains(&gems) {
        return None;
    }
    let mut eggs = 0u16;
    for &e in &slot[0xF4..0x106] {
        if e > 2 {
            return None;
        }
        eggs += e as u16;
    }
    if eggs > 12 {
        return None;
    }
    let homeworlds = slot[0x106..0x10C].iter().filter(|&&b| b != 0).count().clamp(1, 6) as u8;
    Some((
        slot,
        SpyroSlot {
            dragons: dragons as u8,
            gems: gems as u16,
            eggs: eggs as u8,
            homeworlds,
            lives,
        },
    ))
}

/// Reads a PS1 128 KiB memory card image as Spyro the Dragon for `release_key`.
pub(crate) fn read_spyro1(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..45)
        .filter_map(|g| spyro1_slot(release_key, save, g).map(|(sl, _)| (g, print(sl))))
        .collect();
    let memory = pick(&valid, 45, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some((_, s)) = spyro1_slot(release_key, save, chosen) else {
        return (None, None, memory);
    };

    let progress = Progress::Spyro {
        dragons: s.dragons,
        gems: s.gems,
        eggs: s.eggs,
    };
    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", (chosen % 3) + 1));
    let card = ProgressCard::new(
        slot_label,
        progress.parts(),
        None,
        vec![
            CardSection::ProgressBar { label: "Dragons", done: s.dragons as u16, of: 80, detail: None },
            CardSection::ProgressBar {
                label: "Gems",
                done: s.gems,
                of: 14_000,
                detail: Some(format!("{}/14,000", format_thousands(s.gems as u32))),
            },
            CardSection::Stats(vec![
                ("Eggs", format!("{}/12", s.eggs)),
                ("Homeworlds", format!("{}/6", s.homeworlds)),
                ("Lives", s.lives.to_string()),
            ]),
        ],
    );
    (Some(progress), Some(card), memory)
}

// ---- Metal Gear Solid -------------------------------------------------------------------------------------------

const MGS_BANK_SIZE: usize = 0xA40;
const MGS_BANKS: [usize; 3] = [0x100, 0xB40, 0x1580];
const MGS_LOCATIONS: [&str; 31] = [
    "Dock", "Heliport", "Tank Hangar", "Cell", "Medi room", "Armory", "Armory Sth",
    "Canyon", "Nuke Bldg 1", "Nuke Bldg. B1", "Cmnder room", "Nuke Bldg. B2", "Lab", "Cave",
    "U.Grnd Pssge", "Comm Twr A", "Roof/Comm Twr", "Comm Twr B", "Twr Wall A", "Walkway",
    "Snowfield", "Blast Furnace", "Cargo Elev.", "Warehouse", "Warehouse Nth", "U.Grnd Base 1",
    "U.Grnd Base 2", "U.Grnd Base 3", "Cmnd room", "Spply Rte.", "Esc Route",
];

fn is_mgs_game_code(release_key: u32, code: &[u8]) -> bool {
    let prefix: &[u8] = match release_key {
        k if k == ps1_tag(b"MGSU") => b"BASLUS-00594G",
        k if k == ps1_tag(b"MGSE") => b"BESLES-01370G",
        k if k == ps1_tag(b"MGSF") => b"BESLES-01506G",
        k if k == ps1_tag(b"MGSD") => b"BESLES-01507G",
        k if k == ps1_tag(b"MGSI") => b"BESLES-01508G",
        k if k == ps1_tag(b"MGSS") => b"BESLES-01734G",
        _ => return false,
    };
    code.starts_with(prefix)
}

fn mgs_entry(release_key: u32, save: &[u8], slot: usize) -> Option<(McBlock<'_>, &[u8])> {
    let entry = mc_block(save, slot)?;
    if !is_mgs_game_code(release_key, entry.product_code) {
        return None;
    }
    let b0 = &entry.block[MGS_BANKS[0]..MGS_BANKS[0] + MGS_BANK_SIZE];
    let b1 = &entry.block[MGS_BANKS[1]..MGS_BANKS[1] + MGS_BANK_SIZE];
    let b2 = &entry.block[MGS_BANKS[2]..MGS_BANKS[2] + MGS_BANK_SIZE];
    if b0 != b1 || b0 != b2 {
        return None;
    }
    if u32le(b0, 0x00) != MGS_BANK_SIZE as u32 || u32le(b0, 0x08) != 95 || u32le(b0, 0x0C) != 2048 {
        return None;
    }
    if u32le(b0, 0x04) != crc32fast::hash(&b0[0x08..MGS_BANK_SIZE]) {
        return None;
    }
    Some((entry, b0))
}

/// Reads a PS1 128 KiB memory card image as Metal Gear Solid for `release_key` (rejects VR / Photo blocks).
pub(crate) fn read_mgs(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| mgs_entry(release_key, save, i).map(|(_, bank)| (i, print(bank))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some((entry, bank)) = mgs_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };

    let difficulty = match u16le(bank, 0x42) {
        0 => "Easy",
        1 => "Normal",
        2 => "Hard",
        3 => "Extreme",
        _ => return (None, None, memory),
    };
    let freq = if is_pal_code(entry.product_code) { 50u32 } else { 60u32 };
    let seconds = u32le(bank, 0x10) / freq;
    let hours = seconds / 3600;
    let minutes = ((seconds / 60) % 60) as u8;
    if hours > 999 {
        return (None, None, memory);
    }
    let hours = hours as u16;

    let stealth = i16le(bank, 0x9E) == 1;
    let bandana = i16le(bank, 0xA0) == 1;
    let rations = i16le(bank, 0xA4);
    let max_rations = u16le(bank, 0xBA);
    let raw_card = i16le(bank, 0xAC);
    let card_level = if (1..=7).contains(&raw_card) { raw_card as u8 } else { 0 };
    let continues = i16le(bank, 0xEE);
    if continues < 0 {
        return (None, None, memory);
    }
    let saves = u16le(bank, 0xF0);
    if saves > 999 {
        return (None, None, memory);
    }

    let progress = Progress::Stealth {
        difficulty,
        card_level,
        saves,
        stealth,
        bandana,
        hours,
        minutes,
    };

    let mut sections = Vec::new();
    if card_level > 0 {
        sections.push(CardSection::ProgressBar {
            label: "Keycard",
            done: card_level as u16,
            of: 7,
            detail: Some(format!("Lv. {card_level}")),
        });
    }
    let mut stats = vec![("Difficulty", difficulty.to_string())];
    if let Some(&loc_byte) = entry.product_code.get(18) {
        if (0x41..=0x5F).contains(&loc_byte) {
            stats.push(("Place", MGS_LOCATIONS[(loc_byte - 0x41) as usize].to_string()));
        }
    }
    stats.push(("Saves", saves.to_string()));
    if continues > 0 {
        stats.push(("Continues", continues.to_string()));
    }
    if rations >= 0 && max_rations > 0 && max_rations <= 99 {
        stats.push(("Rations", format!("{rations}/{max_rations}")));
    }
    match (stealth, bandana) {
        (true, true) => stats.push(("Gear", "Stealth + Bandana".into())),
        (true, false) => stats.push(("Gear", "Stealth".into())),
        (false, true) => stats.push(("Gear", "Bandana".into())),
        (false, false) => {}
    }
    sections.push(CardSection::Stats(stats));

    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = ProgressCard::new(slot_label, progress.parts(), Some((hours, minutes)), sections);
    (Some(progress), Some(card), memory)
}

// ---- Resident Evil 2 --------------------------------------------------------------------------------------------

const RE2_TITLE_WEST: &[u8] = &[0x82, 0x71, 0x82, 0x64, 0x82, 0x51, 0x81, 0x40]; // "ＲＥ２　"
const RE2_AREAS: [&str; 21] = [
    "Waiting Room", "Hall", "Dark Room", "Storeroom L", "Storeroom R",
    "Control Room 1", "Control Room 2", "Water Pool", "Factory", "Pump Room",
    "Security Room", "Monitor Room", "Gun Shop", "Cabin", "Train",
    "Scenario 1st", "Scenario 2nd", "4th Survivor", "EX Battle 1", "EX Battle 2", "EX Battle 3",
];

fn is_re2_product_code(release_key: u32, code: &[u8]) -> bool {
    let prefixes: &[&[u8]] = match release_key {
        // USA Original writes BASLUS-00421; USA DualShock writes BASLUS-00421 for Story/4th Survivor
        // and BASLUS-00748 for EX Battle.
        k if k == ps1_tag(b"RE2U") => &[b"BASLUS-00421"],
        k if k == ps1_tag(b"RE2D") => &[b"BASLUS-00421", b"BASLUS-00748"],
        k if k == ps1_tag(b"RE2E") => &[b"BESLES-00972", b"BESLES-10972"],
        k if k == ps1_tag(b"RE2F") => &[b"BESLES-00973", b"BESLES-10973"],
        k if k == ps1_tag(b"RE2G") => &[b"BESLES-00974", b"BESLES-10974"],
        k if k == ps1_tag(b"RE2I") => &[b"BESLES-00975", b"BESLES-10975"],
        k if k == ps1_tag(b"RE2S") => &[b"BESLES-00976", b"BESLES-10976"],
        _ => return false,
    };
    prefixes.iter().any(|p| code.starts_with(p))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Re2Mode {
    Story,
    FourthSurvivor,
    ExBattle,
}

fn re2_mode(pl_id: u8, save_area: u8, status: u32, max_items: u8, pl_life: i16) -> Option<Re2Mode> {
    let ex_flag = (status & 0x0000_4000) != 0;
    let mode = if pl_id == 16 || ex_flag {
        Re2Mode::ExBattle
    } else if matches!(pl_id, 12 | 13) {
        Re2Mode::FourthSurvivor
    } else {
        Re2Mode::Story
    };
    let valid = match mode {
        Re2Mode::ExBattle => {
            pl_id == 16
                && ex_flag
                && (18..=20).contains(&save_area)
                && matches!(max_items, 0 | 8 | 10)
                && (0..=400).contains(&pl_life)
        }
        Re2Mode::FourthSurvivor => {
            matches!(pl_id, 12 | 13)
                && !ex_flag
                && save_area == 17
                && matches!(max_items, 8 | 10)
                && (1..=400).contains(&pl_life)
        }
        Re2Mode::Story => {
            pl_id <= 11
                && !ex_flag
                && save_area <= 16
                && matches!(max_items, 8 | 10)
                && (1..=200).contains(&pl_life)
        }
    };
    valid.then_some(mode)
}

fn re2_entry(release_key: u32, save: &[u8], slot: usize) -> Option<(McBlock<'_>, Re2Mode)> {
    let entry = mc_block(save, slot)?;
    if !is_re2_product_code(release_key, entry.product_code) {
        return None;
    }
    let block = entry.block;
    if !matches!(block[0x02], 0x11 | 0x13) || block[0x03] != 0x01 {
        return None;
    }
    if !block[0x04..0x44].starts_with(RE2_TITLE_WEST) {
        return None;
    }
    if !block[0x200..0x800].iter().any(|&b| b != 0) {
        return None;
    }
    let max_items = block[0x208];
    let pl_id = block[0x20A];
    let save_area = block[0x20B];
    let status = u32le(block, 0x214);
    let pl_life = i16le(block, 0x21A);
    let save_cnt = u16le(block, 0x220);
    if save_cnt > 999 || save_area as usize >= RE2_AREAS.len() {
        return None;
    }
    // Determine the mode once and validate character, area, HP and inventory capacity strictly for
    // that mode so zeroed or cross-mode payloads cannot pass validation, while real 0-HP / 0-slot
    // EX Battle unlocks and 0-save / 0-clock clear unlocks remain valid.
    let mode = re2_mode(pl_id, save_area, status, max_items, pl_life)?;
    let freq = if is_pal_code(entry.product_code) { 50u32 } else { 60u32 };
    let hours = (u32le(block, 0x200) / freq) / 3600;
    if hours > 199 {
        return None;
    }
    Some((entry, mode))
}

/// Reads a PS1 128 KiB memory card image as Resident Evil 2 (original and DualShock) for `release_key`.
pub(crate) fn read_re2(release_key: u32, save: &[u8], before: Option<&Memory>) -> (Option<Progress>, Option<ProgressCard>, Memory) {
    if !valid_mc_header(save) {
        return (None, None, Memory::default());
    }
    let valid: Vec<(usize, u32)> = (0..15)
        .filter_map(|i| re2_entry(release_key, save, i).map(|(e, _)| (i, print(&e.block[0x200..0x800]))))
        .collect();
    let memory = pick(&valid, 15, before);
    let Some(chosen) = memory.current else {
        return (None, None, memory);
    };
    let Some((entry, mode)) = re2_entry(release_key, save, chosen) else {
        return (None, None, memory);
    };
    let block = entry.block;
    let freq = if is_pal_code(entry.product_code) { 50u32 } else { 60u32 };
    let seconds = u32le(block, 0x200) / freq;
    let hours = (seconds / 3600) as u16;
    let minutes = ((seconds / 60) % 60) as u8;
    let pl_id = block[0x20A];
    let area = RE2_AREAS[block[0x20B] as usize];
    let status = u32le(block, 0x214);
    let scenario_b = (status & 0x4000_0000) != 0;
    let scenario = match mode {
        Re2Mode::ExBattle => "EX Battle",
        Re2Mode::FourthSurvivor => match pl_id {
            12 => "HUNK",
            13 => "Tofu",
            _ => return (None, None, memory),
        },
        Re2Mode::Story => match ((pl_id & 1) == 0, scenario_b) {
            (true, false) => "Leon A",
            (true, true) => "Leon B",
            (false, false) => "Claire A",
            (false, true) => "Claire B",
        },
    };
    let pl_life = i16le(block, 0x21A);
    let saves = u16le(block, 0x220);

    let progress = Progress::Survival {
        scenario,
        area,
        saves,
        hours,
        minutes,
    };

    let mut stats = vec![
        ("Scenario", scenario.to_string()),
        ("Place", area.to_string()),
        ("Saves", saves.to_string()),
    ];
    if pl_life > 0 {
        let health = if pl_life >= 101 {
            "Healthy"
        } else if pl_life >= 41 {
            "Caution"
        } else {
            "Danger"
        };
        stats.push(("Health", health.to_string()));
    }
    let clock = (hours > 0 || minutes > 0).then_some((hours, minutes));
    let slot_label = (valid.len() > 1).then(|| format!("Slot {}", chosen + 1));
    let card = ProgressCard::new(slot_label, progress.parts(), clock, vec![CardSection::Stats(stats)]);
    (Some(progress), Some(card), memory)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn blank_mc() -> Vec<u8> {
        let mut mc = vec![0u8; MC_SIZE];
        mc[0] = b'M';
        mc[1] = b'C';
        mc[0x7F] = mc[..0x7F].iter().fold(0u8, |a, &b| a ^ b);
        for slot in 0..15 {
            let dir = &mut mc[(slot + 1) * FRAME_SIZE..(slot + 2) * FRAME_SIZE];
            dir[0..4].copy_from_slice(&0x0000_00A0u32.to_le_bytes());
            dir[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes());
            dir[0x7F] = dir[..0x7F].iter().fold(0u8, |a, &b| a ^ b);
        }
        mc
    }

    pub(crate) fn write_mc_block(mc: &mut [u8], slot: usize, product_code: &[u8], icon_flag: u8, fill: impl FnOnce(&mut [u8])) {
        assert!(slot < 15);
        let dir = &mut mc[(slot + 1) * FRAME_SIZE..(slot + 2) * FRAME_SIZE];
        dir.fill(0);
        dir[0..4].copy_from_slice(&0x0000_0051u32.to_le_bytes());
        dir[4..8].copy_from_slice(&(BLOCK_SIZE as u32).to_le_bytes());
        dir[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes());
        dir[0x0A..0x0A + product_code.len()].copy_from_slice(product_code);
        dir[0x7F] = dir[..0x7F].iter().fold(0u8, |a, &b| a ^ b);

        let block = &mut mc[(slot + 1) * BLOCK_SIZE..(slot + 2) * BLOCK_SIZE];
        block.fill(0);
        block[0] = b'S';
        block[1] = b'C';
        block[2] = icon_flag;
        block[3] = 0x01;
        fill(block);
    }

    pub(crate) fn encode_ff7_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .bytes()
            .map(|b| {
                assert!((0x20..=0x7E).contains(&b), "unsupported FF7 ASCII byte {b}");
                b - 0x20
            })
            .collect();
        if out.len() < len {
            out.push(0xFF);
        }
        out.resize(len, 0xFF);
        out
    }

    pub(crate) fn encode_ff8_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .bytes()
            .map(|b| match b {
                b' ' => 0x20,
                b'0'..=b'9' => 0x21 + (b - b'0'),
                b'A'..=b'Z' => 0x45 + (b - b'A'),
                b'a'..=b'z' => 0x5F + (b - b'a'),
                _ => panic!("unsupported FF8 test byte {b}"),
            })
            .collect();
        out.resize(len, 0x00);
        out
    }

    pub(crate) fn encode_ff9_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .bytes()
            .map(|b| match b {
                b'0'..=b'9' => b - b'0',
                b' ' => 0x0F,
                b'A'..=b'Z' => 0x10 + (b - b'A'),
                b'?' => 0x2C,
                b'.' => 0x2F,
                b'a'..=b'z' => 0x30 + (b - b'a'),
                b'/' => 0x4C,
                _ => panic!("unsupported FF9 test byte {b}"),
            })
            .collect();
        out.resize(len, 0xFF);
        out
    }

    pub(crate) fn encode_fft_text(s: &str, len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = s
            .bytes()
            .map(|b| match b {
                b'0'..=b'9' => b - b'0',
                b'A'..=b'Z' => 0x0A + (b - b'A'),
                b'a'..=b'z' => 0x24 + (b - b'a'),
                b' ' => 0xFA,
                _ => panic!("unsupported FFT test byte {b}"),
            })
            .collect();
        if out.len() < len {
            out.push(0xFE);
        }
        out.resize(len, 0xFA);
        out
    }

    pub(crate) struct Ff7SlotSpec<'a> {
        pub slot: usize,
        pub product_code: &'a [u8],
        pub party: &'a [(u8, &'a str, u8, u16, u16)],
        pub gil: u32,
        pub seconds: u32,
        pub location: &'a str,
    }

    /// Builds a synthetic 128 KiB PS1 memory card image containing the given Final Fantasy VII slots.
    pub(crate) fn build_ff7_mc(specs: &[Ff7SlotSpec<'_>]) -> Vec<u8> {
        let mut mc = blank_mc();
        for spec in specs {
            write_mc_block(&mut mc, spec.slot, spec.product_code, 0x11, |block| {
                let ff7 = &mut block[FF7_DATA_OFFSET..FF7_DATA_OFFSET + FF7_DATA_LEN];
                ff7[0x0005..0x0008].fill(0xFF);
                ff7[0x04F8..0x04FB].fill(0xFF);
                if let Some(&(id, name, level, cur_hp, max_hp)) = spec.party.first() {
                    ff7[0x0004] = level;
                    ff7[0x0005] = id;
                    ff7[0x0008..0x0018].copy_from_slice(&encode_ff7_text(name, 16));
                    ff7[0x0018..0x001A].copy_from_slice(&cur_hp.to_le_bytes());
                    ff7[0x001A..0x001C].copy_from_slice(&max_hp.to_le_bytes());
                }
                for (idx, &(id, name, level, cur_hp, max_hp)) in spec.party.iter().take(3).enumerate() {
                    ff7[0x0005 + idx] = id;
                    ff7[0x04F8 + idx] = id;
                    if id < 9 {
                        let base = 0x0054 + id as usize * 0x84;
                        ff7[base] = id;
                        ff7[base + 0x01] = level;
                        ff7[base + 0x10..base + 0x1C].copy_from_slice(&encode_ff7_text(name, 12));
                        ff7[base + 0x2C..base + 0x2E].copy_from_slice(&cur_hp.to_le_bytes());
                        ff7[base + 0x2E..base + 0x30].copy_from_slice(&max_hp.to_le_bytes());
                    }
                }
                ff7[0x0020..0x0024].copy_from_slice(&spec.gil.to_le_bytes());
                ff7[0x0024..0x0028].copy_from_slice(&spec.seconds.to_le_bytes());
                ff7[0x0028..0x0048].copy_from_slice(&encode_ff7_text(spec.location, 32));
                ff7[0x0B7C..0x0B80].copy_from_slice(&spec.gil.to_le_bytes());
                ff7[0x0B80..0x0B84].copy_from_slice(&spec.seconds.to_le_bytes());
                let sum = ff7_checksum(&ff7[4..]);
                ff7[0..2].copy_from_slice(&sum.to_le_bytes());
                ff7[2..4].copy_from_slice(&0u16.to_le_bytes());
            });
        }
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Castlevania: Symphony of the Night save.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_sotn_mc(
        slot: usize,
        pal: bool,
        name: &str,
        level: i32,
        hp: (i32, i32),
        gold: i32,
        rooms: u16,
        time: (i32, i32, i32),
        character: i32,
        end_flags: u32,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        let (code, icon, info_base, save_size): (&[u8], u8, usize, i32) = if pal {
            (b"BESLES-00524DRAX00", 0x11, 0x100, 0x10CC)
        } else {
            (b"BASLUS-00067DRAX00", 0x13, 0x200, 0x11CC)
        };
        write_mc_block(&mut mc, slot, code, icon, |block| {
            block[0x04..0x04 + SOTN_TITLE_PREFIX.len()].copy_from_slice(SOTN_TITLE_PREFIX);
            let mut nm = [b' '; 12];
            for (i, b) in name.bytes().enumerate().take(8) {
                nm[i] = b;
            }
            nm[8..12].fill(0);
            block[info_base..info_base + 12].copy_from_slice(&nm);
            block[info_base + 0x0C..info_base + 0x10].copy_from_slice(&level.to_le_bytes());
            block[info_base + 0x10..info_base + 0x14].copy_from_slice(&gold.to_le_bytes());
            block[info_base + 0x14..info_base + 0x18].copy_from_slice(&time.0.to_le_bytes());
            block[info_base + 0x18..info_base + 0x1C].copy_from_slice(&time.1.to_le_bytes());
            block[info_base + 0x1C..info_base + 0x20].copy_from_slice(&time.2.to_le_bytes());
            block[info_base + 0x24..info_base + 0x28].copy_from_slice(&end_flags.to_le_bytes());
            block[info_base + 0x2A..info_base + 0x2C].copy_from_slice(&rooms.to_le_bytes());
            block[info_base + 0x30..info_base + 0x34].copy_from_slice(&character.to_le_bytes());
            block[info_base + 0x34..info_base + 0x38].copy_from_slice(&save_size.to_le_bytes());

            let status = info_base + 0x38;
            block[status + 0x22C..status + 0x238].copy_from_slice(&nm);
            block[status + 0x23C..status + 0x240].copy_from_slice(&hp.0.to_le_bytes());
            block[status + 0x240..status + 0x244].copy_from_slice(&hp.1.to_le_bytes());
            block[status + 0x284..status + 0x288].copy_from_slice(&level.to_le_bytes());
            block[status + 0x28C..status + 0x290].copy_from_slice(&gold.to_le_bytes());
            block[status + 0x2CC..status + 0x2D0].copy_from_slice(&time.0.to_le_bytes());
            block[status + 0x2D0..status + 0x2D4].copy_from_slice(&time.1.to_le_bytes());
            block[status + 0x2D4..status + 0x2D8].copy_from_slice(&time.2.to_le_bytes());
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Final Fantasy VIII save.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_ff8_mc(
        slot: usize,
        code: &[u8],
        disc_zero_based: u8,
        party: &[(u8, u32)],
        squall_name: &str,
        leader_hp: (u16, u16),
        gfs: usize,
        gil: u32,
        game_time: u32,
        save_count: u16,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        write_mc_block(&mut mc, slot, code, 0x11, |block| {
            block[0x182..0x184].copy_from_slice(&0x08FFu16.to_le_bytes());
            block[0x186..0x188].copy_from_slice(&leader_hp.0.to_le_bytes());
            block[0x188..0x18A].copy_from_slice(&leader_hp.1.to_le_bytes());
            block[0x18A..0x18C].copy_from_slice(&save_count.to_le_bytes());
            block[0x18C..0x190].copy_from_slice(&gil.to_le_bytes());
            block[0x190..0x194].copy_from_slice(&game_time.to_le_bytes());
            block[0x195..0x198].fill(0xFF);
            block[0x198..0x1A4].copy_from_slice(&encode_ff8_text(squall_name, 12));
            block[0x1C8] = disc_zero_based;

            for i in 0..gfs.min(16) {
                block[0x1D0 + i * 68 + 0x11] = 1;
            }
            block[0xC74..0xC77].fill(0xFF);
            let mut wrote_leader = false;
            for (idx, &(id, exp)) in party.iter().take(3).enumerate() {
                block[0x195 + idx] = id;
                block[0xC74 + idx] = id;
                if id < 8 {
                    let base = 0x610 + id as usize * 152;
                    if !wrote_leader {
                        block[0x194] = ((exp / 1000) + 1).min(100) as u8;
                        block[base..base + 2].copy_from_slice(&leader_hp.0.to_le_bytes());
                        wrote_leader = true;
                    }
                    block[base + 0x04..base + 0x08].copy_from_slice(&exp.to_le_bytes());
                    block[base + 0x94] = 1;
                }
            }
            block[0xC8C..0xC90].copy_from_slice(&gil.to_le_bytes());
            block[0xE50..0xE54].copy_from_slice(&game_time.to_le_bytes());

            let crc = ff8_crc16(&block[0x1D0..0x1520]);
            block[0x180..0x182].copy_from_slice(&crc.to_le_bytes());
            block[0x1520..0x1522].copy_from_slice(&crc.to_le_bytes());
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Final Fantasy IX save.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_ff9_mc(
        slot: usize,
        code: &[u8],
        disc_mask: u8,
        party: &[(u8, &str, u8, u16, u16)],
        location: &str,
        gil: u32,
        playtime_frames: u32,
        tm_wins: i16,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        write_mc_block(&mut mc, slot, code, 0x11, |block| {
            block[0x0100..0x0104].copy_from_slice(&[0x05, 0x00, 0x03, 0x00]);
            block[0x0104] = disc_mask;
            if let Some(&(_, name, lv, _, _)) = party.first() {
                block[0x0105] = lv;
                block[0x0106..0x0110].copy_from_slice(&encode_ff9_text(name, 10));
            }
            block[0x0110..0x012C].copy_from_slice(&encode_ff9_text(location, 28));
            block[0x012C..0x0130].copy_from_slice(&playtime_frames.to_le_bytes());

            block[0x0EE0..0x0EE4].fill(9);
            for (idx, &(id, name, lv, cur_hp, max_hp)) in party.iter().take(4).enumerate() {
                block[0x0EE0 + idx] = id;
                if id < 9 {
                    let base = 0x09D0 + id as usize * 0x90;
                    block[base..base + 10].copy_from_slice(&encode_ff9_text(name, 10));
                    block[base + 0x0B] = lv;
                    block[base + 0x10..base + 0x12].copy_from_slice(&cur_hp.to_le_bytes());
                    block[base + 0x18..base + 0x1A].copy_from_slice(&max_hp.to_le_bytes());
                }
            }
            block[0x0EE8..0x0EEC].copy_from_slice(&gil.to_le_bytes());
            block[0x1178..0x117A].copy_from_slice(&tm_wins.to_le_bytes());

            let crc = ff9_crc16(&block[0x0000..0x13FE]);
            block[0x13FE..0x1400].copy_from_slice(&crc.to_le_bytes());
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Final Fantasy Tactics save.
    pub(crate) fn build_fft_mc(
        slot: usize,
        suffix: u8,
        ramza_name: &str,
        ramza_lv: u8,
        units: &[(u8, &str, u8)],
        gil: u32,
        elapsed_seconds: i32,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        let mut code = *b"BASCUS-94221FFTA";
        code[15] = suffix;
        write_mc_block(&mut mc, slot, &code, 0x11, |block| {
            block[0x100] = slot as u8;
            block[0x101..0x111].copy_from_slice(&encode_fft_text(ramza_name, 16));
            block[0x111] = 0xFE;
            block[0x113] = ramza_lv;
            block[0x117] = 4;
            block[0x120..0x124].copy_from_slice(&elapsed_seconds.to_le_bytes());

            for u in 0..20usize {
                block[0x484 + u * 0xE0 + 0x01] = 0xFF;
            }
            for (idx, &(pid, name, lv)) in units.iter().take(20).enumerate() {
                let base = 0x484 + idx * 0xE0;
                block[base + 0x01] = pid;
                block[base + 0x16] = lv;
                block[base + 0xBE..base + 0xCE].copy_from_slice(&encode_fft_text(name, 16));
            }
            block[0x1934..0x1938].copy_from_slice(&gil.to_le_bytes());

            let mut pbits = [0u8; 8];
            for i in 3..60usize {
                let par = block[i * 128..(i + 1) * 128].iter().map(|b| b.count_ones()).sum::<u32>() & 1;
                if par != 0 {
                    pbits[i / 8] |= 1 << (7 - (i % 8));
                }
            }
            block[0x118..0x120].copy_from_slice(&pbits);
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Crash Bandicoot 2 block (4 slots).
    pub(crate) fn build_crash2_mc(
        mc_slot: usize,
        pal: bool,
        slots: &[(usize, &str, i32, i32, usize, usize, usize)],
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        let (code, icon, base): (&[u8], u8, usize) = if pal {
            (b"BESCES-0096700034601", 0x11, 0x100)
        } else {
            (b"BASCUS-9415400047975", 0x13, 0x200)
        };
        write_mc_block(&mut mc, mc_slot, code, icon, |block| {
            let pay = &mut block[base..base + CRASH2_PAYLOAD_LEN];
            for s in 0..4 {
                pay[s * CRASH2_SLOT_LEN + 4..s * CRASH2_SLOT_LEN + 8].copy_from_slice(&1u32.to_le_bytes());
            }
            for &(si, name, lives, wumpa, crystals, gems, bosses) in slots {
                let s = &mut pay[si * CRASH2_SLOT_LEN..(si + 1) * CRASH2_SLOT_LEN];
                s[4..8].copy_from_slice(&0u32.to_le_bytes());
                for (i, b) in name.bytes().enumerate().take(7) {
                    s[0x0C + i] = if b == b' ' { 0x5B } else { b };
                }
                s[0x2C..0x30].copy_from_slice(&lives.to_le_bytes());
                s[0x30..0x34].copy_from_slice(&wumpa.to_le_bytes());
                for &(m, o) in CRASH2_BOSSES.iter().take(bosses) {
                    s[0x3C + o] |= m;
                }
                for &(m, o) in CRASH2_COMMON.iter().take(crystals.min(25)) {
                    s[0x44 + o] |= m;
                }
                let box_g = gems.min(27);
                let sec_g = gems.saturating_sub(27).min(15);
                for &(m, o) in CRASH2_COMMON.iter().take(box_g) {
                    s[0x4C + o] |= m;
                }
                for &(m, o) in CRASH2_SECOND_GEMS.iter().take(sec_g) {
                    s[0x4C + o] |= m;
                }
            }
            let csum = crash2_checksum(pay).expect("Crash 2 payload");
            pay[0x24..0x28].copy_from_slice(&csum.to_le_bytes());
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Spyro the Dragon block (3 slots).
    pub(crate) fn build_spyro1_mc(
        mc_slot: usize,
        pal: bool,
        slots: &[Option<(u8, u8, u16, u8, u8, u8)>],
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        let (code, icon): (&[u8], u8) = if pal {
            (b"BESCES-01438SPYRO", 0x11)
        } else {
            (b"BASCUS-94228SPYRO", 0x13)
        };
        write_mc_block(&mut mc, mc_slot, code, icon, |block| {
            for si in 0..3 {
                let s = &mut block[0x200 + si * SPYRO_SLOT_LEN..0x200 + (si + 1) * SPYRO_SLOT_LEN];
                if let Some(Some((opt_byte, dragons, gems, eggs, homeworlds, lives))) = slots.get(si) {
                    s[0x00] = 10;
                    s[0x04] = *opt_byte;
                    s[0x0B] = *lives;
                    s[0x40] = 1; // Artisans Home visited
                    let mut rem_d = *dragons;
                    for i in 0..36 {
                        let take = rem_d.min(5);
                        s[0x88 + i] = take;
                        rem_d -= take;
                    }
                    let mut rem_g = *gems as i32;
                    for i in 0..36 {
                        let take = rem_g.min(500) as i16;
                        s[0xAC + i * 2..0xAC + i * 2 + 2].copy_from_slice(&take.to_le_bytes());
                        rem_g -= take as i32;
                    }
                    let mut rem_e = *eggs;
                    for i in 0..18 {
                        let take = rem_e.min(2);
                        s[0xF4 + i] = take;
                        rem_e -= take;
                    }
                    for i in 0..(*homeworlds as usize).min(6) {
                        s[0x106 + i] = 1;
                    }
                } else {
                    // Authentic empty Spyro default slot (checksum == 0x77, slot[4] == 0x52, 0 visited).
                    s[0x00] = 10;
                    s[0x04] = 0x52;
                    s[0x0B] = 4;
                    s[0x106] = 1;
                    s[0x107] = 0x10;
                }
                let csum = spyro1_checksum(s).expect("Spyro slot");
                s[SPYRO_CSUM_OFF..SPYRO_CSUM_OFF + 4].copy_from_slice(&csum.to_le_bytes());
            }
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Metal Gear Solid save.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_mgs_mc(
        slot: usize,
        code: &[u8],
        difficulty: u16,
        card_level: i16,
        saves: u16,
        continues: i16,
        rations: (i16, u16),
        stealth: bool,
        bandana: bool,
        ticks: u32,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        write_mc_block(&mut mc, slot, code, 0x11, |block| {
            let mut bank = vec![0u8; MGS_BANK_SIZE];
            bank[0x00..0x04].copy_from_slice(&(MGS_BANK_SIZE as u32).to_le_bytes());
            bank[0x08..0x0C].copy_from_slice(&95u32.to_le_bytes());
            bank[0x0C..0x10].copy_from_slice(&2048u32.to_le_bytes());
            bank[0x10..0x14].copy_from_slice(&ticks.to_le_bytes());
            bank[0x42..0x44].copy_from_slice(&difficulty.to_le_bytes());
            bank[0x9E..0xA0].copy_from_slice(&(if stealth { 1i16 } else { -1i16 }).to_le_bytes());
            bank[0xA0..0xA2].copy_from_slice(&(if bandana { 1i16 } else { -1i16 }).to_le_bytes());
            bank[0xA4..0xA6].copy_from_slice(&rations.0.to_le_bytes());
            bank[0xAC..0xAE].copy_from_slice(&card_level.to_le_bytes());
            bank[0xBA..0xBC].copy_from_slice(&rations.1.to_le_bytes());
            bank[0xEE..0xF0].copy_from_slice(&continues.to_le_bytes());
            bank[0xF0..0xF2].copy_from_slice(&saves.to_le_bytes());
            let crc = crc32fast::hash(&bank[0x08..MGS_BANK_SIZE]);
            bank[0x04..0x08].copy_from_slice(&crc.to_le_bytes());
            for &bo in &MGS_BANKS {
                block[bo..bo + MGS_BANK_SIZE].copy_from_slice(&bank);
            }
        });
        mc
    }

    /// Builds a synthetic 128 KiB PS1 memory card containing one Resident Evil 2 save.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_re2_mc(
        slot: usize,
        code: &[u8],
        dualshock: bool,
        pl_id: u8,
        save_area: u8,
        status: u32,
        pl_life: i16,
        saves: u16,
        frames: u32,
    ) -> Vec<u8> {
        let mut mc = blank_mc();
        let icon = if dualshock { 0x11 } else { 0x13 };
        write_mc_block(&mut mc, slot, code, icon, |block| {
            block[0x04..0x04 + RE2_TITLE_WEST.len()].copy_from_slice(RE2_TITLE_WEST);
            block[0x200..0x204].copy_from_slice(&frames.to_le_bytes());
            block[0x208] = if pl_id == 16 { 0 } else { 8 };
            block[0x20A] = pl_id;
            block[0x20B] = save_area;
            block[0x214..0x218].copy_from_slice(&status.to_le_bytes());
            block[0x21A..0x21C].copy_from_slice(&pl_life.to_le_bytes());
            block[0x220..0x222].copy_from_slice(&saves.to_le_bytes());
        });
        mc
    }
}
