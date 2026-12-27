//! Lens: filters combined across facets. AND across facets, OR within one; the count for every value is a popcount
//! of its bitset with the games the other facets let through, so it says what picking that value would leave.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::bits::Bitset;
use super::features::Facet;
use super::index::Index;

/// The picked values: facet id -> value keys. Saved as is in a smart shelf.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lens {
    #[serde(default)]
    pub picks: BTreeMap<String, Vec<String>>,
}

impl Lens {
    pub fn is_empty(&self) -> bool {
        self.picks.values().all(Vec::is_empty)
    }

    pub fn picked(&self, facet: Facet, key: &str) -> bool {
        self.picks.get(facet.id()).is_some_and(|v| v.iter().any(|k| k == key))
    }

    /// The keys picked in a facet.
    pub fn keys(&self, facet: Facet) -> &[String] {
        self.picks.get(facet.id()).map_or(&[], Vec::as_slice)
    }

    /// Picks a value, or drops it when it was picked.
    pub fn toggle(&mut self, facet: Facet, key: &str) {
        let keys = self.picks.entry(facet.id().to_string()).or_default();
        match keys.iter().position(|k| k == key) {
            Some(i) => {
                keys.remove(i);
            }
            None => keys.push(key.to_string()),
        }
        if keys.is_empty() {
            self.picks.remove(facet.id());
        }
    }

    /// Y: drops every pick of the facet.
    pub fn clear(&mut self, facet: Facet) {
        self.picks.remove(facet.id());
    }

    /// Y held: drops every pick of every facet.
    pub fn clear_all(&mut self) {
        self.picks.clear();
    }

    /// Drops a value everywhere it is picked (a sticker that was deleted).
    pub fn forget(&mut self, facet: Facet, key: &str) {
        if let Some(keys) = self.picks.get_mut(facet.id()) {
            keys.retain(|k| k != key);
            if keys.is_empty() {
                self.picks.remove(facet.id());
            }
        }
    }
}

impl Index {
    /// The games one facet's picks let through: the OR of their bitsets. None when the facet has no picks. A key the
    /// index doesn't know (a sticker since deleted) matches nothing.
    fn facet_bits(&self, lens: &Lens, facet: Facet) -> Option<Bitset> {
        let keys = lens.keys(facet);
        if keys.is_empty() {
            return None;
        }
        let fv = self.facet(facet);
        let mut bits = Bitset::new(self.len());
        for k in keys {
            if let Some(v) = fv.find(k) {
                bits.or_with(&v.bits);
            }
        }
        Some(bits)
    }

    /// The games the picks of every facet but `facet` let through: what its counts and the order of its values start from.
    /// `games`: the Lens's `matches`, which they are when the facet has no picks.
    pub fn matches_without(&self, lens: &Lens, facet: Facet, games: &Bitset) -> Bitset {
        if lens.keys(facet).is_empty() { games.clone() } else { self.matches_skipping(lens, Some(facet)) }
    }

    /// The games the Lens lets through, leaving out the picks of `skip` (for that facet's counts).
    fn matches_skipping(&self, lens: &Lens, skip: Option<Facet>) -> Bitset {
        let mut out = Bitset::full(self.len());
        for facet in Facet::ALL {
            if Some(facet) == skip {
                continue;
            }
            if let Some(bits) = self.facet_bits(lens, facet) {
                out.and_with(&bits);
            }
        }
        out
    }

    /// The games the Lens lets through.
    pub fn matches(&self, lens: &Lens) -> Bitset {
        self.matches_skipping(lens, None)
    }

    /// For each value of `facet`: how many games there would be with that value picked too (OR within the facet, so
    /// the other facets' picks only). `merge`: a game owned on several systems counts once, as lists show it.
    pub fn counts(&self, lens: &Lens, facet: Facet, merge: bool) -> Vec<u32> {
        self.counts_among(facet, &self.matches_skipping(lens, Some(facet)), merge)
    }

    /// `counts` among games already worked out (`matches_without`).
    pub fn counts_among(&self, facet: Facet, others: &Bitset, merge: bool) -> Vec<u32> {
        self.facet(facet)
            .values
            .iter()
            .map(|v| {
                if merge {
                    let mut both = v.bits.clone();
                    both.and_with(others);
                    self.count(&both, true)
                } else {
                    v.bits.and_count(others)
                }
            })
            .collect()
    }

