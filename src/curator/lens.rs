//! Lens: filters combined across facets. AND across facets, OR within one, and without every game that has an excluded
//! value; the count for every value is a popcount of its bitset with the games the other facets let through, so it says
//! what picking that value would leave.
//!
//! A value is free, picked or excluded ([`Mark`]). What the saved keys mean in an index is worked out in one place
//! ([`Marks::of`]): several keys can name one value, and an exclusion wins over a pick of the same value. Games a value
//! says nothing about stay when it is excluded, and a key the index doesn't know excludes nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::bits::Bitset;
use super::features::Facet;
use super::index::{FacetValues, Index};

/// The picked and the excluded values: facet id -> value keys. Saved as is in a smart shelf; one that excludes something
/// has a file of its own (`curator::store`), because older versions would show it without its exclusions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lens {
    #[serde(default)]
    pub picks: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    exclude: BTreeMap<String, Vec<String>>,
}

/// What the player set a value to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mark {
    #[default]
    Off,
    Included,
    Excluded,
}

/// Takes the keys `which` names out of a facet's list, and the list with its last one.
fn drop_keys(lists: &mut BTreeMap<String, Vec<String>>, facet: Facet, which: impl Fn(&str) -> bool) {
    if let Some(keys) = lists.get_mut(facet.id()) {
        keys.retain(|k| !which(k));
        if keys.is_empty() {
            lists.remove(facet.id());
        }
    }
}

impl Lens {
    /// Nothing picked and nothing excluded.
    pub fn is_empty(&self) -> bool {
        self.picks.values().all(Vec::is_empty) && !self.excludes()
    }

    /// Whether any value is excluded.
    pub fn excludes(&self) -> bool {
        self.exclude.values().any(|keys| !keys.is_empty())
    }

    /// The keys excluded in a facet.
    pub fn excluded_keys(&self, facet: Facet) -> &[String] {
        self.exclude.get(facet.id()).map_or(&[], Vec::as_slice)
    }

    /// Sets the value `key` of the facet `fv` to `mark`. Every key that means the same value goes from both lists first, so a
    /// value has one mark and taking it away brings no hidden one back. Keys of other values stay as they are, known or not.
    pub fn set(&mut self, fv: &FacetValues, key: &str, mark: Mark) {
        let at = fv.position(key);
        let same = |k: &str| k == key || (at.is_some() && fv.position(k) == at);
        drop_keys(&mut self.picks, fv.facet, same);
        drop_keys(&mut self.exclude, fv.facet, same);
        let list = match mark {
            Mark::Off => return,
            Mark::Included => &mut self.picks,
            Mark::Excluded => &mut self.exclude,
        };
        list.entry(fv.facet.id().to_string()).or_default().push(key.to_string());
    }

    pub fn picked(&self, facet: Facet, key: &str) -> bool {
        self.picks.get(facet.id()).is_some_and(|v| v.iter().any(|k| k == key))
    }

    /// The keys picked in a facet.
    pub fn keys(&self, facet: Facet) -> &[String] {
        self.picks.get(facet.id()).map_or(&[], Vec::as_slice)
    }

    /// Picks a value, or drops it when it was picked. Knows only this one key; [`set`](Self::set) also finds the value's others.
    pub fn toggle(&mut self, facet: Facet, key: &str) {
        drop_keys(&mut self.exclude, facet, |k| k == key);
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

    /// Y: drops every pick and every exclusion of the facet.
    pub fn clear(&mut self, facet: Facet) {
        self.picks.remove(facet.id());
        self.exclude.remove(facet.id());
    }

    /// Y held: drops every pick and every exclusion of every facet.
    pub fn clear_all(&mut self) {
        self.picks.clear();
        self.exclude.clear();
    }

    /// Drops a value where it is picked or excluded (a sticker that was deleted).
    pub fn forget(&mut self, facet: Facet, key: &str) {
        drop_keys(&mut self.picks, facet, |k| k == key);
        drop_keys(&mut self.exclude, facet, |k| k == key);
    }
}

/// One facet's marks: the values by their position in the index, and the keys it doesn't know.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FacetMarks {
    included: BTreeSet<usize>,
    excluded: BTreeSet<usize>,
    unknown_included: BTreeSet<String>,
    unknown_excluded: BTreeSet<String>,
}

