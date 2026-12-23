//! Structured save-progress cards for Living Box Backs (`case_knows`, `case_knows_card_paint`).
//!
//! Every `ProgressCard` is built strictly from bytes that already passed the game's own checksum and
//! header guards in `case_knows` or `case_knows_ps1`. Optional secondary fields (party members, HP,
//! money, equipment, switches) each carry their own domain bounds so an unexpected value omits only
//! that sub-field instead of displaying garbled text.

use crate::case_knows::{Meter, Progress};

/// Immutable progress card shown on the back of a game box (2D flip and 3D spin).
///
/// The `fingerprint` is a deterministic 64-bit FNV-1a hash over all fields and is carried into
/// `BackKey` (`game_box`) and `MadeKey` (`app_box_spin`) so static backs and spinning 3D boxes do
/// zero disk I/O and zero layout work per frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressCard {
    /// Stable FNV-1a fingerprint over all fields (never 0).
    pub fingerprint: u64,
    /// Optional multi-slot indicator (e.g. "File 2", "Slot 1"), translated at paint time.
    pub slot_label: Option<String>,
    /// English translatable parts for the headline (same vocabulary as `Progress::parts`).
    pub header_parts: Vec<String>,
    /// Optional in-game clock `(hours, minutes)`.
    pub clock: Option<(u16, u8)>,
    /// Structured sections (capped to 3 so the card stays compact above box screenshots).
    pub sections: Vec<CardSection>,
}

/// One compact visual block inside a [`ProgressCard`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardSection {
    /// Up to 6 party members (Pokemon Gen 1 to 5, Chrono Trigger, EarthBound, FF6, FF7).
    Party(Vec<PartyMember>),
    /// Heart container row (Zelda ALttP, LA DX, OoT, MM).
    Hearts {
        /// Current health in quarter-hearts (`None` if only max containers are shown).
        current_quarters: Option<u8>,
        /// Maximum heart containers earned (`3..=20`).
        max_hearts: u8,
        /// Game maximum for visual proportion (`14` or `20`).
        cap_hearts: u8,
    },
    /// Collection or switch matrix (badges, pendants/crystals, medallions, instruments, switches, beams).
    Checklist {
        /// Optional English section label, translated at paint time.
        title: Option<&'static str>,
        items: Vec<CheckItem>,
        style: CheckStyle,
    },
    /// Progress bar with numeric share (SMW exits, SM64 stars, Metroid item share).
    ProgressBar {
        /// English label, translated at paint time.
        label: &'static str,
        done: u16,
        of: u16,
        detail: Option<String>,
    },
    /// Compact key/value stat pills (Pokedex, Rupees, Gil, Tanks, Location).
    Stats(Vec<(&'static str, String)>),
}

/// One character or creature in a [`CardSection::Party`] block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyMember {
    pub name: String,
    pub level: u8,
    /// Optional `(current_hp, max_hp)` for RPGs.
    pub hp: Option<(u16, u16)>,
    pub is_egg: bool,
    /// Optional index into `case_knows_art::Art::team` when ROM sprites are loaded.
    pub icon_index: Option<usize>,
}

/// One pip, badge or switch inside a [`CardSection::Checklist`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckItem {
    /// Short code or initial ("Y", "G", "B", "R", "1"..="8").
    pub code: &'static str,
    pub got: bool,
    /// Optional accent RGB colour (`0xRRGGBB`).
    pub color: Option<u32>,
}

/// Visual rendering hint for a [`CardSection::Checklist`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStyle {
    Badges,
    Switches,
    Medallions,
    Marks,
}

impl ProgressCard {
    /// Builds a finalized card with up to 3 sections and a deterministic non-zero fingerprint.
    pub fn new(
        slot_label: Option<String>,
        header_parts: Vec<String>,
        clock: Option<(u16, u8)>,
        mut sections: Vec<CardSection>,
    ) -> ProgressCard {
        sections.truncate(3);
        let mut card = ProgressCard {
            fingerprint: 1,
            slot_label,
            header_parts,
            clock,
            sections,
        };
        card.fingerprint = card.compute_fingerprint();
        card
    }