    /// The facets as the Lens lists them: those with a pick, or with a value some game of the current filter has, in their
    /// fixed order; the others, where every value reads 0, after them in the same order. True: one of the first. `games`: the
    /// Lens's `matches`; for a facet without picks they are the games the others let through.
    pub fn lens_facets(&self, lens: &Lens, games: &Bitset) -> Vec<(Facet, bool)> {
        let live = |f: Facet| !lens.keys(f).is_empty() || self.facet(f).values.iter().any(|v| v.bits.intersects(games));
        let mut facets: Vec<(Facet, bool)> = self.shown_facets().into_iter().map(|f| (f, live(f))).collect();
        facets.sort_by_key(|&(_, live)| !live);
        facets
    }

    /// A facet's values as the Lens lists them, as positions in `FacetValues::values`, and how many of them come first:
    /// those with a game among `others` (`matches_without`: a count above 0) or picked in `picks`, in the facet's order; the
    /// rest after them, in the same order. `picks` are the page's to choose: it keeps a list still while the player ticks
    /// values in it.
    pub fn lens_values(&self, facet: Facet, picks: &[String], others: &Bitset) -> (Vec<usize>, usize) {
        let fv = self.facet(facet);
        let picked: Vec<usize> = picks.iter().filter_map(|k| fv.position(k)).collect();
        let (mut first, rest): (Vec<usize>, Vec<usize>) = (0..fv.values.len()).partition(|i| picked.contains(i) || fv.values[*i].bits.intersects(others));
        let live = first.len();
        first.extend(rest);
        (first, live)
    }

    /// How many games a bitset holds: files, or with `merge` each game owned on several systems once.
    pub fn count(&self, bits: &Bitset, merge: bool) -> u32 {
        if !merge {
            return bits.count();
        }
        // Files of games owned once count as they are; of the others, each work once.
        let mut single = bits.clone();
        let mut versions = bits.clone();
        versions.and_with(&self.multi);
        let doubled: std::collections::HashSet<u32> = versions.ones().map(|g| self.catalog.work_of[g]).collect();
        single.and_not(&self.multi);
        single.count() + doubled.len() as u32
    }

    /// The games of a bitset in the order lists show them: by name, then system; each work once when `merge`.
    pub fn list(&self, bits: &Bitset, merge: bool) -> Vec<usize> {
        let mut games: Vec<usize> = bits.ones().collect();
        games.sort_by_cached_key(|&g| {
            let f = self.game(g);
            (f.name.to_lowercase(), f.system.clone())
        });
        if merge {
            self.merge_versions(&games)
        } else {
            games
        }
    }

    /// A name for the Lens as a smart shelf: the picked values in facet order, "GBA · Racing · 5-15 h".
    pub fn suggest_name(&self, lens: &Lens) -> String {
        let mut parts: Vec<String> = Vec::new();
        for facet in Facet::ALL {
            let words = self.pick_words(lens, facet);
            if !words.is_empty() {
                parts.push(words.join(" or "));
            }
        }
        if parts.is_empty() {
            return "All games".into();
        }
        let mut name = super::features::capitalise(&parts.iter().take(3).cloned().collect::<Vec<_>>().join(" · "));
        if parts.len() > 3 {
            name.push_str(" …");
        }
        name
    }

    /// One line for a facet's picks on the Lens's left column: "GBA, SNES" or "".
    pub fn picks_line(&self, lens: &Lens, facet: Facet) -> String {
        self.pick_words(lens, facet).join(", ")
    }

    /// A facet's picks as words, in the facet's order: each value's short label, and Length's neighbouring steps
    /// as one range ("under 5 hours" and "5-15 hours" read "under 15 hours").
    fn pick_words(&self, lens: &Lens, facet: Facet) -> Vec<String> {
        let fv = self.facet(facet);
        let mut at: Vec<usize> = lens.keys(facet).iter().filter_map(|k| fv.position(k)).collect();
        at.sort_unstable();
        at.dedup();
        let keys: Vec<&str> = at.iter().map(|&i| fv.values[i].key.as_str()).collect();
        if facet == Facet::Length {
            if let Some(range) = length_range(&keys) {
                let endless = keys.contains(&"length-endless").then(|| fv.find("length-endless").map(|v| v.short.clone())).flatten();
                return std::iter::once(range).chain(endless).collect();
            }
        }
        if facet == Facet::Rating {
            if let Some(range) = rating_range(&keys) {
                let unrated = keys.contains(&"unrated").then(|| fv.find("unrated").map(|v| v.short.clone())).flatten();
                return std::iter::once(range).chain(unrated).collect();
            }
        }
        at.iter().map(|&i| fv.values[i].short.clone()).collect()
    }
}