/// What the marks of a Lens mean in an index: each value once, whatever keys name it. Filters and rows read only this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marks(Vec<(Facet, FacetMarks)>);

impl Marks {
    pub fn of(lens: &Lens, index: &Index) -> Marks {
        let mut marks = Vec::new();
        for facet in Facet::ALL {
            if lens.keys(facet).is_empty() && lens.excluded_keys(facet).is_empty() {
                continue;
            }
            let fv = index.facet(facet);
            let mut m = FacetMarks::default();
            for (keys, known, unknown) in [
                (lens.keys(facet), &mut m.included, &mut m.unknown_included),
                (lens.excluded_keys(facet), &mut m.excluded, &mut m.unknown_excluded),
            ] {
                for key in keys {
                    match fv.position(key) {
                        Some(at) => known.insert(at),
                        None => unknown.insert(key.clone()),
                    };
                }
            }
            m.included.retain(|at| !m.excluded.contains(at));
            m.unknown_included.retain(|key| !m.unknown_excluded.contains(key));
            marks.push((facet, m));
        }
        Marks(marks)
    }

    /// How many values of the facet are picked, and how many are excluded.
    pub fn count(&self, facet: Facet) -> (usize, usize) {
        self.0.iter().find(|(f, _)| *f == facet).map_or((0, 0), |(_, m)| (m.included.len() + m.unknown_included.len(), m.excluded.len() + m.unknown_excluded.len()))
    }

    /// The mark of the value at `position` of the facet.
    pub fn mark(&self, facet: Facet, position: usize) -> Mark {
        match self.0.iter().find(|(f, _)| *f == facet) {
            Some((_, m)) if m.excluded.contains(&position) => Mark::Excluded,
            Some((_, m)) if m.included.contains(&position) => Mark::Included,
            _ => Mark::Off,
        }
    }
}

/// The games a Lens lets through, and those only one exclusion keeps out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Masks {
    pub games: Bitset,
    /// Let through by the picks, and kept out by exactly one excluded value.
    pub held: Bitset,
}