    /// Generic compact card derived from any `Progress` (used by games without a custom rich extractor).
    pub fn from_progress(progress: &Progress) -> ProgressCard {
        let clock = match *progress {
            Progress::Pokemon { hours, minutes, .. }
            | Progress::Items { hours, minutes, .. }
            | Progress::StarSpirits { hours, minutes, .. }
            | Progress::Hero { hours, minutes, .. }
            | Progress::Chapter { hours, minutes, .. }
            | Progress::Jiggies { hours, minutes, .. }
            | Progress::Castle { hours, minutes, .. }
            | Progress::DiscRpg { hours, minutes, .. }
            | Progress::Squad { hours, minutes, .. }
            | Progress::Stealth { hours, minutes, .. } => Some((hours, minutes)),
            Progress::Survival { hours, minutes, .. } if hours > 0 || minutes > 0 => Some((hours, minutes)),
            Progress::Complete { clock, .. } => clock,
            _ => None,
        };
        let mut sections = Vec::new();
        match progress.meter() {
            Some(Meter::Share { done, of }) if of > 0 => {
                sections.push(CardSection::ProgressBar {
                    label: "Progress",
                    done,
                    of,
                    detail: None,
                });
            }
            Some(Meter::Marks { done, of }) if of > 0 => {
                let items = (0..of)
                    .map(|i| CheckItem {
                        code: "",
                        got: i < done,
                        color: None,
                    })
                    .collect();
                sections.push(CardSection::Checklist {
                    title: None,
                    items,
                    style: CheckStyle::Marks,
                });
            }
            _ => {}
        }
        ProgressCard::new(None, progress.parts(), clock, sections)
    }

    /// Headline localized in the current interface language, joined with " · ".
    pub fn header_line(&self) -> String {
        self.header_parts
            .iter()
            .map(|p| crate::i18n::tr(p))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn compute_fingerprint(&self) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0100_0000_01b3;
        fn feed(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(PRIME);
            }
        }
        fn feed_str(h: &mut u64, s: &str) {
            feed(h, &(s.len() as u32).to_le_bytes());
            feed(h, s.as_bytes());
        }
        let mut h = OFFSET;
        if let Some(slot) = &self.slot_label {
            feed(&mut h, &[1]);
            feed_str(&mut h, slot);
        } else {
            feed(&mut h, &[0]);
        }
        feed(&mut h, &(self.header_parts.len() as u32).to_le_bytes());
        for p in &self.header_parts {
            feed_str(&mut h, p);
        }
        match self.clock {
            Some((hrs, mins)) => {
                feed(&mut h, &[1]);
                feed(&mut h, &hrs.to_le_bytes());
                feed(&mut h, &[mins]);
            }
            None => feed(&mut h, &[0]),
        }
        feed(&mut h, &(self.sections.len() as u32).to_le_bytes());
        for sec in &self.sections {
            match sec {
                CardSection::Party(members) => {
                    feed(&mut h, &[1]);
                    feed(&mut h, &(members.len() as u32).to_le_bytes());
                    for m in members {
                        feed_str(&mut h, &m.name);
                        feed(&mut h, &[m.level, m.is_egg as u8]);
                        match m.hp {
                            Some((c, mx)) => {
                                feed(&mut h, &[1]);
                                feed(&mut h, &c.to_le_bytes());
                                feed(&mut h, &mx.to_le_bytes());
                            }
                            None => feed(&mut h, &[0]),
                        }
                        match m.icon_index {
                            Some(idx) => {
                                feed(&mut h, &[1]);
                                feed(&mut h, &(idx as u32).to_le_bytes());
                            }
                            None => feed(&mut h, &[0]),
                        }
                    }
                }
                CardSection::Hearts { current_quarters, max_hearts, cap_hearts } => {
                    feed(&mut h, &[2, current_quarters.unwrap_or(255), *max_hearts, *cap_hearts]);
                }
                CardSection::Checklist { title, items, style } => {
                    feed(&mut h, &[3, *style as u8]);
                    match title {
                        Some(t) => {
                            feed(&mut h, &[1]);
                            feed_str(&mut h, t);
                        }
                        None => feed(&mut h, &[0]),
                    }
                    feed(&mut h, &(items.len() as u32).to_le_bytes());
                    for it in items {
                        feed_str(&mut h, it.code);
                        feed(&mut h, &[it.got as u8]);
                        match it.color {
                            Some(c) => {
                                feed(&mut h, &[1]);
                                feed(&mut h, &c.to_le_bytes());
                            }
                            None => feed(&mut h, &[0]),
                        }
                    }
                }
                CardSection::ProgressBar { label, done, of, detail } => {
                    feed(&mut h, &[4]);
                    feed_str(&mut h, label);
                    feed(&mut h, &done.to_le_bytes());
                    feed(&mut h, &of.to_le_bytes());
                    match detail {
                        Some(d) => {
                            feed(&mut h, &[1]);
                            feed_str(&mut h, d);
                        }
                        None => feed(&mut h, &[0]),
                    }
                }
                CardSection::Stats(pairs) => {
                    feed(&mut h, &[5]);
                    feed(&mut h, &(pairs.len() as u32).to_le_bytes());
                    for (k, v) in pairs {
                        feed_str(&mut h, k);
                        feed_str(&mut h, v);
                    }
                }
            }
        }
        h.max(1)
    }
}