/// A smart shelf's name as its plate, title, case and spine get it. Every one of them translates what it gets (the case
/// through `media::printed_title`), so a name the Lens made for the shelf's own picks (`Index::suggest_name`, kept as
/// `Prefs::add_shelf` stores it: maybe cut to `SHELF_NAME_MAX`, maybe with a number, "Racing 2") goes as it is, in
/// English, and reads in the interface's language everywhere alike; cut, it goes whole. A name the player typed reads
/// as typed: when the table would translate it ("Racing" on a PS2 shelf) it goes marked (`i18n::as_typed`).
/// `suggested` is this device's Lens name for the shelf's picks; it depends on the library (a value no game here has is
/// left out), so a name also has to be put together as the synced picks say (`parts_fit`), which every device reads
/// the same: "Racing" typed on a PS2-and-Racing shelf stays typed on a device without PS2 games. Before the index is
/// built (`suggested` None) the picks alone decide. Only the painted line changes: `curator.json` and Pocket Sync keep
/// the stored name.
pub fn shelf_shown_name(name: &str, lens: &Lens, suggested: Option<&str>) -> String {
    let (base, number) = split_number(name);
    let tries = [(base, number), (name, "")];
    let tries = if number.is_empty() { &tries[1..] } else { &tries[..] };
    for &(base, number) in tries {
        // The suggestion is whole; a stored name may be cut.
        let ours = match suggested {
            Some(suggested) => made_by_lens(base, suggested).map(|ours| (ours, false)),
            None => Some((base, base.chars().count() >= super::prefs::SHELF_NAME_MAX)),
        };
        if let Some((ours, _)) = ours.filter(|&(ours, cut)| parts_fit(ours, lens, cut)) {
            let ours = format!("{ours}{number}");
            // A game called so (`i18n::learn_names`): the heading's painter keeps it, so the case does too.
            return if crate::i18n::is_name(&ours) { crate::i18n::as_typed(&ours) } else { ours };
        }
    }
    if table_changes(name) { crate::i18n::as_typed(name) } else { name.to_string() }
}

/// Whether a name is put together as `suggest_name` puts the picks of `lens` together, as far as the picks alone say:
/// one " · " part for each facet picked in (up to three, "…" after them when there are more; "All games" for none),
/// and in each part as many " or " words as its facet's picks make (`pick_count`). A name `cut` to `SHELF_NAME_MAX` may
/// lack its last parts, and its last part may be cut.
fn parts_fit(name: &str, lens: &Lens, cut: bool) -> bool {
    let picked: Vec<(Facet, usize)> = Facet::ALL.iter().map(|&f| (f, lens.keys(f).len())).filter(|&(_, n)| n > 0).collect();
    let more = name.ends_with(" …");
    let parts: Vec<&str> = name.trim_end_matches(" …").split(" · ").collect();
    if picked.is_empty() {
        return parts.len() == 1 && !more;
    }
    let want = picked.len().min(3);
    let whole = match cut {
        true if parts.len() <= want => parts.len() - 1,
        false if parts.len() == want && more == (picked.len() > 3) => parts.len(),
        _ => return false,
    };
    parts.iter().zip(&picked).take(whole).all(|(part, &(facet, _))| part_fits(part, lens, facet))
}

/// Whether a part of a name has the words `suggest_name` makes of a facet's picks: as many (`pick_count`), and for a
/// Length or Rating range the range itself ("under 15 hours", "rated 4 and up"), which the picks alone say.
fn part_fits(part: &str, lens: &Lens, facet: Facet) -> bool {
    let words: Vec<&str> = part.split(" or ").collect();
    if words.len() != pick_count(lens, facet) {
        return false;
    }
    let keys: Vec<&str> = lens.keys(facet).iter().map(String::as_str).collect();
    let range = match facet {
        Facet::Length => length_range(&keys),
        Facet::Rating => rating_range(&keys),
        _ => None,
    };
    range.is_none_or(|r| words[0].to_lowercase() == r.to_lowercase())
}

/// How many " or " words `suggest_name` makes of a facet's picks when this device has every one of them: one each, but
/// neighbouring Lengths and Ratings as one range ("under 15 hours", "rated 4 and up"), with "endless" and "not rated"
/// after it. The same on every device: these come from the picks alone.
fn pick_count(lens: &Lens, facet: Facet) -> usize {
    let keys: Vec<&str> = lens.keys(facet).iter().map(String::as_str).collect();
    match facet {
        Facet::Length if length_range(&keys).is_some() => 1 + usize::from(keys.contains(&"length-endless")),
        Facet::Rating if rating_range(&keys).is_some() => 1 + usize::from(keys.contains(&"unrated")),
        _ => keys.len(),
    }
}