#[cfg(test)]
thread_local! {
    /// How often this thread went over the marks of a Lens.
    pub(crate) static MASK_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Index {
    /// The games `marks` let through, in one pass over them.
    pub fn masks(&self, marks: &Marks) -> Masks {
        self.masks_skipping(marks, None)
    }

    /// [`masks`](Self::masks) without the picks of `skip`; its exclusions count.
    fn masks_skipping(&self, marks: &Marks, skip: Option<Facet>) -> Masks {
        #[cfg(test)]
        MASK_PASSES.set(MASK_PASSES.get() + 1);
        let mut games = Bitset::full(self.len());
        // Kept out by an exclusion, and by a second one.
        let (mut out, mut twice) = (Bitset::new(self.len()), Bitset::new(self.len()));
        for (facet, m) in &marks.0 {
            let fv = self.facet(*facet);
            if Some(*facet) != skip && !(m.included.is_empty() && m.unknown_included.is_empty()) {
                // A key the index doesn't know (a sticker since deleted) matches nothing.
                let mut any = Bitset::new(self.len());
                m.included.iter().for_each(|&at| any.or_with(&fv.values[at].bits));
                games.and_with(&any);
            }
            for &at in &m.excluded {
                let mut again = fv.values[at].bits.clone();
                again.and_with(&out);
                twice.or_with(&again);
                out.or_with(&fv.values[at].bits);
            }
        }
        let mut held = games.clone();
        held.and_with(&out);
        held.and_not(&twice);
        games.and_not(&out);
        Masks { games, held }
    }

    /// How many more games there are once the excluded value at `position` of `facet` is free again.
    pub fn comes_back(&self, masks: &Masks, facet: Facet, position: usize, merge: bool) -> u32 {
        let mut with = self.facet(facet).values[position].bits.clone();
        with.and_with(&masks.held);
        with.or_with(&masks.games);
        self.count(&with, merge) - self.count(&masks.games, merge)
    }

    /// The games the picks of every facet but `facet` let through, without the excluded ones: what its counts and the order of
    /// its values start from. `games`: the Lens's `matches`, which they are when the facet has no picks.
    pub fn matches_without(&self, lens: &Lens, facet: Facet, games: &Bitset) -> Bitset {
        if lens.keys(facet).is_empty() { games.clone() } else { self.matches_skipping(lens, Some(facet)) }
    }

    /// The games the Lens lets through, leaving out the picks of `skip` (for that facet's counts).
    fn matches_skipping(&self, lens: &Lens, skip: Option<Facet>) -> Bitset {
        self.masks_skipping(&Marks::of(lens, self), skip).games
    }

    /// The games the Lens lets through.
    pub fn matches(&self, lens: &Lens) -> Bitset {
        self.masks(&Marks::of(lens, self)).games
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

    /// The facets as the Lens lists them: those with a mark, or with a value some game of the current filter has, in their
    /// fixed order; the others, where every value reads 0, after them in the same order. True: one of the first. `games`: the
    /// Lens's `matches`; for a facet without picks they are the games the others let through.
    pub fn lens_facets(&self, lens: &Lens, games: &Bitset) -> Vec<(Facet, bool)> {
        let live = |f: Facet| !lens.keys(f).is_empty() || !lens.excluded_keys(f).is_empty() || self.facet(f).values.iter().any(|v| v.bits.intersects(games));
        let mut facets: Vec<(Facet, bool)> = self.shown_facets().into_iter().map(|f| (f, live(f))).collect();
        facets.sort_by_key(|&(_, live)| !live);
        facets
    }

    /// A facet's values as the Lens lists them, as positions in `FacetValues::values`, and how many of them come first:
    /// those with a game among `others` (`matches_without`: a count above 0), picked or excluded, in the facet's order; the
    /// rest after them, in the same order.
    pub fn lens_values(&self, facet: Facet, marks: &Marks, others: &Bitset) -> (Vec<usize>, usize) {
        let fv = self.facet(facet);
        let (mut first, rest): (Vec<usize>, Vec<usize>) = (0..fv.values.len()).partition(|&i| marks.mark(facet, i) != Mark::Off || fv.values[i].bits.intersects(others));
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

    /// A name for the Lens as a smart shelf: the picked values in facet order, then each excluded one as a part of its own,
    /// "GBA · Racing · not Kart racing".
    pub fn suggest_name(&self, lens: &Lens) -> String {
        let mut parts: Vec<String> = Vec::new();
        for facet in Facet::ALL {
            let words = self.words(facet, lens.keys(facet));
            if !words.is_empty() {
                parts.push(words.into_iter().map(|w| w.1).collect::<Vec<_>>().join(" or "));
            }
        }
        parts.extend(Facet::ALL.into_iter().flat_map(|facet| self.not_words(lens, facet)));
        if parts.is_empty() {
            return "All games".into();
        }
        let mut name = super::features::capitalise(&parts.iter().take(3).cloned().collect::<Vec<_>>().join(" · "));
        if parts.len() > 3 {
            name.push_str(" …");
        }
        name
    }

    /// One line for a facet's marks: "GBA, SNES", "Racing, not Kart racing" or "".
    pub fn picks_line(&self, lens: &Lens, facet: Facet) -> String {
        let picked = self.words(facet, lens.keys(facet)).into_iter().map(|w| w.1);
        picked.chain(self.not_words(lens, facet)).collect::<Vec<_>>().join(", ")
    }

    /// A facet's excluded values as words: "not Sports", and for a value that says no itself what is left without it.
    fn not_words(&self, lens: &Lens, facet: Facet) -> Vec<String> {
        self.words(facet, lens.excluded_keys(facet)).into_iter().map(|(key, word)| without(key).map_or_else(|| format!("not {word}"), str::to_string)).collect()
    }

    /// Values of a facet as words, in the facet's order: each value's key and short label, and Length's and Rating's
    /// neighbouring steps as one range without a key ("under 5 hours" and "5-15 hours" read "under 15 hours").
    fn words(&self, facet: Facet, keys: &[String]) -> Vec<(&str, String)> {
        let fv = self.facet(facet);
        let mut at: Vec<usize> = keys.iter().filter_map(|k| fv.position(k)).collect();
        at.sort_unstable();
        at.dedup();
        let word = |i: usize| (fv.values[i].key.as_str(), fv.values[i].short.clone());
        let keys: Vec<&str> = at.iter().map(|&i| fv.values[i].key.as_str()).collect();
        if let Some((range, beside)) = range(facet, &keys) {
            let beside = keys.contains(&beside).then(|| fv.position(beside).map(word)).flatten();
            return std::iter::once(("", range)).chain(beside).collect();
        }
        at.into_iter().map(word).collect()
    }
}

/// What is left once a value that says no itself is excluded: nobody reads "not not rated".
fn without(key: &str) -> Option<&'static str> {
    Some(match key {
        "not_started" => "started",
        "unrated" => "rated",
        "never" => "already played",
        k if k == super::features::NO_GRINDING_NOTED.0 => "grinding not ruled out",
        _ => return None,
    })
}

/// The range neighbouring steps of a facet make, and the key of the value that stands beside it with a word of its own.
fn range(facet: Facet, keys: &[&str]) -> Option<(String, &'static str)> {
    match facet {
        Facet::Length => Some((length_range(keys)?, "length-endless")),
        Facet::Rating => Some((rating_range(keys)?, "unrated")),
        _ => None,
    }
}

/// A smart shelf's name as its plate, title, case and spine get it. Every one of them translates what it gets (the case
/// through `media::printed_title`), so a name the Lens made for the shelf's own picks (`Index::suggest_name`, kept as
/// `Prefs::add_shelf` stores it: maybe cut to `SHELF_NAME_MAX`, maybe with a number within that, "Racing 2") goes as it is, in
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
            Some(suggested) => made_by_lens(base, number, suggested).map(|ours| (ours, false)),
            // A name cut for its number may have lost the space it was cut at.
            None => Some((base, base.chars().count() + number.chars().count() + usize::from(!number.is_empty()) >= super::prefs::SHELF_NAME_MAX)),
        };
        if let Some((ours, _)) = ours.filter(|&(ours, cut)| parts_fit(ours, lens, cut)) {
            let ours = format!("{ours}{number}");
            // A game called so (`i18n::learn_names`): the heading's painter keeps it, so the case does too.
            return if crate::i18n::is_name(&ours) { crate::i18n::as_typed(&ours) } else { ours };
        }
    }
    if table_changes(name) { crate::i18n::as_typed(name) } else { name.to_string() }
}