/// Formats an integer with ASCII commas for compact stat pills (`14250` -> `"14,250"`).
pub fn format_thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Helper to decode a 3-byte big-endian BCD money value (Pokemon Gen 1). Returns `None` on any invalid nibble.
pub(crate) fn bcd3_be(b: &[u8]) -> Option<u32> {
    if b.len() < 3 {
        return None;
    }
    let mut out = 0u32;
    for &byte in &b[..3] {
        let hi = (byte >> 4) as u32;
        let lo = (byte & 0x0F) as u32;
        if hi > 9 || lo > 9 {
            return None;
        }
        out = out * 100 + hi * 10 + lo;
    }
    Some(out)
}

/// Counts set bits across the first `max_bits` bits of `bytes`.
pub(crate) fn count_bits(bytes: &[u8], max_bits: usize) -> u16 {
    let mut total = 0u16;
    let full = max_bits / 8;
    let rem = max_bits % 8;
    for &b in bytes.iter().take(full) {
        total += b.count_ones() as u16;
    }
    if rem > 0 {
        if let Some(&b) = bytes.get(full) {
            let mask = (1u8 << rem) - 1;
            total += (b & mask).count_ones() as u16;
        }
    }
    total
}

/// Builds a Pokemon `ProgressCard` shared by Gen 1, Gen 2, Gen 3, Gen 4 and Gen 5.
pub(crate) fn pokemon_card(
    progress: &Progress,
    members: Vec<PartyMember>,
    badge_bits: u16,
    badge_count: u8,
    pokedex: Option<(u16, u16)>,
    money: Option<u32>,
) -> ProgressCard {
    const BADGE_COLORS: [u32; 8] = [
        0xC8B08A, 0x5BA4E6, 0xF0C848, 0x6CC86C, 0xD874B8, 0xE8B44C, 0xE8604C, 0x7EC894,
    ];
    let clock = match *progress {
        Progress::Pokemon { hours, minutes, .. } => Some((hours, minutes)),
        _ => None,
    };
    let mut sections = Vec::new();
    if !members.is_empty() {
        sections.push(CardSection::Party(members));
    }
    if badge_count > 0 {
        let items = (0..badge_count)
            .map(|i| CheckItem {
                code: "",
                got: (badge_bits >> i) & 1 != 0,
                color: Some(BADGE_COLORS[(i % 8) as usize]),
            })
            .collect();
        sections.push(CardSection::Checklist {
            title: None,
            items,
            style: CheckStyle::Badges,
        });
    }
    let mut stats = Vec::new();
    if let Some((owned, total)) = pokedex.filter(|&(o, t)| o > 0 && o <= t) {
        stats.push(("Pokédex", format!("{owned}/{total}")));
    }
    if let Some(m) = money.filter(|&m| m > 0 && m <= 999_999) {
        stats.push(("Money", format_thousands(m)));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(None, progress.parts(), clock, sections)
}

/// Builds A Link to the Past's `ProgressCard` from a checksum-verified 0x500 slot.
pub(crate) fn link_to_the_past_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
) -> ProgressCard {
    let max_health = f[0x36C];
    let cur_health = f[0x36D];
    let max_hearts = max_health / 8;
    let current_quarters = (cur_health <= max_health).then_some(cur_health / 2);
    let dark_world = f[0x3C5] >= 3;
    let mut sections = vec![CardSection::Hearts {
        current_quarters,
        max_hearts,
        cap_hearts: 20,
    }];
    if dark_world {
        let bits = f[0x37A] & 0x7F;
        let items = (0..7u8)
            .map(|i| CheckItem {
                code: ["1", "2", "3", "4", "5", "6", "7"][i as usize],
                got: (bits >> i) & 1 != 0,
                color: Some(0x74B8F0),
            })
            .collect();
        sections.push(CardSection::Checklist {
            title: None,
            items,
            style: CheckStyle::Medallions,
        });
    } else {
        let bits = f[0x374] & 0x07;
        // Bit 2: Courage (green), Bit 1: Power (blue), Bit 0: Wisdom (red).
        let items = [
            CheckItem { code: "C", got: bits & 0x04 != 0, color: Some(0x52C468) },
            CheckItem { code: "P", got: bits & 0x02 != 0, color: Some(0x5B9CF0) },
            CheckItem { code: "W", got: bits & 0x01 != 0, color: Some(0xE85858) },
        ]
        .to_vec();
        sections.push(CardSection::Checklist {
            title: None,
            items,
            style: CheckStyle::Medallions,
        });
    }
    let mut stats = Vec::new();
    let rupees = u16::from_le_bytes([f[0x360], f[0x361]]);
    if rupees <= 999 {
        stats.push(("Rupees", rupees.to_string()));
    }
    let sword = f[0x359];
    if (1..=4).contains(&sword) {
        let n = sword;
        stats.push(("Sword", format!("Lv. {n}")));
    }
    let mail = f[0x35B];
    if mail <= 2 && mail > 0 {
        stats.push(("Armor", if mail == 1 { "Blue".into() } else { "Red".into() }));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Link's Awakening DX's `ProgressCard` from a verified 0x3AD slot.
pub(crate) fn links_awakening_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
) -> ProgressCard {
    let at = |ram: usize| f[5 + ram - 0xD800];
    let max_hearts = at(0xDB5B);
    let cur_health = at(0xDB5A);
    let current_quarters = (cur_health <= max_hearts.saturating_mul(8)).then_some(cur_health / 2);
    let mut sections = vec![CardSection::Hearts {
        current_quarters,
        max_hearts,
        cap_hearts: 14,
    }];
    const CODES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
    let items = (0..8usize)
        .map(|i| CheckItem {
            code: CODES[i],
            got: at(0xDB65 + i) & 0x02 != 0,
            color: Some(0xE8C050),
        })
        .collect();
    sections.push(CardSection::Checklist {
        title: None,
        items,
        style: CheckStyle::Medallions,
    });
    let mut stats = Vec::new();
    let (h, lo) = (at(0xDB5D), at(0xDB5E));
    if h <= 9 && (lo >> 4) <= 9 && (lo & 0x0F) <= 9 {
        let rupees = h as u16 * 100 + (lo >> 4) as u16 * 10 + (lo & 0x0F) as u16;
        stats.push(("Rupees", rupees.to_string()));
    }
    let pieces = at(0xDB5C);
    if pieces <= 3 {
        stats.push(("Heart pieces", format!("{pieces}/4")));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Ocarina of Time's `ProgressCard` from a verified 0x1354 slot.
pub(crate) fn ocarina_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
) -> ProgressCard {
    let max_health = i16::from_be_bytes([f[0x2E], f[0x2F]]);
    let cur_health = i16::from_be_bytes([f[0x30], f[0x31]]);
    let max_hearts = (max_health / 16) as u8;
    let current_quarters = (0..=max_health).contains(&cur_health).then_some((cur_health / 4) as u8);
    let quest = u32::from_be_bytes([f[0xA4], f[0xA5], f[0xA6], f[0xA7]]);
    let mut sections = vec![CardSection::Hearts {
        current_quarters,
        max_hearts,
        cap_hearts: 20,
    }];
    let items = vec![
        // 3 Spiritual Stones
        CheckItem { code: "E", got: (quest >> 18) & 1 != 0, color: Some(0x4CC868) },
        CheckItem { code: "R", got: (quest >> 19) & 1 != 0, color: Some(0xE85858) },
        CheckItem { code: "S", got: (quest >> 20) & 1 != 0, color: Some(0x5298F0) },
        // 6 Medallions: Forest, Fire, Water, Spirit, Shadow, Light
        CheckItem { code: "F", got: quest & 1 != 0, color: Some(0x4CC868) },
        CheckItem { code: "Fi", got: (quest >> 1) & 1 != 0, color: Some(0xE85858) },
        CheckItem { code: "W", got: (quest >> 2) & 1 != 0, color: Some(0x5298F0) },
        CheckItem { code: "Sp", got: (quest >> 3) & 1 != 0, color: Some(0xF0A040) },
        CheckItem { code: "Sh", got: (quest >> 4) & 1 != 0, color: Some(0xA86CE8) },
        CheckItem { code: "L", got: (quest >> 5) & 1 != 0, color: Some(0xF0DC60) },
    ];
    sections.push(CardSection::Checklist {
        title: None,
        items,
        style: CheckStyle::Medallions,
    });
    let mut stats = Vec::new();
    let skulls = i16::from_be_bytes([f[0xD0], f[0xD1]]);
    if (0..=100).contains(&skulls) {
        stats.push(("Skulltulas", format!("{skulls}/100")));
    }
    let rupees = i16::from_be_bytes([f[0x34], f[0x35]]);
    if (0..=500).contains(&rupees) {
        stats.push(("Rupees", rupees.to_string()));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Majora's Mask's `ProgressCard` from a verified flash slot.
pub(crate) fn majoras_mask_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
) -> ProgressCard {
    let max_health = i16::from_be_bytes([f[0x34], f[0x35]]);
    let cur_health = i16::from_be_bytes([f[0x36], f[0x37]]);
    let max_hearts = (max_health / 16) as u8;
    let current_quarters = (0..=max_health).contains(&cur_health).then_some((cur_health / 4) as u8);
    let remains_bits = f[0xBF] & 0x0F;
    let mut sections = vec![CardSection::Hearts {
        current_quarters,
        max_hearts,
        cap_hearts: 20,
    }];
    let items = vec![
        CheckItem { code: "O", got: remains_bits & 1 != 0, color: Some(0x52C468) },
        CheckItem { code: "Go", got: (remains_bits >> 1) & 1 != 0, color: Some(0xE86850) },
        CheckItem { code: "Gy", got: (remains_bits >> 2) & 1 != 0, color: Some(0x5298F0) },
        CheckItem { code: "T", got: (remains_bits >> 3) & 1 != 0, color: Some(0xE8C050) },
    ];
    sections.push(CardSection::Checklist {
        title: None,
        items,
        style: CheckStyle::Medallions,
    });
    let mut stats = Vec::new();
    if let Some(slots) = f.get(0x88..0xA0) {
        let valid_slots = slots.iter().all(|&b| b == 0xFF || (0x32..=0x49).contains(&b));
        if valid_slots {
            let masks = slots.iter().filter(|&&b| b != 0xFF).count();
            stats.push(("Masks", format!("{masks}/24")));
        }
    }
    if f.len() == 0x3CA0 {
        stats.push(("Save", "Owl".into()));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Super Mario World's `ProgressCard` from a verified 0x8F slot.
pub(crate) fn mario_world_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
) -> ProgressCard {
    let exits = f[0x8C];
    let mut sections = vec![CardSection::ProgressBar {
        label: "Exits",
        done: exits as u16,
        of: 96,
        detail: None,
    }];
    // Switch Palace flags at 0x88..0x8C: Green, Yellow, Blue, Red (each 0 or 1).
    let sw = &f[0x88..0x8C];
    if sw.iter().all(|&b| b <= 1) {
        let items = vec![
            CheckItem { code: "Y", got: sw[1] == 1, color: Some(0xF0D048) },
            CheckItem { code: "G", got: sw[0] == 1, color: Some(0x52C468) },
            CheckItem { code: "R", got: sw[3] == 1, color: Some(0xE85858) },
            CheckItem { code: "B", got: sw[2] == 1, color: Some(0x5298F0) },
        ];
        sections.push(CardSection::Checklist {
            title: Some("Switches"),
            items,
            style: CheckStyle::Switches,
        });
    }
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Super Mario 64's `ProgressCard` from a verified 56-byte EEPROM slot.
pub(crate) fn mario_64_card(
    progress: &Progress,
    slot_label: Option<String>,
    f: &[u8],
    stars: u8,
) -> ProgressCard {
    let flags = u32::from_be_bytes([f[8], f[9], f[10], f[11]]);
    let mut sections = vec![CardSection::ProgressBar {
        label: "Stars",
        done: stars as u16,
        of: 120,
        detail: None,
    }];
    // Bits 1..3: Wing, Metal, Vanish cap switches; Bits 4/6 & 5/7: Basement & Upstairs keys/doors.
    let items = vec![
        CheckItem { code: "W", got: flags & (1 << 1) != 0, color: Some(0xE85858) },
        CheckItem { code: "M", got: flags & (1 << 2) != 0, color: Some(0xA8B8C8) },
        CheckItem { code: "V", got: flags & (1 << 3) != 0, color: Some(0x58B8F0) },
        CheckItem { code: "K1", got: flags & ((1 << 4) | (1 << 6)) != 0, color: Some(0xF0C848) },
        CheckItem { code: "K2", got: flags & ((1 << 5) | (1 << 7)) != 0, color: Some(0xF0C848) },
    ];
    sections.push(CardSection::Checklist {
        title: Some("Caps"),
        items,
        style: CheckStyle::Switches,
    });
    let courses_cleared = f[12..27].iter().filter(|&&c| (c & 0x7F).count_ones() == 7).count();
    let secret_stars = ((flags >> 24) & 0x7F).count_ones()
        + f[27..37].iter().map(|c| (c & 0x7F).count_ones()).sum::<u32>();
    let mut stats = Vec::new();
    stats.push(("Courses", format!("{courses_cleared}/15")));
    if secret_stars <= 15 {
        stats.push(("Secret", format!("{secret_stars}/15")));
    }
    sections.push(CardSection::Stats(stats));
    ProgressCard::new(slot_label, progress.parts(), None, sections)
}

/// Builds Super Metroid's `ProgressCard` from verified `$7E:09A2` fields.
#[allow(clippy::too_many_arguments)]
pub(crate) fn super_metroid_card(
    progress: &Progress,
    slot_label: Option<String>,
    percent: u8,
    hours: u16,
    minutes: u8,
    energy: u16,
    missiles: u16,
    supers: u16,
    bombs: u16,
    items_bits: u16,
    beams_bits: u16,
) -> ProgressCard {
    let sections = vec![
        CardSection::ProgressBar {
            label: "Items",
            done: percent as u16,
            of: 100,
            detail: None,
        },
        CardSection::Checklist {
            title: Some("Gear"),
            items: vec![
                CheckItem { code: "Ch", got: beams_bits & 0x1000 != 0, color: Some(0xF0D058) },
                CheckItem { code: "Ic", got: beams_bits & 0x0002 != 0, color: Some(0x70C8F8) },
                CheckItem { code: "Wa", got: beams_bits & 0x0001 != 0, color: Some(0xB878F0) },
                CheckItem { code: "Sp", got: beams_bits & 0x0004 != 0, color: Some(0xF0A048) },
                CheckItem { code: "Pl", got: beams_bits & 0x0008 != 0, color: Some(0x58D078) },
                CheckItem { code: "Va", got: items_bits & 0x0001 != 0, color: Some(0xE88040) },
                CheckItem { code: "Gr", got: items_bits & 0x0020 != 0, color: Some(0x9070E8) },
            ],
            style: CheckStyle::Switches,
        },
        CardSection::Stats(vec![
            ("E-Tanks", ((energy.saturating_sub(99)) / 100).to_string()),
            ("Missiles", missiles.to_string()),
            ("Supers", supers.to_string()),
            ("P. Bombs", bombs.to_string()),
        ]),
    ];
    ProgressCard::new(slot_label, progress.parts(), Some((hours, minutes)), sections)
}

/// Builds Metroid: Zero Mission's `ProgressCard` from verified equipment fields.
#[allow(clippy::too_many_arguments)]
pub(crate) fn zero_mission_card(
    progress: &Progress,
    slot_label: Option<String>,
    percent: u8,
    hours: u16,
    minutes: u8,
    difficulty: u8,
    e_tanks: u16,
    missiles: u16,
    supers: u16,
    bombs: u16,
    beams: u8,
    suit: u8,
) -> ProgressCard {
    let diff = match difficulty {
        0 => "Easy",
        1 => "Normal",
        2 => "Hard",
        _ => "",
    };
    let mut stats = Vec::new();
    if !diff.is_empty() {
        stats.push(("Difficulty", diff.to_string()));
    }
    stats.push(("E-Tanks", e_tanks.to_string()));
    stats.push(("Missiles", missiles.to_string()));
    stats.push(("Supers", supers.to_string()));
    stats.push(("P. Bombs", bombs.to_string()));
    let sections = vec![
        CardSection::ProgressBar {
            label: "Items",
            done: percent as u16,
            of: 100,
            detail: None,
        },
        CardSection::Checklist {
            title: Some("Gear"),
            items: vec![
                CheckItem { code: "Lo", got: beams & 0x01 != 0, color: Some(0xF0D058) },
                CheckItem { code: "Ic", got: beams & 0x02 != 0, color: Some(0x70C8F8) },
                CheckItem { code: "Wa", got: beams & 0x04 != 0, color: Some(0xB878F0) },
                CheckItem { code: "Pl", got: beams & 0x08 != 0, color: Some(0x58D078) },
                CheckItem { code: "Ch", got: beams & 0x10 != 0, color: Some(0xF0A048) },
                CheckItem { code: "Va", got: suit & 0x10 != 0, color: Some(0xE88040) },
                CheckItem { code: "Gr", got: suit & 0x20 != 0, color: Some(0x9070E8) },
            ],
            style: CheckStyle::Switches,
        },
        CardSection::Stats(stats),
    ];
    ProgressCard::new(slot_label, progress.parts(), Some((hours, minutes)), sections)
}

/// Builds an RPG party `ProgressCard` (Chrono Trigger, EarthBound, FF6, FF7).
pub(crate) fn rpg_party_card(
    progress: &Progress,
    slot_label: Option<String>,
    clock: Option<(u16, u8)>,
    members: Vec<PartyMember>,
    stats: Vec<(&'static str, String)>,
) -> ProgressCard {
    let mut sections = Vec::new();
    if !members.is_empty() {
        sections.push(CardSection::Party(members));
    }
    if !stats.is_empty() {
        sections.push(CardSection::Stats(stats));
    }
    ProgressCard::new(slot_label, progress.parts(), clock, sections)
}