/// "Racing 2" as ("Racing", " 2"): the number `Prefs::add_shelf` puts after a name already taken.
fn split_number(name: &str) -> (&str, &str) {
    match name.rsplit_once(' ') {
        Some((base, n)) if !base.trim().is_empty() && n.parse::<u32>().is_ok_and(|n| n >= 2) => (base, &name[base.len()..]),
        _ => (name, ""),
    }
}

/// The Lens's wording that `name` is, when it is its suggestion for the shelf's picks: the whole suggestion when the
/// stored name is its first `SHELF_NAME_MAX` characters, else `name`. The same words in another order count too: a
/// library with other genre counts lists a facet's picks in another order ("Racing or Platformer").
fn made_by_lens<'a>(name: &'a str, suggested: &'a str) -> Option<&'a str> {
    let cut = suggested.char_indices().nth(super::prefs::SHELF_NAME_MAX).map_or(suggested, |(at, _)| &suggested[..at]);
    if name.trim_end() == cut.trim_end() {
        return Some(suggested);
    }
    // The same words with the same marks between them are as long.
    if name.len() != suggested.len() {
        return None;
    }
    let words = |s: &str| {
        let mut w: Vec<String> = s.trim_end_matches(" …").split(" · ").flat_map(|p| p.split(" or ")).map(str::to_lowercase).collect();
        w.sort_unstable();
        w
    };
    (words(name) == words(suggested)).then_some(name)
}

/// Whether the interface's table would change `name` (a whole entry or a pattern's parts), asked once per name and
/// language: the plate, the title and the case ask it in every frame, and the patterns are slow to run.
fn table_changes(name: &str) -> bool {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::hash::{Hash, Hasher};
    thread_local! {
        static SEEN: RefCell<HashMap<(crate::i18n::Lang, u64), bool>> = RefCell::new(HashMap::new());
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    let key = (crate::i18n::current(), h.finish());
    if let Some(known) = SEEN.with(|s| s.borrow().get(&key).copied()) {
        return known;
    }
    let changes = crate::i18n::tr(name) != name;
    SEEN.with(|s| {
        let mut s = s.borrow_mut();
        if s.len() >= 64 {
            s.clear();
        }
        s.insert(key, changes);
    });
    changes
}

/// Two or more ratings picked from 5 stars down without a gap ("Not rated" aside) as one: "rated 4 and up". None
/// otherwise.
pub fn rating_range(keys: &[&str]) -> Option<String> {
    let mut stars: Vec<u8> = keys.iter().filter_map(|k| k.parse().ok()).collect();
    stars.sort_unstable();
    stars.dedup();
    let low = *stars.first()?;
    (stars.len() >= 2 && stars.last() == Some(&5) && stars.len() == (6 - low) as usize).then(|| format!("rated {low} and up"))
}

/// Length's steps in order, with the hours each starts at.
const LENGTH_STEPS: [(&str, u32); 4] = [("length-short", 0), ("length-medium", 5), ("length-long", 15), ("length-epic", 40)];

/// What the Lens row shows while nothing is picked: the games it looks through and the filters it offers,
/// "332 games · 9 filters" (instead of a blank where a count goes once something is picked).
pub fn overview(games: u32, filters: usize) -> String {
    let games = if games == 1 { "1 game".to_string() } else { format!("{games} games") };
    match filters {
        0 => games,
        1 => format!("{games} · 1 filter"),
        n => format!("{games} · {n} filters"),
    }
}

/// Two or more neighbouring Length steps (endless aside) as one range: "under 15 hours", "5-40 hours", "15+ hours".
/// None for a single step or steps with a gap.
pub fn length_range(keys: &[&str]) -> Option<String> {
    let mut at: Vec<usize> = keys.iter().filter_map(|k| LENGTH_STEPS.iter().position(|(id, _)| id == k)).collect();
    at.sort_unstable();
    at.dedup();
    let (&first, &last) = (at.first()?, at.last()?);
    if at.len() < 2 || last - first + 1 != at.len() {
        return None;
    }
    let from = LENGTH_STEPS[first].1;
    let to = LENGTH_STEPS.get(last + 1).map(|s| s.1);
    Some(match (from, to) {
        (0, Some(to)) => format!("under {to} hours"),
        (0, None) => "any length".to_string(),
        (from, None) => format!("{from}+ hours"),
        (from, Some(to)) => format!("{from}-{to} hours"),
    })
}