/// A part of a name `suggest_name` makes: a facet's picks, or one excluded word of it.
#[derive(Clone, Copy)]
enum Part {
    Picks(Facet),
    Not(Facet),
}

/// Whether a name is put together as `suggest_name` puts the marks of `lens` together, as far as these alone say: one
/// " · " part for each facet picked in, then one for each excluded word (up to three, "…" after them when there are more;
/// "All games" for none), and in each part as many " or " words as its facet's picks make (`word_count`). A name `cut` to
/// `SHELF_NAME_MAX` may lack its last parts, and its last part may be cut.
fn parts_fit(name: &str, lens: &Lens, cut: bool) -> bool {
    let picked = Facet::ALL.into_iter().filter(|&f| !lens.keys(f).is_empty()).map(Part::Picks);
    let excluded = Facet::ALL.into_iter().flat_map(|f| std::iter::repeat_n(Part::Not(f), word_count(f, lens.excluded_keys(f))));
    let made: Vec<Part> = picked.chain(excluded).collect();
    let more = name.ends_with(" …");
    let parts: Vec<&str> = name.trim_end_matches(" …").split(" · ").collect();
    if made.is_empty() {
        return parts.len() == 1 && !more;
    }
    let want = made.len().min(3);
    let whole = match cut {
        true if parts.len() <= want => parts.len() - 1,
        false if parts.len() == want && more == (made.len() > 3) => parts.len(),
        _ => return false,
    };
    parts.iter().zip(&made).take(whole).all(|(part, &made)| part_fits(part, lens, made))
}

/// Whether a part of a name has the words `suggest_name` makes of these marks: as many (`word_count`), and for a Length or
/// Rating range the range itself ("under 15 hours", "rated 4 and up"), which the marks alone say.
fn part_fits(part: &str, lens: &Lens, made: Part) -> bool {
    let part = part.to_lowercase();
    match made {
        Part::Picks(facet) => {
            let words: Vec<&str> = part.split(" or ").collect();
            let keys: Vec<&str> = lens.keys(facet).iter().map(String::as_str).collect();
            let within: usize = keys.iter().map(|k| ors_within(k)).sum();
            words.len() == word_count(facet, lens.keys(facet)) + within && range(facet, &keys).is_none_or(|(r, _)| words[0] == r.to_lowercase())
        }
        Part::Not(facet) => {
            let keys: Vec<&str> = lens.excluded_keys(facet).iter().map(String::as_str).collect();
            if keys.iter().any(|k| without(k) == Some(part.as_str())) {
                return true;
            }
            let Some(word) = part.strip_prefix("not ") else { return false };
            range(facet, &keys).is_none_or(|(r, beside)| word == r.to_lowercase() || keys.contains(&beside) && without(beside).is_none())
        }
    }
}

/// How many " or " a value's own words have ("two or more", "film or TV tie-in"): those stand between no two picks.
fn ors_within(key: &str) -> usize {
    if key == "multi" {
        return 1; // "Two or more" of Players, no tag of the vocabulary (`features_for`).
    }
    let vocab = crate::curatordb::vocabulary();
    vocab.id(key).map_or(0, |t| vocab.tag(t).label.matches(" or ").count())
}

/// How many words `suggest_name` makes of these keys of a facet when this device has every one of them: one each, but
/// neighbouring Lengths and Ratings as one range ("under 15 hours", "rated 4 and up"), with "endless" and "not rated"
/// after it. The same on every device: these come from the keys alone.
fn word_count(facet: Facet, keys: &[String]) -> usize {
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    range(facet, &keys).map_or(keys.len(), |(_, beside)| 1 + usize::from(keys.contains(&beside)))
}

/// "Racing 2" as ("Racing", " 2"): the number `Prefs::add_shelf` puts after a name already taken.
fn split_number(name: &str) -> (&str, &str) {
    match name.rsplit_once(' ') {
        Some((base, n)) if !base.trim().is_empty() && n.parse::<u32>().is_ok_and(|n| n >= 2) => (base, &name[base.len()..]),
        _ => (name, ""),
    }
}

/// The Lens's wording that `name` is, when it is its suggestion for the shelf's picks: the whole suggestion when the
/// stored name is its first `SHELF_NAME_MAX` characters (fewer beside a `number`, `prefs::free_name`), else `name`. The same words in another order count too: a
/// library with other genre counts lists a facet's picks in another order ("Racing or Platformer").
fn made_by_lens<'a>(name: &'a str, number: &str, suggested: &'a str) -> Option<&'a str> {
    let max = super::prefs::SHELF_NAME_MAX;
    let cut = |max: usize| suggested.char_indices().nth(max).map_or(suggested, |(at, _)| &suggested[..at]);
    if [max, max.saturating_sub(number.chars().count())].iter().any(|&max| name.trim_end() == cut(max).trim_end()) {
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
